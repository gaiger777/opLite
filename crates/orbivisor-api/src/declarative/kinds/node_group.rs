//! 노드 그룹(`NodeGroup` — 루트, 계획 94-7): 노드·GPU 풀은 이름이다. 바꾸기는 `PUT /node-groups/{key}` 통째. 적용 차례는
//! GPU 풀보다 앞이다(풀 셀렉터가 그룹을 가리킨다) — 자동 멤버 `auto_gpu.pool`이 같은 계획이 만들 풀이면 미리 확인은 모양만
//! 보고 만들기는 처리기가 400으로 막는다(풀을 먼저 적용한 뒤 다시).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::gpu::NodeGroupSpec;
use orbivisor_types::manifest::{ManifestKind, ManifestState};
use serde_json::Value;
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, check_route, lives_of, problem, roundtrip,
    typed, write_labels_as,
};
use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::declarative::Problem;
use crate::error::{ApiError, Json};
use crate::node_groups::{create_node_group, delete_node_group, update_node_group};
use crate::resources::{CreateRequest, UpdateRequest};
use crate::state::AppState;

pub(crate) struct NodeGroupAdapter;

impl Adapter for NodeGroupAdapter {
    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<NodeGroupSpec>(cluster, ManifestKind::NodeGroup)
    }

    fn to_manifest(&self, spec: &Value, _world: &World) -> Value {
        spec.clone()
    }

    fn to_store(
        &self,
        spec: &Value,
        _name: &str,
        _folder: Option<Uuid>,
        _state: Option<ManifestState>,
        _world: &World,
    ) -> Result<Value, String> {
        Ok(spec.clone())
    }

    fn normalize(&self, store: &Value) -> Result<Value, String> {
        roundtrip::<NodeGroupSpec>(store)
    }

    fn updatable(&self) -> Update {
        Update::Whole
    }

    fn update_carries_labels(&self) -> bool {
        true
    }

    fn may_create(
        &self,
        state: &AppState,
        principal: &Principal,
        _desired: &Value,
        _folder: Option<Uuid>,
    ) -> Result<(), ApiError> {
        check_route(state, principal, ("POST", "/node-groups"), None)
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PUT", "/node-groups/{key}")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/node-groups/{key}")
    }

    /// 처리기의 검사(자동 멤버의 풀이 같은 계획이 만들 것이면 모양만)
    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let Ok(spec) = typed::<NodeGroupSpec>(check.desired) else {
                return Ok(Vec::new());
            };
            let planned_pool = spec
                .auto_gpu
                .as_ref()
                .and_then(|a| a.pool.clone())
                .is_some_and(|p| check.planned.docs.contains_key(&(ManifestKind::GpuPool, p)));
            let result = if planned_pool {
                spec.validate()
                    .map_err(|e| ApiError::bad_request(e.to_string()))
            } else {
                let id = check
                    .state
                    .cluster
                    .get_by_name::<NodeGroupSpec>(check.name)?
                    .map(|g| g.id);
                crate::node_groups::check(check.state, &spec, id)
            };
            Ok(match result {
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
            let spec: NodeGroupSpec = typed(&spec).map_err(bad)?;
            let (_, Json(group)) = Box::pin(create_node_group(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Json(CreateRequest { name, labels, spec }),
            ))
            .await?;
            Ok(Done {
                id: group.id,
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
            let spec: NodeGroupSpec = typed(&desired).map_err(bad)?;
            Box::pin(update_node_group(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Path(live.id.to_string()),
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
            Box::pin(delete_node_group(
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
        write_labels_as::<NodeGroupSpec>(cluster, id, revision, labels)
    }
}
