//! 인증 영역(`Realm` — 루트, LDAP·OIDC·SAML): 서비스 계정 비밀번호·클라이언트 비밀은 비밀 칸이다. 바꾸기는
//! `PUT /realms/{key}` 통째(본문 `RealmRequest`는 저장 spec과 같은 칸 — 레이블은 따로 쓴다). SCIM 토큰(`scim`)은 서버 칸이다:
//! 내보내지 않고, 선언으로 바꾸지 않고, 지금 값을 둔다.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::manifest::{ManifestKind, ManifestState};
use orbivisor_types::realm::RealmSpec;
use serde_json::Value;
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, check_route, lives_of, roundtrip, secret,
    typed, with, write_labels_as,
};
use crate::auth::Principal;
use crate::declarative::Problem;
use crate::error::{ApiError, Json};
use crate::realms::{RealmRequest, create_realm, delete_realm, update_realm};
use crate::state::AppState;

const SECRETS: &[&str] = &["backend.bind_password", "backend.client_secret"];
/// 비밀을 보내는 대상(처리기의 같은 대상 규칙 — LDAP `url`·`bind_dn`·`ca_pem`, OIDC `issuer`·`client_id`·`ca_pem`)
const TARGET: &[&str] = &[
    "/backend/kind",
    "/backend/url",
    "/backend/bind_dn",
    "/backend/issuer",
    "/backend/client_id",
    "/backend/ca_pem",
];

pub(crate) struct RealmAdapter;

/// 저장 spec(+ 이름) → 처리기 본문
fn request(desired: &Value, name: Option<&str>) -> Result<RealmRequest, ApiError> {
    secret::ensure_resolved(desired, SECRETS)?;
    typed(&with(
        &without_scim(desired),
        "name",
        name.map(|n| Value::String(n.into())),
    ))
    .map_err(bad)
}

fn without_scim(spec: &Value) -> Value {
    let mut out = spec.clone();
    if let Some(o) = out.as_object_mut() {
        o.remove("scim");
    }
    out
}

impl Adapter for RealmAdapter {
    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<RealmSpec>(cluster, ManifestKind::Realm)
    }

    fn to_manifest(&self, spec: &Value, _world: &World) -> Value {
        without_scim(spec)
    }

    fn to_store(
        &self,
        spec: &Value,
        _name: &str,
        _folder: Option<Uuid>,
        _state: Option<ManifestState>,
        _world: &World,
    ) -> Result<Value, String> {
        if spec.get("scim").is_some() {
            return Err("scim is not declarative: create SCIM tokens on the realm".into());
        }
        // 메타데이터는 저장하지 않아서, 선언에 두면 바뀐 것을 알 수 없다.
        if spec.pointer("/backend/metadata_xml").is_some() {
            return Err("backend.metadata_xml is not declarative: use idp_entity_id, sso_url and certificates".into());
        }
        let mut out = spec.clone();
        // 저장할 때처럼 다듬는다: YAML 블록 글의 끝 줄바꿈이 드리프트로 보이지 않게
        if let Some(certificates) = out
            .pointer_mut("/backend/certificates")
            .and_then(Value::as_array_mut)
        {
            for c in certificates {
                if let Value::String(pem) = c {
                    *pem = pem.replace("\r\n", "\n").trim().to_string();
                }
            }
        }
        secret::refs_to_keep(&mut out, SECRETS);
        Ok(out)
    }

    fn normalize(&self, store: &Value) -> Result<Value, String> {
        roundtrip::<RealmSpec>(store)
    }

    fn keep_server_fields(
        &self,
        _state: &AppState,
        _declared: &Value,
        desired: &mut Value,
        live: &Value,
    ) {
        // 대상이 같을 때만 저장한 비밀을 쓴다(다르면 `secret_target_changed`).
        let norm = |v: &Value| self.normalize(v).unwrap_or_else(|_| v.clone());
        let same = secret::same_at(&norm(desired), &norm(live), TARGET);
        secret::restore_kept_if(desired, live, SECRETS, same);
        if let (Some(o), Some(scim)) = (desired.as_object_mut(), live.get("scim")) {
            o.insert("scim".into(), scim.clone());
        }
    }

    fn updatable(&self) -> Update {
        Update::Whole
    }

    fn keeps_id_on_restore(&self) -> bool {
        true
    }

    fn secret_paths(&self) -> &'static [&'static str] {
        SECRETS
    }

    fn may_create(
        &self,
        state: &AppState,
        principal: &Principal,
        _desired: &Value,
        _folder: Option<Uuid>,
    ) -> Result<(), ApiError> {
        check_route(state, principal, ("POST", "/realms"), None)
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PUT", "/realms/{key}")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/realms/{key}")
    }

    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let mut out = secret::missing(check.desired, SECRETS);
            if out.is_empty()
                && let Ok(spec) = typed::<RealmSpec>(check.desired)
                && let Err(e) = spec.validate()
            {
                out.push(super::problem(None, ApiError::bad_request(e.to_string())));
            }
            Ok(out)
        })
    }

    fn create<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        principal: &'a Principal,
        name: String,
        _labels: BTreeMap<String, String>,
        spec: Value,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            let req = request(&spec, Some(&name))?;
            let (_, Json(realm)) = Box::pin(create_realm(
                State(state.clone()),
                principal.clone(),
                Json(req),
            ))
            .await?;
            Ok(Done {
                id: realm.id,
                task: None,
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
        _fields: Vec<String>,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            let req = request(&desired, None)?;
            Box::pin(update_realm(
                State(state.clone()),
                principal.clone(),
                Path(live.id.to_string()),
                super::if_match(live.revision),
                Json(req),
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
            Box::pin(delete_realm(
                State(state.clone()),
                principal.clone(),
                Path(live.id.to_string()),
                super::if_match(live.revision),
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
        write_labels_as::<RealmSpec>(cluster, id, revision, labels)
    }

    fn create_carries_labels(&self) -> bool {
        false
    }
}
