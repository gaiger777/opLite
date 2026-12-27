//! 스토리지 풀(`StoragePool`): `nodes`는 노드 이름(저장은 id). 바꿀 수 있는 것은 `shared`·`backups`·`backup_lock_days`·
//! `wipe_on_delete`(계획 127-5)와 `backend` 안의 iSCSI CHAP·추가 포털(계획 91)뿐(`PATCH`). 잠금 정책을 줄이거나 끄는 계획은 미리 확인에서 막힘
//! (`lock_policy_decrease`, 계획 78). CHAP 비밀은 비밀 칸(`secretRef`) — 포털·타깃·사용자가 바뀌면 다시 달라(`MOVED`).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::authz::Privilege;
use orbivisor_types::folder::FolderKind;
use orbivisor_types::manifest::{ManifestKind, ManifestState};
use orbivisor_types::resource::ResourceSpec;
use orbivisor_types::storage::{StoragePoolSpec, WipeMode};
use serde_json::Value;
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, lives_of, lock_policy_problem, roundtrip,
    secret, typed, write_labels_as,
};
use crate::auth::Principal;
use crate::declarative::Problem;
use crate::error::{ApiError, Json};
use crate::resources::{
    CreateRequest, PoolPatch, create_pool, delete_pool, patch_pool, require_host_admin,
};
use crate::state::AppState;

pub(crate) struct PoolAdapter;

/// 비밀 칸(CHAP 비밀·상호 CHAP 비밀, NVMe 키·상호 키)
const SECRETS: &[&str] = &[
    "backend.iscsi.chap.secret",
    "backend.iscsi.chap.mutual.secret",
    "backend.nvme.auth.key",
    "backend.nvme.auth.mutual.key",
];
/// 비밀마다 그 비밀을 보낼 대상(포털·타깃·사용자 — 바뀌면 저장한 비밀을 채우지 않는다)
const SECRET_TARGETS: &[(&str, &[&str])] = &[
    (
        "backend.iscsi.chap.secret",
        &[
            "/backend/iscsi/portal",
            "/backend/iscsi/portals",
            "/backend/iscsi/target",
            "/backend/iscsi/chap/user",
        ],
    ),
    (
        "backend.iscsi.chap.mutual.secret",
        &[
            "/backend/iscsi/portal",
            "/backend/iscsi/portals",
            "/backend/iscsi/target",
            "/backend/iscsi/chap/mutual/user",
        ],
    ),
    (
        "backend.nvme.auth.key",
        &["/backend/nvme/portals", "/backend/nvme/nqn"],
    ),
    (
        "backend.nvme.auth.mutual.key",
        &["/backend/nvme/portals", "/backend/nvme/nqn"],
    ),
];

/// `backend`에서 바꿀 수 있는 칸
const CHANGEABLE: &str =
    "backend.iscsi.chap, backend.iscsi.portals, backend.nvme.auth and backend.nvme.portals";

/// `backend`에서 바꿀 수 있는 칸([`CHANGEABLE`])을 뺀 꼴 — 이것이 다르면 바꿀 수 없다.
fn fixed_backend(spec: &Value) -> Value {
    let mut backend = spec.get("backend").cloned().unwrap_or(Value::Null);
    if let Some(iscsi) = backend.get_mut("iscsi").and_then(Value::as_object_mut) {
        iscsi.remove("chap");
        iscsi.remove("portals");
    }
    if let Some(nvme) = backend.get_mut("nvme").and_then(Value::as_object_mut) {
        nvme.remove("auth");
        nvme.remove("portals");
    }
    backend
}

/// `nodes`의 값을 `f`로 바꾼다(id ↔ 이름).
fn map_nodes(spec: &Value, f: impl Fn(&str) -> Result<String, String>) -> Result<Value, String> {
    let mut out = spec.clone();
    if let Some(nodes) = out.get_mut("nodes").and_then(Value::as_array_mut) {
        for n in nodes.iter_mut() {
            if let Some(s) = n.as_str() {
                *n = Value::String(f(s)?);
            }
        }
    }
    Ok(out)
}

impl Adapter for PoolAdapter {
    fn tree(&self) -> Option<FolderKind> {
        Some(FolderKind::Storage)
    }

    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<StoragePoolSpec>(cluster, ManifestKind::StoragePool)
    }

    fn to_manifest(&self, spec: &Value, world: &World) -> Value {
        let spec = super::without(spec, &["folder"]);
        map_nodes(&spec, |s| {
            Ok(s.parse::<Uuid>()
                .map_or_else(|_| s.to_string(), |id| world.node_name(id)))
        })
        .unwrap_or(spec)
    }

    fn to_store(
        &self,
        spec: &Value,
        _name: &str,
        folder: Option<Uuid>,
        _state: Option<ManifestState>,
        world: &World,
    ) -> Result<Value, String> {
        let mut spec = map_nodes(spec, |s| {
            world
                .node_id(s)
                .map(|id| id.to_string())
                .ok_or_else(|| format!("node {s:?} not found"))
        })?;
        secret::refs_to_keep(&mut spec, SECRETS);
        Ok(super::with(
            &spec,
            "folder",
            folder.map(|f| Value::String(f.to_string())),
        ))
    }

    fn normalize(&self, store: &Value) -> Result<Value, String> {
        roundtrip::<StoragePoolSpec>(store)
    }

    /// CHAP 비밀 참조는 그 비밀을 보낼 대상(포털·타깃·사용자)이 그대로일 때만 지금 값(계획 82 리뷰 1 B1 규칙)
    fn keep_server_fields(
        &self,
        _state: &AppState,
        _declared: &Value,
        desired: &mut Value,
        live: &Value,
    ) {
        for (path, targets) in SECRET_TARGETS {
            let same = secret::same_at(desired, live, targets);
            secret::restore_kept_if(desired, live, &[*path], same);
        }
    }

    fn updatable(&self) -> Update {
        Update::Fields(&[
            "shared",
            "backups",
            "backup_lock_days",
            "wipe_on_delete",
            "backend",
        ])
    }

    fn secret_paths(&self) -> &'static [&'static str] {
        SECRETS
    }

    /// 백업 잠금 정책은 늘리기만 된다(계획 78 §3.2). `backend`는 iSCSI CHAP·추가 포털만 바꿀 수 있다(계획 91).
    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let days = |v: &Value| {
                v.get("backup_lock_days")
                    .and_then(Value::as_u64)
                    .map(|d| d as u32)
            };
            let mut out: Vec<Problem> = lock_policy_problem(
                check.name,
                "StoragePool",
                "backup_lock_days",
                check.live.and_then(|l| days(&l.spec)),
                days(check.desired),
            )
            .into_iter()
            .collect();
            if let Some(live) = check.live
                && fixed_backend(&live.spec) != fixed_backend(check.desired)
            {
                out.push(Problem::error(
                    "immutable",
                    format!(
                        "StoragePool {:?}: only {CHANGEABLE} can change; delete and recreate it by hand",
                        check.name
                    ),
                    Some("backend".into()),
                ));
            }
            out.extend(secret::missing(check.desired, SECRETS));
            Ok(out)
        })
    }

    fn may_create(
        &self,
        state: &AppState,
        principal: &Principal,
        _desired: &Value,
        folder: Option<Uuid>,
    ) -> Result<(), ApiError> {
        state.authz.require_new(
            principal,
            Privilege::StorageConfig,
            StoragePoolSpec::KIND,
            folder,
        )?;
        require_host_admin(state, principal, "creating a storage pool")
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PATCH", "/storage-pools/{key}")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/storage-pools/{key}")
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
            secret::ensure_resolved(&spec, SECRETS)?;
            let (_, Json(pool)) = Box::pin(create_pool(
                State(state.clone()),
                principal.clone(),
                Json(CreateRequest { name, labels, spec }),
            ))
            .await?;
            Ok(Done {
                id: pool.id,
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
        fields: Vec<String>,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            let field = |f: &str| {
                fields
                    .iter()
                    .any(|x| x == f)
                    .then(|| desired.get(f).and_then(Value::as_bool).unwrap_or(false))
            };
            let mut patch = PoolPatch {
                shared: field("shared"),
                backups: field("backups"),
                backup_lock_days: fields.iter().any(|x| x == "backup_lock_days").then(|| {
                    desired
                        .get("backup_lock_days")
                        .and_then(Value::as_u64)
                        .map(|d| d as u32)
                }),
                iscsi_chap: None,
                iscsi_portals: None,
                nvme_auth: None,
                nvme_portals: None,
                // 빠지면 기본(`none`)이다.
                wipe_on_delete: if fields.iter().any(|x| x == "wipe_on_delete") {
                    let mode: Option<WipeMode> =
                        typed(desired.get("wipe_on_delete").unwrap_or(&Value::Null))
                            .map_err(bad)?;
                    Some(mode.unwrap_or_default())
                } else {
                    None
                },
            };
            // `backend`는 CHAP·추가 포털만(미리 확인이 나머지를 막는다 — 여기서도 지킨다).
            if fields.iter().any(|x| x == "backend") {
                secret::ensure_resolved(&desired, SECRETS)?;
                if fixed_backend(&live.spec) != fixed_backend(&desired) {
                    return Err(
                        ApiError::bad_request(format!("only {CHANGEABLE} can change"))
                            .with_code("immutable"),
                    );
                }
                let at = |v: &Value, p: &str| v.pointer(p).cloned().unwrap_or(Value::Null);
                let (chap, portals) = ("/backend/iscsi/chap", "/backend/iscsi/portals");
                if at(&desired, chap) != at(&live.spec, chap) {
                    patch.iscsi_chap = Some(typed(&at(&desired, chap)).map_err(bad)?);
                }
                if at(&desired, portals) != at(&live.spec, portals) {
                    let list: Option<Vec<String>> = typed(&at(&desired, portals)).map_err(bad)?;
                    patch.iscsi_portals = Some(list.unwrap_or_default());
                }
                let (auth, portals) = ("/backend/nvme/auth", "/backend/nvme/portals");
                if at(&desired, auth) != at(&live.spec, auth) {
                    patch.nvme_auth = Some(typed(&at(&desired, auth)).map_err(bad)?);
                }
                if at(&desired, portals) != at(&live.spec, portals) {
                    patch.nvme_portals = Some(typed(&at(&desired, portals)).map_err(bad)?);
                }
            }
            Box::pin(patch_pool(
                State(state.clone()),
                principal.clone(),
                crate::audit::AuditNote::detached(),
                Path(live.id.to_string()),
                super::if_match(live.revision),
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
            Box::pin(delete_pool(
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

    /// 만들기 처리기가 `Cluster::create` 뒤에 id를 다시 쓰지 않는다(지운 것을 같은 id로 살린다).
    fn keeps_id_on_restore(&self) -> bool {
        true
    }

    fn write_labels<'a>(
        &'a self,
        cluster: &'a Cluster,
        id: Uuid,
        revision: u64,
        labels: BTreeMap<String, String>,
    ) -> Fut<'a, ()> {
        write_labels_as::<StoragePoolSpec>(cluster, id, revision, labels)
    }
}
