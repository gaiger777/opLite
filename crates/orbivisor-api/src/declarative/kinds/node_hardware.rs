//! 노드 하드웨어 감시 설정(`NodeHardware` — 루트, 계획 82-5): 이름은 노드 이름이고 id는 노드 id다. BMC 비밀번호는 비밀
//! 칸이다. 만들기·바꾸기는 `PUT /nodes/{key}/hardware-settings` 통째(본문은 저장 spec과 같은 칸), 지우기는 `DELETE`.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::manifest::{ManifestKind, ManifestState};
use orbivisor_types::node::NodeSpec;
use orbivisor_types::node_hardware::NodeHardwareSpec;
use serde_json::Value;
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, check_route, lives_of, secret, typed,
    write_labels_as,
};
use crate::auth::Principal;
use crate::declarative::Problem;
use crate::error::{ApiError, Json};
use crate::node_hardware::{delete_hardware_settings, put_hardware_settings};
use crate::resources::lookup;
use crate::state::AppState;

const SECRETS: &[&str] = &["bmc.password"];
/// 비밀번호를 보내는 대상(처리기 `settings_of`의 같은 대상 규칙 — 종류·주소·포트·사용자, Redfish는 URL·CA·`insecure`)
const TARGET: &[&str] = &[
    "/bmc/kind",
    "/bmc/url",
    "/bmc/address",
    "/bmc/port",
    "/bmc/user",
    "/bmc/ca_pem",
    "/bmc/insecure",
];

pub(crate) struct NodeHardwareAdapter;

/// 저장 spec → 처리기 본문
fn request(desired: &Value) -> Result<NodeHardwareSpec, ApiError> {
    secret::ensure_resolved(desired, SECRETS)?;
    typed(desired).map_err(bad)
}

impl Adapter for NodeHardwareAdapter {
    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<NodeHardwareSpec>(cluster, ManifestKind::NodeHardware)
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
        let mut out = spec.clone();
        secret::refs_to_keep(&mut out, SECRETS);
        Ok(out)
    }

    fn normalize(&self, store: &Value) -> Result<Value, String> {
        // 처리기와 같게 다듬는다(리뷰 2 — `ca_pem: |`의 끝 줄바꿈이 대상 변경·차이로 보이지 않게)
        let mut spec: NodeHardwareSpec = typed(store)?;
        if let Some(bmc) = spec.bmc.as_mut() {
            crate::node_hardware::tidy_bmc(bmc);
        }
        Ok(serde_json::to_value(spec).expect("a spec serializes"))
    }

    fn keep_server_fields(
        &self,
        _state: &AppState,
        _declared: &Value,
        desired: &mut Value,
        live: &Value,
    ) {
        // 대상이 같을 때만 저장한 비밀번호를 쓴다(다르면 `secret_target_changed`).
        let norm = |v: &Value| self.normalize(v).unwrap_or_else(|_| v.clone());
        let same = secret::same_at(&norm(desired), &norm(live), TARGET);
        secret::restore_kept_if(desired, live, SECRETS, same);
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
        check_route(
            state,
            principal,
            ("PUT", "/nodes/{key}/hardware-settings"),
            None,
        )
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PUT", "/nodes/{key}/hardware-settings")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/nodes/{key}/hardware-settings")
    }

    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let mut out = secret::missing(check.desired, SECRETS);
            if lookup::<NodeSpec>(&check.state.cluster, check.name).is_err() {
                out.push(super::problem(
                    None,
                    ApiError::bad_request(format!(
                        "no node named {:?}: a NodeHardware document is named after its node",
                        check.name
                    )),
                ));
            }
            if out.is_empty()
                && let Ok(spec) = typed::<NodeHardwareSpec>(check.desired)
                && let Err(e) = spec.validate()
            {
                out.push(super::problem(None, ApiError::bad_request(e)));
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
            let req = request(&spec)?;
            let Json(view) = Box::pin(put_hardware_settings(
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
            let req = request(&desired)?;
            Box::pin(put_hardware_settings(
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
            Box::pin(delete_hardware_settings(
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
        write_labels_as::<NodeHardwareSpec>(cluster, id, revision, labels)
    }

    fn create_carries_labels(&self) -> bool {
        false
    }
}
