//! 노드 전원 관리 설정(`NodePower` — 루트, 계획 93-5): 이름은 노드 이름이고 id는 노드 id다. 선언은 spec(깨우기 방법·DPM 넣기/빼기·
//! 대기 전력)만 다룬다(status는 전원 관리자가 쓴다). 만들기·바꾸기는 `PUT /nodes/{key}/power-settings` 통째, 지우기는 `DELETE`.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::dpm::NodePowerSpec;
use orbivisor_types::manifest::{ManifestKind, ManifestState};
use orbivisor_types::node::NodeSpec;
use serde_json::Value;
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, check_route, lives_of, typed,
    write_labels_as,
};
use crate::auth::Principal;
use crate::declarative::Problem;
use crate::error::{ApiError, Json};
use crate::node_power::{delete_power_settings, put_power_settings};
use crate::resources::lookup;
use crate::state::AppState;

pub(crate) struct NodePowerAdapter;

impl Adapter for NodePowerAdapter {
    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<NodePowerSpec>(cluster, ManifestKind::NodePower)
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
        let spec: NodePowerSpec = typed(store)?;
        Ok(serde_json::to_value(spec).expect("a spec serializes"))
    }

    fn updatable(&self) -> Update {
        Update::Whole
    }

    fn keeps_id_on_restore(&self) -> bool {
        true
    }

    fn may_create(
        &self,
        state: &AppState,
        principal: &Principal,
        _desired: &Value,
        _folder: Option<Uuid>,
    ) -> Result<(), ApiError> {
        check_route(
            state,
            principal,
            ("PUT", "/nodes/{key}/power-settings"),
            None,
        )
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PUT", "/nodes/{key}/power-settings")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/nodes/{key}/power-settings")
    }

    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let mut out = Vec::new();
            if lookup::<NodeSpec>(&check.state.cluster, check.name).is_err() {
                out.push(super::problem(
                    None,
                    ApiError::bad_request(format!(
                        "no node named {:?}: a NodePower document is named after its node",
                        check.name
                    )),
                ));
            }
            if let Ok(spec) = typed::<NodePowerSpec>(check.desired)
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
            let req: NodePowerSpec = typed(&spec).map_err(bad)?;
            let Json(view) = Box::pin(put_power_settings(
                State(state.clone()),
                principal.clone(),
                Path(name),
                axum::http::HeaderMap::new(),
                Json(req),
            ))
            .await?;
            let node = lookup::<NodeSpec>(&state.cluster, &view.node)?;
            Ok(Done {
                id: node.id,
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
            let req: NodePowerSpec = typed(&desired).map_err(bad)?;
            Box::pin(put_power_settings(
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
            Box::pin(delete_power_settings(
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
        write_labels_as::<NodePowerSpec>(cluster, id, revision, labels)
    }

    fn create_carries_labels(&self) -> bool {
        false
    }
}
