//! 클러스터 설정(`Settings` — 하나뿐, 이름 `cluster`): `PATCH /settings`가 받는 칸만 다룬다. 구독 키와 이미지 카탈로그는
//! 제 API로 바꾸는 칸이라 매니페스트에 없다(지금 값 그대로 — 선언하면 막힘). 처음 적용은 PATCH가 설정을 만들고,
//! 지우기는 없다(가지치기도 건너뛴다). 투표 멤버 상한(`voters`)과 계량(`metering` — 리더가 켠다, 계획 87)은 PATCH가 지우지
//! 못하므로 선언하지 않으면 지금 값이다.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use orbivisor_cluster::Cluster;
use orbivisor_types::manifest::{ACK_MEMORY_RISK_ANNOTATION, ManifestKind, ManifestState};
use orbivisor_types::node;
use orbivisor_types::resource::Resource;
use orbivisor_types::settings::{SETTINGS_NAME, SettingsSpec};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::{
    Adapter, Check, Done, Fut, Live, Update, World, bad, check_route, lives_of, roundtrip, typed,
    without, write_labels_as,
};
use crate::audit::AuditNote;
use crate::auth::Principal;
use crate::declarative::Problem;
use crate::error::{ApiError, Json};
use crate::settings::{SettingsPatch, patch_settings};
use crate::state::AppState;

/// 제 API로 바꾸는 칸(매니페스트에 없다)
const SERVER: [&str; 3] = ["subscription", "licenses", "image_catalog"];
/// `PATCH /settings`가 바꾸는 칸
const PATCHABLE: &[&str] = &[
    "updates",
    "telemetry",
    "web_origins",
    "api_names",
    "voters",
    "shutdown_policy",
    "ha_reserve",
    "ha_start_concurrency",
    "placement",
    "prometheus",
    "two_factor",
    "cpu",
    "history",
    "acme",
    "dr_max_parallel",
    "metering",
    "overcommit",
    "gpu_policy",
    "memory_reclaim",
    "storage_balance",
    "host_trust",
    "hidden_menus",
];

/// 모든 노드가 알아야 바꿀 수 있는 칸과 그 기능(`patch_settings`와 같다). 계획에서 미리 막는다.
const FEATURES: &[(&str, &str)] = &[
    ("gpu_policy", node::GPU_DEFAULT_POLICY),
    ("memory_reclaim", node::MEMORY_RECLAIM),
    ("storage_balance", node::STORAGE_BALANCE),
    ("hidden_menus", node::ROLE_MENUS),
];

pub(crate) struct SettingsAdapter;

/// 바뀐 맨 위 칸의 PATCH 본문: 칸마다 원하는 값 전체(없어진 칸은 기본값)
fn patch_body(spec: &SettingsSpec, fields: &[String]) -> Value {
    let mut out = Map::new();
    for f in fields {
        let v = match f.as_str() {
            "updates" => json!({ "channel": spec.updates.channel }),
            "telemetry" => json!({
                "enabled": spec.telemetry.enabled,
                "endpoint": spec.telemetry.endpoint.clone().unwrap_or_default(),
            }),
            "web_origins" => json!(spec.web_origins),
            "api_names" => json!(spec.api_names),
            "voters" => json!(spec.voter_limit()),
            "shutdown_policy" => json!(spec.shutdown_policy()),
            "ha_reserve" => spec.ha_reserve.map_or(json!("none"), |r| json!(r)),
            "ha_start_concurrency" => json!(spec.ha_start_concurrency()),
            "dr_max_parallel" => json!(spec.dr_max_parallel()),
            "gpu_policy" => json!(spec.gpu_policy.unwrap_or_default()),
            "memory_reclaim" => {
                json!({ "enabled": spec.memory_reclaim.is_some_and(|r| r.enabled) })
            }
            "storage_balance" => {
                let b = spec.storage_balance();
                json!({ "mode": b.mode, "threshold": b.threshold, "days": b.days, "groups": b.groups })
            }
            // 호스트 신뢰(계획 105): 모드·PCR 전체. `force`는 싣지 않는다 — enforce로 바꿀 때 신뢰되지 않은 노드에 VM이
            // 돌면 400 `untrusted_nodes`(먼저 승인하거나 `settings host-trust --force`).
            "host_trust" => {
                let h = spec.host_trust();
                json!({ "mode": h.mode, "pcrs": h.pcrs,
                        "tpm_ca_pem": h.tpm_ca_pem.unwrap_or_default(),
                        "require_tpm_cert": h.require_tpm_cert,
                        "exec_watch_keys": h.exec_watch_keys })
            }
            "hidden_menus" => json!(spec.hidden_menus.clone().unwrap_or_default()),
            "placement" => {
                let p = spec.placement();
                json!({ "policy": p.policy, "mode": p.mode, "threshold": p.threshold })
            }
            "prometheus" => json!({ "enabled": spec.prometheus_enabled() }),
            "two_factor" => json!(spec.two_factor.clone().unwrap_or_default()),
            "cpu" => {
                let c = spec.cpu.clone().unwrap_or_default();
                json!({ "baseline": c.baseline, "pinned": c.pinned, "auto_flags": c.auto_flags, "mask": c.mask })
            }
            "history" => {
                let h = spec.history();
                json!({ "max_per_resource": h.max_per_resource, "max_age_days": h.max_age_days,
                        "max_total_mib": h.max_total_mib })
            }
            "metering" => {
                let m = spec.metering().unwrap_or_default();
                json!({ "enabled": m.enabled, "hourly_retention_days": m.hourly_retention_days,
                        "retention_years": m.retention_years })
            }
            "acme" => {
                let a = spec.acme();
                json!({ "http_redirect": a.http_redirect, "renew_jitter": a.renew_jitter })
            }
            // 덮어쓰기는 칸마다 다 적는다(없는 칸은 `null` — 지움). 매니페스트에서 빠진 노드는 [`write`]가 `null`로 더한다.
            "overcommit" => match &spec.overcommit {
                None => Value::Null,
                Some(o) => {
                    let nodes: Map<String, Value> = o
                        .nodes
                        .iter()
                        .map(|(id, n)| {
                            (
                                id.to_string(),
                                json!({ "cpu_pct": n.cpu_pct, "memory_pct": n.memory_pct }),
                            )
                        })
                        .collect();
                    json!({ "cpu_pct": o.cpu_pct, "memory_pct": o.memory_pct, "nodes": nodes })
                }
            },
            _ => continue,
        };
        out.insert(f.clone(), v);
    }
    Value::Object(out)
}

/// 원하는 설정(저장 꼴)이 메모리 오버커밋을 지금 확인(`live`의 `memory_ack.max_pct`, 없으면 ×1.0)보다 올리면 그 가장 큰
/// 메모리 %(클러스터·노드 덮어쓰기)다.
fn memory_raise(
    desired: &Value,
    live: Option<&orbivisor_types::overcommit::OvercommitSettings>,
) -> Option<u16> {
    let want: orbivisor_types::overcommit::OvercommitSettings =
        serde_json::from_value(desired.get("overcommit")?.clone()).ok()?;
    let max = want.max_memory_pct();
    let acked = live
        .and_then(|o| o.memory_ack.as_ref())
        .map_or(100, |a| a.max_pct.max(100));
    (max > acked).then_some(max)
}

/// 지금 값(저장 꼴)의 오버커밋 설정
fn live_overcommit(check: &Check<'_>) -> Option<orbivisor_types::overcommit::OvercommitSettings> {
    let o = check.live?.spec.get("overcommit")?;
    serde_json::from_value(o.clone()).ok()
}

/// 문서가 메모리 위험을 확인했나(주석 `orbivisor.io/acknowledge-memory-risk: "true"`)
fn acknowledged(check: &Check<'_>) -> bool {
    check
        .annotations
        .get(ACK_MEMORY_RISK_ANNOTATION)
        .is_some_and(|v| v == "true")
}

/// 원하는 설정을 PATCH로 쓴다.
async fn write(
    state: &Arc<AppState>,
    principal: &Principal,
    revision: Option<u64>,
    spec: &Value,
    fields: &[String],
) -> Result<(), ApiError> {
    let spec: SettingsSpec = typed(spec).map_err(bad)?;
    let mut body = patch_body(&spec, fields);
    if let Some(Value::Object(want)) = body.get_mut("overcommit") {
        // 매니페스트에서 빠진 노드의 덮어쓰기는 지운다(PATCH의 `nodes`는 준 노드만 바꾼다).
        let live = crate::settings::current(&state.cluster)?.spec.overcommit;
        if let Some(Value::Object(nodes)) = want.get_mut("nodes") {
            for id in live.iter().flat_map(|o| o.nodes.keys()) {
                nodes.entry(id.to_string()).or_insert(Value::Null);
            }
        }
        // 지금 확인한 %보다 메모리를 올리면 계획이 문서의 주석(되돌리기는 요청의 `acknowledge_memory_risk`)을 요구했다
        // ([`SettingsAdapter::precheck`] — 리뷰 I5). 그래서 여기 온 올림은 적용하는 주체가 확인한 것이다. 매니페스트에 적힌
        // `memory_ack`은 확인이 아니다(서버가 적는 칸 — 지금 것이 덮으면 [`SettingsAdapter::keep_server_fields`]가 넣는다).
        if memory_raise(&json!({ "overcommit": spec.overcommit }), live.as_ref()).is_some() {
            body["acknowledge_memory_risk"] = json!(true);
        }
    }
    let patch: SettingsPatch = typed(&body).map_err(bad)?;
    let mut headers = axum::http::HeaderMap::new();
    if let Some(r) = revision {
        headers = super::if_match(r);
    }
    Box::pin(patch_settings(
        State(state.clone()),
        principal.clone(),
        AuditNote::detached(),
        headers,
        Json(patch),
    ))
    .await?;
    Ok(())
}

impl Adapter for SettingsAdapter {
    fn lives(&self, cluster: &Cluster) -> Result<Vec<Live>, ApiError> {
        lives_of::<SettingsSpec>(cluster, ManifestKind::Settings)
    }

    /// 제 API(구독·이미지 목록)가 쓰는 칸
    fn server_fields(&self) -> &'static [&'static str] {
        &SERVER
    }

    fn to_manifest(&self, spec: &Value, _world: &World) -> Value {
        without(spec, &SERVER)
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
        let mut spec: SettingsSpec = typed(store)?;
        // 저장하는 꼴로(차례·겹침, 숨긴 것이 없으면 뺌)
        if let Some(menus) = spec.hidden_menus.take() {
            let menus = menus.checked()?;
            spec.hidden_menus = (menus != Default::default()).then_some(menus);
        }
        Ok(serde_json::to_value(spec).expect("a spec serializes"))
    }

    /// 선언하지 않은 구독 키·카탈로그·투표 멤버 상한·계량은 지금 값
    fn keep_server_fields(
        &self,
        _state: &AppState,
        declared: &Value,
        desired: &mut Value,
        live: &Value,
    ) {
        let Some(obj) = desired.as_object_mut() else {
            return;
        };
        for f in SERVER.iter().chain(&["voters", "metering"]) {
            if declared.get(*f).is_none_or(Value::is_null)
                && let Some(v) = live.get(*f)
            {
                obj.insert((*f).into(), v.clone());
            }
        }
        // 메모리 위험 확인(`overcommit.memory_ack`)은 서버가 적는다: 지금 확인이 원하는 메모리 %를 덮으면 지금 것 그대로다
        // (매니페스트에 적지 않아도 어긋남이 아니다).
        let ack = live.pointer("/overcommit/memory_ack");
        if let (Some(ack), Some(Value::Object(want))) = (ack, obj.get_mut("overcommit")) {
            let pct = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
            let mut max = pct(want.get("memory_pct"));
            if let Some(Value::Object(nodes)) = want.get("nodes") {
                for n in nodes.values() {
                    max = max.max(pct(n.get("memory_pct")));
                }
            }
            if max > 100 && pct(ack.get("max_pct")) >= max {
                want.insert("memory_ack".into(), ack.clone());
            }
        }
    }

    fn updatable(&self) -> Update {
        Update::Fields(PATCHABLE)
    }

    fn deletable(&self) -> bool {
        false
    }

    fn may_create(
        &self,
        state: &AppState,
        principal: &Principal,
        _desired: &Value,
        _folder: Option<Uuid>,
    ) -> Result<(), ApiError> {
        check_route(state, principal, ("PATCH", "/settings"), None)
    }

    fn update_route(&self) -> (&'static str, &'static str) {
        ("PATCH", "/settings")
    }

    /// 확인한 메모리 올림: `memory overcommit ×1.3 acknowledged by alice`(`PATCH /settings`의 감사 설명과 같은 꼴)
    fn audit_note(&self, check: &Check<'_>) -> Option<String> {
        let max = memory_raise(check.desired, live_overcommit(check).as_ref())?;
        acknowledged(check).then(|| {
            format!(
                "memory overcommit {} acknowledged by {}",
                orbivisor_types::overcommit::ratio_text(max),
                check.principal.name
            )
        })
    }

    fn delete_route(&self) -> (&'static str, &'static str) {
        ("PATCH", "/settings")
    }

    /// 이름은 `cluster`뿐, 만들 때 제 API의 칸은 쓸 수 없다.
    fn precheck<'a>(&'a self, check: Check<'a>) -> Fut<'a, Vec<Problem>> {
        Box::pin(async move {
            let mut out = Vec::new();
            // 리뷰 I5: 지금 확인한 %보다 메모리를 올리려면 문서가 위험을 확인해야 한다(몰래 확인으로 치지 않는다).
            if let Some(max) = memory_raise(check.desired, live_overcommit(&check).as_ref())
                && !acknowledged(&check)
            {
                out.push(Problem::error(
                    "memory_risk_unacknowledged",
                    format!(
                        "Settings: a memory overcommit ratio of {} is above the acknowledged one and needs an acknowledgement: memory reclaim only takes back what VMs do not use, so if VMs really use more than a node has, the kernel kills VMs. Annotate the document with {ACK_MEMORY_RISK_ANNOTATION}: \"true\" (history restore: acknowledge_memory_risk: true)",
                        orbivisor_types::overcommit::ratio_text(max)
                    ),
                    Some("overcommit.memory_pct".into()),
                ));
            }
            let live = |f: &str| check.live.and_then(|l| l.spec.get(f));
            for (field, feature) in FEATURES {
                let want = check.desired.get(field).filter(|v| !v.is_null());
                if want != live(field).filter(|v| !v.is_null())
                    && let Err(e) = crate::cluster::require_feature(&check.state.cluster, feature)
                {
                    out.push(Problem::error(e.code, e.message, Some((*field).into())));
                }
            }
            if check.name != SETTINGS_NAME {
                out.push(Problem::error(
                    "invalid_request",
                    format!("the settings are named {SETTINGS_NAME:?}"),
                    Some("metadata.name".into()),
                ));
            }
            if check.live.is_none() {
                for f in SERVER {
                    if check.desired.get(f).is_some_and(|v| !v.is_null()) {
                        out.push(Problem::error(
                            "immutable",
                            format!("Settings: {f} is set through its own API, not a manifest"),
                            Some(f.into()),
                        ));
                    }
                }
            }
            Ok(out)
        })
    }

    /// 처음 적용: PATCH가 설정을 만든다(모두 기본값이면 기본 설정을 만든다 — 처리기가 쓰는 꼴과 같다).
    fn create<'a>(
        &'a self,
        state: &'a Arc<AppState>,
        principal: &'a Principal,
        name: String,
        _labels: BTreeMap<String, String>,
        spec: Value,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            if name != SETTINGS_NAME {
                return Err(ApiError::bad_request(format!(
                    "the settings are named {SETTINGS_NAME:?}"
                )));
            }
            let want = roundtrip::<SettingsSpec>(&spec).map_err(bad)?;
            let default = roundtrip::<SettingsSpec>(&json!({})).map_err(bad)?;
            let fields: Vec<String> = PATCHABLE
                .iter()
                .filter(|f| want.get(**f) != default.get(**f))
                .map(|f| f.to_string())
                .collect();
            if !fields.is_empty() {
                write(state, principal, None, &want, &fields).await?;
            }
            let id = match state.cluster.get_by_name::<SettingsSpec>(SETTINGS_NAME)? {
                Some(s) => s.id,
                None => {
                    let created: Resource<SettingsSpec, _> =
                        Resource::new(SETTINGS_NAME, SettingsSpec::default());
                    state.cluster.create(&created).await?;
                    created.id
                }
            };
            Ok(Done { id, task: None })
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
            write(state, principal, Some(live.revision), &desired, &fields).await?;
            Ok(Done {
                id: live.id,
                task: None,
            })
        })
    }

    fn delete<'a>(
        &'a self,
        _state: &'a Arc<AppState>,
        _principal: &'a Principal,
        _live: &'a Live,
    ) -> Fut<'a, Done> {
        Box::pin(async move {
            Err(ApiError::bad_request(
                "the cluster settings cannot be deleted",
            ))
        })
    }

    fn write_labels<'a>(
        &'a self,
        cluster: &'a Cluster,
        id: Uuid,
        revision: u64,
        labels: BTreeMap<String, String>,
    ) -> Fut<'a, ()> {
        write_labels_as::<SettingsSpec>(cluster, id, revision, labels)
    }

    fn create_carries_labels(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 없어진 칸은 기본값 전체로(PATCH의 부분 칸은 "그대로 둠"이라 다 적는다)
    #[test]
    fn patch_bodies_spell_out_whole_fields() {
        let spec: SettingsSpec =
            serde_json::from_value(json!({ "placement": { "mode": "auto" } })).unwrap();
        let fields: Vec<String> = [
            "placement",
            "ha_reserve",
            "history",
            "telemetry",
            "gpu_policy",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let body = patch_body(&spec, &fields);
        assert_eq!(
            body,
            json!({
                "placement": { "policy": "balance", "mode": "auto", "threshold": 15 },
                "ha_reserve": "none",
                "history": { "max_per_resource": 100, "max_age_days": 365, "max_total_mib": 64 },
                "telemetry": { "enabled": false, "endpoint": "" },
                "gpu_policy": "block",
            })
        );
        let _: SettingsPatch = typed(&body).unwrap();
    }

    /// 호스트 신뢰는 모드와 PCR 전체(없으면 off·기본 PCR)
    #[test]
    fn host_trust_bodies_spell_out_mode_and_pcrs() {
        let fields = vec!["host_trust".to_string()];
        let spec: SettingsSpec =
            serde_json::from_value(json!({ "host_trust": { "mode": "enforce", "pcrs": [0, 7] } }))
                .unwrap();
        let body = patch_body(&spec, &fields);
        assert_eq!(
            body,
            json!({ "host_trust": { "mode": "enforce", "pcrs": [0, 7], "tpm_ca_pem": "", "require_tpm_cert": false, "exec_watch_keys": [] } })
        );
        let _: SettingsPatch = typed(&body).unwrap();
        assert_eq!(
            patch_body(&SettingsSpec::default(), &fields),
            json!({ "host_trust": { "mode": "off", "pcrs": [0, 1, 2, 3, 4, 5, 6, 7], "tpm_ca_pem": "", "require_tpm_cert": false, "exec_watch_keys": [] } })
        );
    }

    /// 오버커밋은 칸을 다 적고(덮어쓰기의 없는 칸은 null), 없으면 null(옛 동작)
    #[test]
    fn overcommit_bodies_spell_out_ratios_and_overrides() {
        let id = Uuid::from_u128(7);
        let spec: SettingsSpec = serde_json::from_value(json!({ "overcommit": {
            "cpu_pct": 800, "memory_pct": 100, "nodes": { id.to_string(): { "cpu_pct": 400 } } } }))
        .unwrap();
        let fields = vec!["overcommit".to_string()];
        let body = patch_body(&spec, &fields);
        assert_eq!(
            body,
            json!({ "overcommit": { "cpu_pct": 800, "memory_pct": 100,
                "nodes": { id.to_string(): { "cpu_pct": 400, "memory_pct": null } } } })
        );
        let _: SettingsPatch = typed(&body).unwrap();
        let off = patch_body(&SettingsSpec::default(), &fields);
        assert_eq!(off, json!({ "overcommit": null }));
        let patch: SettingsPatch = typed(&off).unwrap();
        assert!(matches!(patch.overcommit, Some(None)));
    }
}
