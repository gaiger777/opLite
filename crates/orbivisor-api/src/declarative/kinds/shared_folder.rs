//! 공유 폴더(`SharedFolder` — 계획 194 2부): 풀을 이름으로 가리킨다. 바꿀 수 있는 것은 크기 제한과 스냅샷 일정(`PATCH /shares/{key}`)이고
//! 풀은 막힌다. 만들기·바꾸기·지우기는 Task를 만들고 적용은 그 Task를 기다린다.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::authz::Privilege;
use orbivisor_types::folder::FolderKind;
use orbivisor_types::manifest::{ManifestKind, ManifestState};
use orbivisor_types::resource::Kind;
use orbivisor_types::share::ShareSpec;
use orbivisor_types::storage::StoragePoolSpec;
use serde_json::Value;
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, lives_of, problem, refs_of, roundtrip,
    typed, with, write_labels_as,
};
use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::declarative::Problem;
use crate::error::{ApiError, Json};
use crate::resources::CreateRequest;
use crate::shares::{SharePatch, create_share, delete_share, patch_share};
use crate::state::AppState;

pub(crate) struct ShareAdapter;

impl Adapter for ShareAdapter {
    fn tree(&self) -> Option<FolderKind> {
        Some(FolderKind::Storage)
    }

    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<ShareSpec>(cluster, ManifestKind::SharedFolder)
    }

    fn to_store(
        &self,
        spec: &Value,
        _name: &str,
        folder: Option<Uuid>,
        _state: Option<ManifestState>,
        _world: &World,
    ) -> Result<Value, String> {
        // 0.1.61까지는 폴더를 이름이 아니라 `spec.folder`의 id로 내보냈다. 그 문서도 계속 받는다.
        let Some(folder) = folder else {
            return Ok(spec.clone());
        };
        Ok(with(
            spec,
            "folder",
            Some(Value::String(folder.to_string())),
        ))
    }

    fn normalize(&self, store: &Value) -> Result<Value, String> {
        roundtrip::<ShareSpec>(store)
    }

    fn updatable(&self) -> Update {
        Update::Fields(&["quota_bytes", "snapshots"])
    }

    fn refs(&self, spec: &Value) -> Vec<(ManifestKind, String)> {
        let pool = spec.get("pool").and_then(Value::as_str);
        refs_of(ManifestKind::StoragePool, pool.map(str::to_string))
    }

    fn may_create(
        &self,
        state: &AppState,
        principal: &Principal,
        desired: &Value,
        folder: Option<Uuid>,
    ) -> Result<(), ApiError> {
        let allocate = Privilege::StorageAllocate;
        state
            .authz
            .require_new(principal, allocate, Kind::SharedFolder, folder)?;
        // 같은 계획이 만들 풀이면 적용 때 처리기가 본다.
        let pool = desired.get("pool").and_then(Value::as_str);
        match pool.map(|p| state.cluster.get_by_name::<StoragePoolSpec>(p)) {
            Some(Ok(Some(pool))) => state.authz.require(principal, allocate, &pool),
            Some(Err(e)) => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PATCH", "/shares/{key}")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/shares/{key}")
    }

    /// 풀이 있으면 처리기와 같은 검사
    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let Ok(spec) = typed::<ShareSpec>(check.desired) else {
                return Ok(Vec::new());
            };
            let pool = (ManifestKind::StoragePool, spec.pool.clone());
            if check.planned.docs.contains_key(&pool) {
                return Ok(Vec::new());
            }
            let checked = crate::shares::check_spec(check.state, &spec);
            Ok(checked
                .err()
                .map(|e| problem(None, e))
                .into_iter()
                .collect())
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
            let spec: ShareSpec = typed(&spec).map_err(bad)?;
            let (_, Json(task)) = Box::pin(create_share(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Json(CreateRequest { name, labels, spec }),
            ))
            .await?;
            Ok(Done {
                id: task.spec.target,
                task: Some(task.id),
            })
        })
    }

    fn update<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        _principal: &'a Principal,
        live: &'a Live,
        _labels: BTreeMap<String, String>,
        desired: Value,
        _fields: Vec<String>,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            let spec: ShareSpec = typed(&desired).map_err(bad)?;
            let (_, Json(task)) = Box::pin(patch_share(
                State(state.clone()),
                AuditNote::detached(),
                Path(live.id.to_string()),
                super::if_match(live.revision),
                Json(SharePatch {
                    quota_bytes: Some(spec.quota_bytes),
                    snapshots: Some(spec.snapshots),
                }),
            ))
            .await?;
            Ok(Done {
                id: live.id,
                task: Some(task.id),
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
            let (_, Json(task)) = Box::pin(delete_share(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Path(live.id.to_string()),
                super::if_match(live.revision),
            ))
            .await?;
            Ok(Done {
                id: live.id,
                task: Some(task.id),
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
        write_labels_as::<ShareSpec>(cluster, id, revision, labels)
    }
}
