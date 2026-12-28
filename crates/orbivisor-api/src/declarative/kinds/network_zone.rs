//! 네트워크 영역(`NetworkZone` — 루트, 계획 107): 바꾸기는 `PUT /network-zones/{key}` 통째(뒷받침은 바꿀 수 없다 — 처리기가
//! 409 `zone_immutable`). 적용 차례는 네트워크보다 앞이다(영역 꼴 네트워크 만들기가 영역을 읽는다).

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Path, State};
use orbivisor_cluster::Cluster;
use orbivisor_types::manifest::{ManifestKind, ManifestState, secret_fields};
use orbivisor_types::network_zone::NetworkZoneSpec;
use serde_json::Value;
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, check_route, lives_of, problem, roundtrip,
    secret, typed, write_labels_as,
};
use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::declarative::Problem;
use crate::error::{ApiError, Json};
use crate::network_zones::{create_network_zone, delete_network_zone, update_network_zone};
use crate::resources::{CreateRequest, UpdateRequest};
use crate::state::AppState;

pub(crate) struct NetworkZoneAdapter;

fn secrets() -> &'static [&'static str] {
    secret_fields(ManifestKind::NetworkZone)
}

impl Adapter for NetworkZoneAdapter {
    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<NetworkZoneSpec>(cluster, ManifestKind::NetworkZone)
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
        secret::refs_to_keep(&mut out, secrets());
        Ok(out)
    }

    /// EVPN 비밀번호 참조는 같은 자리의 이웃(주소·AS)이 그대로일 때 지금 값
    fn keep_server_fields(
        &self,
        _state: &AppState,
        _declared: &Value,
        desired: &mut Value,
        live: &Value,
    ) {
        for (i, path) in secrets().iter().enumerate() {
            let at = |k: &str| format!("/evpn/neighbors/{i}/{k}");
            let same = secret::same_at(desired, live, &[&at("address"), &at("asn")]);
            secret::restore_kept_if(desired, live, &[path], same);
        }
    }

    fn secret_paths(&self) -> &'static [&'static str] {
        secrets()
    }

    fn normalize(&self, store: &Value) -> Result<Value, String> {
        roundtrip::<NetworkZoneSpec>(store)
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
        check_route(state, principal, ("POST", "/network-zones"), None)
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PUT", "/network-zones/{key}")
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("DELETE", "/network-zones/{key}")
    }

    /// 처리기의 검사(모양)
    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let mut out = secret::missing(check.desired, secrets());
            let Ok(spec) = typed::<NetworkZoneSpec>(check.desired) else {
                return Ok(out);
            };
            if let Err(e) = spec.validate() {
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
            secret::ensure_resolved(&spec, secrets())?;
            let spec: NetworkZoneSpec = typed(&spec).map_err(bad)?;
            let (_, Json(zone)) = Box::pin(create_network_zone(
                State(state.clone()),
                principal.clone(),
                AuditNote::detached(),
                Json(CreateRequest { name, labels, spec }),
            ))
            .await?;
            Ok(Done {
                id: zone.zone.id,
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
            secret::ensure_resolved(&desired, secrets())?;
            let spec: NetworkZoneSpec = typed(&desired).map_err(bad)?;
            Box::pin(update_network_zone(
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
            Box::pin(delete_network_zone(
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
        write_labels_as::<NetworkZoneSpec>(cluster, id, revision, labels)
    }
}
