//! GPU 풀(`GpuPool` — 루트, 계획 94-7): 노드·노드 그룹은 이름이고, 허락한 폴더(`allowed_folders`)는 매니페스트에서 VM 폴더
//! 경로다(저장은 id). 바꾸기는 `PUT /gpu-pools/{key}` 통째.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::folder::FolderKind;
use orbivisor_types::gpu::{GpuPool, GpuPoolSpec};
use orbivisor_types::manifest::{ManifestKind, ManifestState};
use orbivisor_types::resource::Resource;
use serde_json::Value;
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, check_route, lives_of, problem, refs_of,
    roundtrip, typed, write_labels_as,
};
use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::declarative::Problem;
use crate::error::{ApiError, Json, Query};
use crate::gpu_api::{PoolWriteQuery, create_gpu_pool, delete_gpu_pool, update_gpu_pool};
use crate::resources::{CreateRequest, UpdateRequest, lookup};
use crate::state::AppState;

pub(crate) struct GpuPoolAdapter;

/// `allowed_folders`의 값을 하나씩 바꾼다.
fn map_folders(spec: &Value, f: impl Fn(&str) -> Result<String, String>) -> Result<Value, String> {
    let mut spec = spec.clone();
    if let Some(list) = spec
        .get_mut("allowed_folders")
        .and_then(Value::as_array_mut)
    {
        for v in list {
            if let Some(s) = v.as_str() {
                *v = Value::String(f(s)?);
            }
        }
    }
    Ok(spec)
}

impl Adapter for GpuPoolAdapter {
    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<GpuPoolSpec>(cluster, ManifestKind::GpuPool)
    }

    /// 폴더 id → 경로(모르는 폴더는 id 그대로)
    fn to_manifest(&self, spec: &Value, world: &World) -> Value {
        map_folders(spec, |s| {
            Ok(s.parse()
                .ok()
                .and_then(|id| world.folder_path(id))
                .unwrap_or_else(|| s.to_string()))
        })
        .unwrap_or_else(|_| spec.clone())
    }

    /// 폴더 경로 → id(VM 폴더 트리 — 공간을 지날 수 있다. id도 받는다)
    fn to_store(
        &self,
        spec: &Value,
        _name: &str,
        _folder: Option<Uuid>,
        _state: Option<ManifestState>,
        world: &World,
    ) -> Result<Value, String> {
        map_folders(spec, |s| {
            if s.parse::<Uuid>().is_ok() {
                return Ok(s.to_string());
            }
            world
                .folder_id(FolderKind::Vm, s)
                .or_else(|| world.folder_id(FolderKind::Workspace, s))
                .map(|id| id.to_string())
                .ok_or_else(|| format!("allowed_folders: VM folder {s:?} not found"))
        })
    }

    fn normalize(&self, store: &Value) -> Result<Value, String> {
        roundtrip::<GpuPoolSpec>(store)
    }

    fn updatable(&self) -> Update {
        Update::Whole
    }

    fn update_carries_labels(&self) -> bool {
        true
    }

    fn refs(&self, spec: &Value) -> Vec<(ManifestKind, String)> {
        let group = spec
            .pointer("/select/node_group")
            .and_then(Value::as_str)
            .map(str::to_string);
        refs_of(ManifestKind::NodeGroup, group)
    }

    fn may_create(
        &self,
        state: &AppState,
        principal: &Principal,
        _desired: &Value,
        _folder: Option<Uuid>,
    ) -> Result<(), ApiError> {
        check_route(state, principal, ("POST", "/gpu-pools"), None)
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PUT", "/gpu-pools/{key}")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/gpu-pools/{key}")
    }

    /// 처리기의 검사(같은 계획이 만들 노드 그룹은 아직 없어 그때는 모양만 본다)
    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let Ok(spec) = typed::<GpuPoolSpec>(check.desired) else {
                return Ok(Vec::new());
            };
            let planned_group = spec
                .select
                .as_ref()
                .and_then(|s| s.node_group.clone())
                .is_some_and(|g| {
                    check
                        .planned
                        .docs
                        .contains_key(&(ManifestKind::NodeGroup, g))
                });
            if planned_group {
                return Ok(match spec.validate() {
                    Err(e) => vec![problem(None, ApiError::bad_request(e.to_string()))],
                    Ok(()) => Vec::new(),
                });
            }
            let mut pool: GpuPool = Resource::new(check.name.to_string(), spec);
            if let Some(live) = check.live {
                pool.id = live.id;
            }
            Ok(match crate::gpu_api::precheck(check.state, &pool) {
                Err(e) => vec![problem(None, e)],
                Ok(()) => Vec::new(),
            })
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
            let spec: GpuPoolSpec = typed(&spec).map_err(bad)?;
            Box::pin(create_gpu_pool(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Query(PoolWriteQuery::default()),
                Json(CreateRequest {
                    name: name.clone(),
                    labels,
                    spec,
                }),
            ))
            .await?;
            Ok(Done {
                id: lookup::<GpuPoolSpec>(&state.cluster, &name)?.id,
                task: None,
            })
        })
    }

    fn update<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        principal: &'a Principal,
        live: &'a Live,
        labels: BTreeMap<String, String>,
        desired: Value,
        _fields: Vec<String>,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            let spec: GpuPoolSpec = typed(&desired).map_err(bad)?;
            Box::pin(update_gpu_pool(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Path(live.id.to_string()),
                Query(PoolWriteQuery::default()),
                super::if_match(live.revision),
                Json(UpdateRequest { labels, spec }),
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
            Box::pin(delete_gpu_pool(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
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
        write_labels_as::<GpuPoolSpec>(cluster, id, revision, labels)
    }
}
