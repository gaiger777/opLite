//! 백업 저장소(`BackupStore` — 루트, 데이터 종류): 백엔드(풀·S3)·읽기 전용·GC·검증·동시 요청 수·암호화. 주 키
//! (`encryption.key`, base64)와 S3 비밀 키는 비밀 칸이다. 만들기는 `POST /backup-stores`(주 키는 복구 키로 바꿔 넘기고,
//! 초기화 Task를 기다린다). 바꿀 수 있는 것은 GC·검증·동시 요청 수·백업 잠금 정책(`immutability` — 늘리기만, 줄이기·끄기는
//! 막힘 `lock_policy_decrease`)과 S3 자격 증명·CA뿐이다(`PATCH`) — 백엔드의 다른 칸·암호화·읽기 전용은 막힘(`immutable`).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_store::crypto::{MasterKey, StoreKeys};
use orbivisor_types::backup_store::BackupStoreSpec;
use orbivisor_types::manifest::{ManifestKind, ManifestState};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, check_route, lives_of,
    lock_policy_problem, problem, refs_of, roundtrip, secret, typed, write_labels_as,
};
use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::backup_stores::{
    CreateStoreRequest, StorePatch, create_store, delete_store, patch_store,
};
use crate::declarative::Problem;
use crate::error::{ApiError, Json};
use crate::state::AppState;

const SECRETS: &[&str] = &["encryption.key", "backend.s3.secret_access_key"];
/// S3 비밀 키를 보내는 대상(리뷰 2 — 끝점·CA·키 id·`insecure_http`가 바뀌면 저장한 비밀 키를 채우지 않고
/// `secret_target_changed`). 주 키(`encryption.key`)는 대상이 없어 언제나 채운다.
const S3_TARGET: &[&str] = &[
    "/backend/s3/endpoint",
    "/backend/s3/ca_pem",
    "/backend/s3/access_key_id",
    "/backend/s3/insecure_http",
];
/// PATCH가 바꾸는 S3 칸
const S3_PATCHABLE: [&str; 3] = ["access_key_id", "secret_access_key", "ca_pem"];

pub(crate) struct StoreAdapter;

/// 저장한 비밀로 참조를 채운다: 주 키는 언제나, S3 비밀 키는 [`S3_TARGET`]이 같을 때만.
fn keep(desired: &mut Value, live: &Value) {
    secret::restore_kept(desired, live, &["encryption.key"]);
    let norm = |v: &Value| roundtrip::<BackupStoreSpec>(v).unwrap_or_else(|_| v.clone());
    let same = secret::same_at(&norm(desired), &norm(live), S3_TARGET);
    secret::restore_kept_if(desired, live, &["backend.s3.secret_access_key"], same);
}

/// 주 키(base64)의 지문
fn fingerprint_of(key: &str) -> Option<String> {
    let mk = MasterKey::from_base64(key).ok()?;
    Some(StoreKeys::new(&mk).fingerprint().to_string())
}

/// 백엔드에서 PATCH로 바꿀 수 있는 S3 칸을 뺀 것(바꿀 수 없는 칸이 다른지 견준다)
fn fixed_backend(spec: &Value) -> Value {
    let mut b = spec.get("backend").cloned().unwrap_or(Value::Null);
    if let Some(s3) = b.get_mut("s3").and_then(Value::as_object_mut) {
        for f in S3_PATCHABLE {
            s3.remove(f);
        }
    }
    b
}

/// 저장 spec → 만들기 본문(주 키는 복구 키로)
fn create_request(
    name: String,
    labels: BTreeMap<String, String>,
    spec: &Value,
) -> Result<CreateStoreRequest, ApiError> {
    secret::ensure_resolved(spec, SECRETS)?;
    let mut body = json!({ "name": name, "labels": labels, "spec": {} });
    for f in [
        "backend",
        "read_only",
        "gc",
        "verify",
        "max_streams",
        "immutability",
    ] {
        if let Some(v) = spec.get(f).filter(|v| !v.is_null()) {
            body["spec"][f] = v.clone();
        }
    }
    if let Some(key) = spec.pointer("/encryption/key").and_then(Value::as_str) {
        let mk = MasterKey::from_base64(key).map_err(|_| {
            ApiError::bad_request("encryption.key is not a base64 32-byte store key")
        })?;
        body["encryption"] = json!({ "recovery_key": mk.recovery_key() });
    }
    typed(&body).map_err(bad)
}

/// 바뀐 맨 위 칸의 PATCH 본문(백엔드는 S3 자격 증명·CA만)
fn patch_body(desired: &Value, live: &Value, fields: &[String]) -> Value {
    let mut out = Map::new();
    for f in fields {
        match f.as_str() {
            "gc" | "max_streams" => {
                if let Some(v) = desired.get(f) {
                    out.insert(f.clone(), v.clone());
                }
            }
            "verify" | "immutability" => {
                out.insert(f.clone(), desired.get(f).cloned().unwrap_or(Value::Null));
            }
            "backend" => {
                let (Some(new), Some(old)) =
                    (desired.pointer("/backend/s3"), live.pointer("/backend/s3"))
                else {
                    continue;
                };
                let creds = ["access_key_id", "secret_access_key"];
                if creds.iter().any(|c| new.get(c) != old.get(c)) {
                    out.insert(
                        "s3_credentials".into(),
                        json!({ "access_key_id": new["access_key_id"],
                                "secret_access_key": new["secret_access_key"] }),
                    );
                }
                if new.get("ca_pem") != old.get("ca_pem") {
                    out.insert(
                        "ca_pem".into(),
                        new.get("ca_pem").cloned().unwrap_or(Value::Null),
                    );
                }
            }
            _ => {}
        }
    }
    Value::Object(out)
}

impl Adapter for StoreAdapter {
    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<BackupStoreSpec>(cluster, ManifestKind::BackupStore)
    }

    fn to_manifest(&self, spec: &Value, _world: &World) -> Value {
        spec.clone()
    }

    /// 참조는 그대로 둠 표시로, 지문 없이 준 평문 주 키에는 지문을 채운다.
    fn to_store(
        &self,
        spec: &Value,
        _name: &str,
        _folder: Option<Uuid>,
        _state: Option<ManifestState>,
        _world: &World,
    ) -> Result<Value, String> {
        let mut out = spec.clone();
        secret::refs_to_keep(&mut out, SECRETS);
        // 적용 묶음에서 `immutability.days`를 빼면 빈 객체가 남는다 — 정책 끄기로 읽는다(미리 확인이 막는다).
        if let Some(obj) = out.as_object_mut()
            && obj
                .get("immutability")
                .is_some_and(|v| v.as_object().is_some_and(|o| o.is_empty()))
        {
            obj.remove("immutability");
        }
        if let Some(enc) = out.get_mut("encryption").and_then(Value::as_object_mut)
            && !enc.contains_key("fingerprint")
            && let Some(fp) = enc
                .get("key")
                .and_then(Value::as_str)
                .and_then(fingerprint_of)
        {
            enc.insert("fingerprint".into(), json!(fp));
        }
        Ok(out)
    }

    fn normalize(&self, store: &Value) -> Result<Value, String> {
        roundtrip::<BackupStoreSpec>(store)
    }

    fn keep_server_fields(
        &self,
        _state: &AppState,
        _declared: &Value,
        desired: &mut Value,
        live: &Value,
    ) {
        keep(desired, live);
    }

    fn updatable(&self) -> Update {
        Update::Fields(&["gc", "verify", "max_streams", "backend", "immutability"])
    }

    fn secret_paths(&self) -> &'static [&'static str] {
        SECRETS
    }

    fn refs(&self, spec: &Value) -> Vec<(ManifestKind, String)> {
        refs_of(
            ManifestKind::StoragePool,
            spec.pointer("/backend/pool")
                .and_then(Value::as_str)
                .map(str::to_string),
        )
    }

    fn may_create(
        &self,
        state: &AppState,
        principal: &Principal,
        _desired: &Value,
        _folder: Option<Uuid>,
    ) -> Result<(), ApiError> {
        check_route(state, principal, ("POST", "/backup-stores"), None)
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PATCH", "/backup-stores/{key}")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/backup-stores/{key}")
    }

    /// 비밀 참조·주 키 꼴·지문, 백엔드의 바꿀 수 없는 칸, spec 검증
    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let d = check.desired;
            let mut out = secret::missing(d, SECRETS);
            if !out.is_empty() {
                return Ok(out);
            }
            match check.live {
                None => {
                    if let Some(key) = d.pointer("/encryption/key").and_then(Value::as_str) {
                        match fingerprint_of(key) {
                            None => out.push(Problem::error(
                                "invalid_backup_store",
                                "encryption.key is not a base64 32-byte store key",
                                Some("encryption.key".into()),
                            )),
                            Some(fp)
                                if d.pointer("/encryption/fingerprint").and_then(Value::as_str)
                                    != Some(fp.as_str()) =>
                            {
                                out.push(Problem::error(
                                    "store_key_mismatch",
                                    format!(
                                        "encryption.fingerprint does not match the key (it is {fp})"
                                    ),
                                    Some("encryption.fingerprint".into()),
                                ));
                            }
                            Some(_) => {}
                        }
                    }
                }
                Some(live) => {
                    let days = |v: &Value| {
                        v.pointer("/immutability/days")
                            .and_then(Value::as_u64)
                            .map(|d| d as u32)
                    };
                    out.extend(lock_policy_problem(
                        check.name,
                        "BackupStore",
                        "immutability",
                        days(&live.spec),
                        days(d),
                    ));
                    if fixed_backend(d) != fixed_backend(&live.spec) {
                        out.push(Problem::error(
                            "immutable",
                            format!(
                                "BackupStore {:?}: only the S3 credentials and ca_pem of the backend can change; delete and recreate it by hand",
                                check.name
                            ),
                            Some("backend".into()),
                        ));
                    }
                }
            }
            if let Ok(Err(e)) = typed::<BackupStoreSpec>(d).map(|s| s.validate()) {
                out.push(problem(None, ApiError::bad_request(e.to_string())));
            }
            Ok(out)
        })
    }

    fn create<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        principal: &'a Principal,
        name: String,
        labels: BTreeMap<String, String>,
        spec: Value,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            let req = create_request(name, labels, &spec)?;
            let (_, Json(created)) = Box::pin(create_store(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Json(req),
            ))
            .await?;
            Ok(Done {
                id: created.store.id,
                task: Some(created.task.id),
            })
        })
    }

    fn update<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        principal: &'a Principal,
        live: &'a Live,
        _labels: BTreeMap<String, String>,
        desired: Value,
        fields: Vec<String>,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            secret::ensure_resolved(&desired, SECRETS)?;
            let patch: StorePatch =
                typed(&patch_body(&desired, &live.spec, &fields)).map_err(bad)?;
            Box::pin(patch_store(
                State(state.clone()),
                principal.clone(),
                Path(live.id.to_string()),
                Json(patch),
            ))
            .await?;
            Ok(Done {
                id: live.id,
                task: None,
            })
        })
    }

    fn delete<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        principal: &'a Principal,
        live: &'a Live,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            Box::pin(delete_store(
                State(state.clone()),
                principal.clone(),
                Path(live.id.to_string()),
            ))
            .await?;
            Ok(Done {
                id: live.id,
                task: None,
            })
        })
    }

    fn write_labels<'a>(
        &'a self,
        cluster: &'a Cluster,
        id: Uuid,
        revision: u64,
        labels: BTreeMap<String, String>,
    ) -> Fut<'a, ()> {
        write_labels_as::<BackupStoreSpec>(cluster, id, revision, labels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 리뷰 2: S3 끝점·CA가 바뀌면 저장한 비밀 키를 채우지 않는다(주 키는 그대로 채운다).
    #[test]
    fn the_s3_secret_is_kept_only_for_the_same_target() {
        let live = json!({ "backend": { "s3": { "endpoint": "https://a", "bucket": "b",
            "access_key_id": "A", "secret_access_key": "S" } }, "encryption": { "key": "K" } });
        let declared = |endpoint: &str| {
            let mut d = json!({ "backend": { "s3": { "endpoint": endpoint, "bucket": "b", "access_key_id": "A",
                "secret_access_key": { "secretRef": "" } } }, "encryption": { "key": { "secretRef": "" } } });
            secret::refs_to_keep(&mut d, SECRETS);
            d
        };
        let mut same = declared("https://a");
        keep(&mut same, &live);
        assert_eq!(same["backend"]["s3"]["secret_access_key"], "S");
        assert_eq!(same["encryption"]["key"], "K");
        let mut moved = declared("https://evil");
        keep(&mut moved, &live);
        assert_eq!(moved["encryption"]["key"], "K");
        assert_eq!(
            secret::missing(&moved, SECRETS)[0].code,
            "secret_target_changed"
        );
    }

    /// 주 키는 복구 키로 넘기고, 자격 증명만 바뀐 백엔드는 `s3_credentials` 하나다.
    #[test]
    fn keys_become_recovery_keys_and_credentials_patch_alone() {
        let mk = MasterKey::generate();
        let spec = json!({ "backend": { "pool": "bk" }, "max_streams": 4,
                           "encryption": { "key": mk.to_base64(), "fingerprint": "x" } });
        let req = create_request("s".into(), BTreeMap::new(), &spec).unwrap();
        assert_eq!(
            req.encryption.and_then(|e| e.recovery_key),
            Some(mk.recovery_key())
        );
        let old = json!({ "backend": { "s3": { "endpoint": "e", "bucket": "b",
            "access_key_id": "A", "secret_access_key": "S" } } });
        let mut new = old.clone();
        new["backend"]["s3"]["secret_access_key"] = json!("S2");
        assert_eq!(fixed_backend(&old), fixed_backend(&new));
        assert_eq!(
            patch_body(&new, &old, &["backend".into()]),
            json!({ "s3_credentials": { "access_key_id": "A", "secret_access_key": "S2" } })
        );
        new["backend"]["s3"]["bucket"] = json!("other");
        assert_ne!(fixed_backend(&old), fixed_backend(&new));
    }
}
