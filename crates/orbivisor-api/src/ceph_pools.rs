//! 이미 있는 Ceph 풀의 정책 바꾸기(계획 131-1): `POST /ceph/pools/{pool}/preview`(읽기 — 무엇이 일어나는지)와
//! `POST /ceph/pools/{pool}/policy`(admin — `ceph-pool-change` Task). 확인과 셈은 지금 읽은 Ceph 보고서로 하고([`plan_change`]),
//! 위험한 조합(자리보다 큰 size, size보다 큰 min_size, 확인 없는 min_size 1)은 거절한다.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use orbivisor_types::ceph::{
    CephFailureDomain, CephPlacement, CephPoolChange, CephPoolChangePreview, CephPoolChangeRequest,
    CephPoolPolicy, CephPoolSettings, CephReport, OsdReport, PoolReport,
};
use orbivisor_types::node::{CEPH_CRUSH_TOPOLOGY, CEPH_POOL_CHANGE};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::ceph::{
    busy, not_ready, pool_node, require_ceph, require_ready, status_unreachable, status_view,
    unfinished,
};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::state::AppState;
use crate::tasks::create_task;

/// 장애 영역의 CRUSH 이름(규칙의 `choose` 단위)
pub(crate) fn domain_name(domain: CephFailureDomain) -> &'static str {
    domain.crush_type()
}

/// 자리 수를 알리는 단위(영어 오류 글)
pub(crate) fn unit_name(domain: CephFailureDomain) -> &'static str {
    match domain {
        CephFailureDomain::Host => "hosts",
        CephFailureDomain::Osd => "OSDs",
        CephFailureDomain::Rack => "racks",
        CephFailureDomain::Row => "rows",
        CephFailureDomain::Room => "rooms",
    }
}

/// 사본(조각)을 나눠 둘 수 있는 자리 수: 장치 종류 `class`가 맞는 up·in OSD의 장애 영역 수(호스트를 모르는 OSD는 호스트로 세지
/// 않는다)
pub(crate) fn places(osds: &[OsdReport], class: Option<&str>, domain: CephFailureDomain) -> u32 {
    let fit = osds
        .iter()
        .filter(|o| o.up && o.in_ && class.is_none_or(|c| o.class.as_deref() == Some(c)));
    // 랙·줄·방은 그 층 아래에 있는 OSD만 센다(계획 131-2 — root 바로 아래의 호스트는 CRUSH가 고르지 않는다).
    let mut names: Vec<&str> = match domain {
        CephFailureDomain::Osd => return fit.count() as u32,
        CephFailureDomain::Host => fit.map(|o| o.host.as_str()).collect(),
        topology => fit.filter_map(|o| o.crush.of(topology)).collect(),
    };
    names.retain(|n| !n.is_empty());
    names.sort_unstable();
    names.dedup();
    names.len() as u32
}

/// Ceph 기본 min_size 셈(`osd_pool_default_min_size` 0 — size에서 size의 절반을 뺀다)
fn default_min_size(size: u32) -> u32 {
    size - size / 2
}

/// 풀의 지금 값(보고서에 min_size가 없으면 기본 셈)
fn settings_of(p: &PoolReport) -> CephPoolSettings {
    let size = p.size.unwrap_or(0);
    CephPoolSettings {
        size,
        min_size: p.min_size.unwrap_or_else(|| default_min_size(size)),
        device_class: p.device_class.clone(),
        failure_domain: p.failure_domain.clone(),
        rule: p.crush_rule.clone(),
    }
}

/// 정책 바꾸기를 확인하고 Task가 할 일과 미리 보기를 셈한다. 거절은 [`ApiError`](400·404·409)다.
pub(crate) fn plan_change(
    report: &CephReport,
    pool: &str,
    req: &CephPoolChangeRequest,
) -> Result<(CephPoolChange, CephPoolChangePreview), ApiError> {
    let found = report
        .pools
        .iter()
        .find(|p| p.name == pool)
        .ok_or_else(|| ApiError::not_found(format!("Ceph pool {pool} does not exist")))?;
    if found.erasure {
        return Err(ApiError::conflict(
            "ceph_pool_erasure",
            format!("Ceph pool {pool} is erasure-coded; its k+m and placement cannot change"),
        ));
    }
    let Some(storage_pool) = found.orbivisor_pool.clone() else {
        return Err(ApiError::conflict(
            "ceph_pool_foreign",
            format!(
                "Ceph pool {pool} is not an Orbivisor storage pool; change it with ceph by hand"
            ),
        ));
    };
    if let Some(p) = &req.placement {
        CephPoolPolicy {
            device_class: p.device_class.clone(),
            ..Default::default()
        }
        .validate()
        .map_err(ApiError::bad_request)?;
        let data = orbivisor_driver::ceph::policy::data_pool(pool);
        if report.pools.iter().any(|d| d.name == data && d.erasure) {
            return Err(ApiError::conflict(
                "ceph_pool_erasure",
                format!(
                    "the data of {pool} is in the erasure-coded pool {data}; its placement cannot \
                     change (size and min_size of the metadata pool can)"
                ),
            ));
        }
    }
    if let Some(size) = req.size
        && !(1..=3).contains(&size)
    {
        return Err(ApiError::bad_request("size must be 1, 2 or 3"));
    }
    let before = settings_of(found);
    let size = req.size.map_or(before.size, u32::from);
    let min_size = match (req.min_size, req.size) {
        (Some(m), _) => u32::from(m),
        // size만 바꾸면 Ceph가 하듯 기본 셈으로 함께 맞춘다.
        (None, Some(_)) => default_min_size(size),
        (None, None) => before.min_size,
    };
    if min_size < 1 || min_size > size {
        return Err(ApiError::bad_request(format!(
            "min_size must be 1 to {size} (the size)"
        )));
    }
    let placement = req.placement.clone();
    let (class, domain) = match &placement {
        Some(p) => (p.device_class.clone(), Some(p.failure_domain)),
        None => (before.device_class.clone(), None),
    };
    // 장애 영역을 모르면(사람이 만든 규칙) 호스트로 센다.
    let count_domain = domain.unwrap_or(match before.failure_domain.as_deref() {
        Some("osd") => CephFailureDomain::Osd,
        Some("rack") => CephFailureDomain::Rack,
        Some("row") => CephFailureDomain::Row,
        Some("room") => CephFailureDomain::Room,
        _ => CephFailureDomain::Host,
    });
    let places = places(&report.osds, class.as_deref(), count_domain);
    let unit = unit_name(count_domain);
    // min_size만 바꾸면 사본이 놓인 곳은 그대로다(이미 자리가 모자란 풀도 min_size는 바꿀 수 있다).
    let moves_copies = req.size.is_some() || placement.is_some();
    if moves_copies && places == 0 {
        return Err(not_ready(match &class {
            Some(c) => format!("no OSD of device class {c} is up; add one first"),
            None => "no OSD is up".into(),
        }));
    }
    if moves_copies && size > places {
        return Err(ApiError::bad_request(format!(
            "size {size} needs OSDs on at least {size} {unit} (now {places})"
        )));
    }
    let rule = match &placement {
        Some(p) => Some(
            orbivisor_driver::ceph::policy::replicated_rule(
                p.device_class.as_deref(),
                p.failure_domain,
            )
            .unwrap_or_else(|| orbivisor_driver::ceph::policy::DEFAULT_RULE.to_string()),
        ),
        None => before.rule.clone(),
    };
    let after = CephPoolSettings {
        size,
        min_size,
        device_class: class,
        failure_domain: domain
            .map(|d| domain_name(d).to_string())
            .or_else(|| before.failure_domain.clone()),
        rule,
    };
    let moves_data = placement.is_some() && after.rule != before.rule;
    let change = CephPoolChange {
        size: (size != before.size || req.size.is_some() && min_size != before.min_size)
            .then_some(size as u8),
        min_size: (min_size != before.min_size || req.size.is_some() && size != before.size)
            .then_some(min_size as u8),
        placement: placement.filter(|_| moves_data),
    };
    if change == CephPoolChange::default() {
        return Err(ApiError::bad_request(format!(
            "Ceph pool {pool} already has this policy"
        )));
    }
    // min_size 1은 사본 하나만 남아도 쓰기를 받는다 — 새로 그렇게 되면 따로 확인한다.
    let newly_one = min_size == 1 && (before.min_size != 1 || size == 1 && before.size != 1);
    if newly_one && !req.allow_min_size_one {
        return Err(ApiError::conflict(
            "ceph_min_size_one",
            format!(
                "with min_size 1 Ceph accepts writes on a single copy and losing it loses data; \
                 pass allow_min_size_one to change {pool} anyway"
            ),
        ));
    }
    let stored = found.stored_bytes;
    let written = if moves_data {
        stored.saturating_mul(u64::from(size))
    } else {
        stored.saturating_mul(u64::from(size.saturating_sub(before.size)))
    };
    let freed = stored.saturating_mul(u64::from(before.size.saturating_sub(size)));
    let loss_blocks_io = size.saturating_sub(1) < min_size;
    let refill = places > size;
    let mut warnings = Vec::new();
    if min_size == 1 {
        warnings.push("min-size-one");
    }
    if loss_blocks_io {
        warnings.push("loss-blocks-io");
    }
    if !refill {
        warnings.push("no-refill");
    }
    if count_domain == CephFailureDomain::Osd {
        warnings.push("osd-domain");
    }
    if moves_data {
        warnings.push("moves-data");
    }
    let preview = CephPoolChangePreview {
        pool: pool.to_string(),
        storage_pool,
        before,
        after,
        places,
        moves_data,
        written_bytes: written,
        freed_bytes: freed,
        loss_blocks_io,
        refill,
        warnings: warnings.into_iter().map(str::to_string).collect(),
    };
    Ok((change, preview))
}

/// 지금 읽은 보고서로 확인한다(읽지 못했으면 503 `ceph_unreachable` — 오래된 보고서로 바꾸지 않는다).
async fn checked(
    state: &AppState,
    pool: &str,
    req: &CephPoolChangeRequest,
) -> Result<(CephPoolChange, CephPoolChangePreview), ApiError> {
    require_feature(&state.cluster, CEPH_POOL_CHANGE)?;
    if req
        .placement
        .as_ref()
        .is_some_and(|p| p.failure_domain.is_topology())
    {
        require_feature(&state.cluster, CEPH_CRUSH_TOPOLOGY)?;
    }
    let ceph = require_ceph(&state.cluster)?;
    require_ready(&ceph)?;
    let view = status_view(state, &ceph, false).await?;
    if view.stale {
        return Err(status_unreachable(&view.error.unwrap_or_default()));
    }
    plan_change(&view.report, pool, req)
}

/// 이미 있는 Ceph 풀 `pool`의 정책을 바꾸면 무엇이 일어나는지(바꾸지 않는다): 지금·바뀐 값, 자리 수, 데이터 옮김, 장애 영역 하나를
/// 잃을 때 I/O 멈춤·다시 채울 자리, 경고. 바꾸기와 같은 확인을 해 거절도 같다.
#[utoipa::path(post, path = "/ceph/pools/{pool}/preview", tag = "ceph",
    params(("pool" = String, Path, description = "Ceph 풀 이름")),
    request_body = CephPoolChangeRequest,
    responses((status = 200, body = CephPoolChangePreview), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn preview_pool_change(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(pool): Path<String>,
    Json(req): Json<CephPoolChangeRequest>,
) -> Result<Json<CephPoolChangePreview>, ApiError> {
    state.authorize(&principal, Action::Read, Kind::Ceph)?;
    let (_, preview) = checked(&state, &pool, &req).await?;
    Ok(Json(preview))
}

/// 이미 있는 Ceph 풀 `pool`(Orbivisor 스토리지 풀)의 정책을 바꾸는 `ceph-pool-change` Task(202, 온라인 mon 노드 가운데 id가
/// 가장 작은 노드). size 1~3, min_size 1~size, size가 자리 수보다 크면 400. min_size 1이 되면 `allow_min_size_one`이 있어야
/// 한다(409 `ceph_min_size_one`). 남의 풀 409 `ceph_pool_foreign`, 이레이저 코딩 409 `ceph_pool_erasure`, 같은 풀의 바꾸기가
/// 돌면 409 `ceph_busy`.
#[utoipa::path(post, path = "/ceph/pools/{pool}/policy", tag = "ceph",
    params(("pool" = String, Path, description = "Ceph 풀 이름")),
    request_body = CephPoolChangeRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn change_pool(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(pool): Path<String>,
    Json(req): Json<CephPoolChangeRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    let (change, _) = checked(&state, &pool, &req).await?;
    let ceph = require_ceph(&state.cluster)?;
    if let Some(t) = unfinished(&state.cluster, ceph.id)?
        .into_iter()
        .find(|t| matches!(&t.spec.op, TaskOp::CephPoolChange { pool: p, .. } if *p == pool))
    {
        return Err(busy(&state.cluster, t.id, t.spec.node)?);
    }
    let node = pool_node(&state, &ceph)?;
    audit.detail(describe(&pool, &change));
    let op = TaskOp::CephPoolChange { pool, change };
    let task = create_task(&state.cluster, op, ceph.id, node).await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 감사 기록의 설명(`ceph pool policy vms size 2 min_size 1 class ssd domain host`)
fn describe(pool: &str, change: &CephPoolChange) -> String {
    let mut s = format!("ceph pool policy {pool}");
    if let Some(size) = change.size {
        s.push_str(&format!(" size {size}"));
    }
    if let Some(min) = change.min_size {
        s.push_str(&format!(" min_size {min}"));
    }
    if let Some(CephPlacement {
        device_class,
        failure_domain,
    }) = &change.placement
    {
        s.push_str(&format!(
            " class {} domain {}",
            device_class.as_deref().unwrap_or("any"),
            domain_name(*failure_domain)
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn osd(id: u32, host: &str, class: &str) -> OsdReport {
        OsdReport {
            id,
            host: host.into(),
            up: true,
            in_: true,
            class: Some(class.into()),
            ..Default::default()
        }
    }

    /// 호스트 셋(hdd 셋, ssd 둘)과 Orbivisor 풀 vms(size 3·min 2·기본 규칙), 남의 풀, EC 풀
    fn report() -> CephReport {
        CephReport {
            osds: vec![
                osd(0, "n1", "hdd"),
                osd(1, "n2", "hdd"),
                osd(2, "n3", "hdd"),
                osd(3, "n1", "ssd"),
                osd(4, "n2", "ssd"),
            ],
            pools: vec![
                PoolReport {
                    name: "vms".into(),
                    size: Some(3),
                    min_size: Some(2),
                    crush_rule: Some("replicated_rule".into()),
                    failure_domain: Some("host".into()),
                    orbivisor_pool: Some("vms".into()),
                    stored_bytes: 100,
                    ..Default::default()
                },
                PoolReport {
                    name: "other".into(),
                    size: Some(3),
                    ..Default::default()
                },
                PoolReport {
                    name: "big".into(),
                    size: Some(3),
                    orbivisor_pool: Some("big".into()),
                    ..Default::default()
                },
                PoolReport {
                    name: "big-data".into(),
                    erasure: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    fn req(v: serde_json::Value) -> CephPoolChangeRequest {
        serde_json::from_value(v).unwrap()
    }

    fn refused(pool: &str, v: serde_json::Value) -> (StatusCode, String, String) {
        let e = plan_change(&report(), pool, &req(v)).unwrap_err();
        (e.status, e.code.to_string(), e.message)
    }

    /// 계획 131-2: 랙 장애 영역의 자리는 랙 아래 OSD의 랙 수다.
    #[test]
    fn counts_racks_only_under_racks() {
        let mut osds = report().osds;
        osds[0].crush.rack = Some("r1".into());
        osds[1].crush.rack = Some("r1".into());
        osds[2].crush.rack = Some("r2".into());
        assert_eq!(places(&osds, None, CephFailureDomain::Rack), 2);
        assert_eq!(places(&osds, Some("ssd"), CephFailureDomain::Rack), 0);
        assert_eq!(places(&osds, None, CephFailureDomain::Row), 0);
        assert_eq!(places(&osds, None, CephFailureDomain::Host), 3);
    }

    #[test]
    fn refuses_unsafe_or_foreign_changes() {
        use serde_json::json;
        let cases = [
            (
                "nope",
                json!({ "size": 2 }),
                404,
                "Ceph pool nope does not exist",
            ),
            (
                "other",
                json!({ "size": 2 }),
                409,
                "Ceph pool other is not an Orbivisor storage pool; change it with ceph by hand",
            ),
            (
                "big-data",
                json!({ "size": 2 }),
                409,
                "Ceph pool big-data is erasure-coded; its k+m and placement cannot change",
            ),
            (
                "vms",
                json!({}),
                400,
                "Ceph pool vms already has this policy",
            ),
            (
                "vms",
                json!({ "size": 3 }),
                400,
                "Ceph pool vms already has this policy",
            ),
            ("vms", json!({ "size": 4 }), 400, "size must be 1, 2 or 3"),
            (
                "vms",
                json!({ "min_size": 0 }),
                400,
                "min_size must be 1 to 3 (the size)",
            ),
            (
                "vms",
                json!({ "min_size": 4 }),
                400,
                "min_size must be 1 to 3 (the size)",
            ),
            (
                "vms",
                json!({ "placement": { "device_class": "ssd" } }),
                400,
                "size 3 needs OSDs on at least 3 hosts (now 2)",
            ),
            (
                "vms",
                json!({ "placement": { "device_class": "nvme" } }),
                409,
                "no OSD of device class nvme is up; add one first",
            ),
            (
                "vms",
                json!({ "placement": { "device_class": "SSD" } }),
                400,
                "device class \"SSD\" must be 1 to 32 lowercase letters or digits (hdd, ssd, nvme)",
            ),
            (
                "vms",
                json!({ "size": 2 }),
                409,
                "with min_size 1 Ceph accepts writes on a single copy and losing it loses data; \
                 pass allow_min_size_one to change vms anyway",
            ),
            (
                "big",
                json!({ "placement": { "failure_domain": "osd" } }),
                409,
                "the data of big is in the erasure-coded pool big-data; its placement cannot \
                 change (size and min_size of the metadata pool can)",
            ),
        ];
        for (pool, body, status, message) in cases {
            let (s, _, m) = refused(pool, body.clone());
            assert_eq!((s.as_u16(), m.as_str()), (status, message), "{pool} {body}");
        }
        assert_eq!(refused("vms", json!({ "size": 2 })).1, "ceph_min_size_one");
    }

    #[test]
    fn previews_what_a_change_does() {
        use serde_json::json;
        // size 2(min 1 확인): 사본 하나가 비고, 하나를 잃어도 I/O는 계속, 다시 채울 자리 있음
        let (change, p) = plan_change(
            &report(),
            "vms",
            &req(json!({ "size": 2, "allow_min_size_one": true })),
        )
        .unwrap();
        assert_eq!(
            change,
            CephPoolChange {
                size: Some(2),
                min_size: Some(1),
                placement: None
            }
        );
        assert_eq!((p.after.size, p.after.min_size), (2, 1));
        assert_eq!((p.written_bytes, p.freed_bytes), (0, 100));
        assert!(!p.loss_blocks_io && p.refill && !p.moves_data);
        assert_eq!(p.warnings, ["min-size-one"]);
        assert_eq!(p.storage_pool, "vms");

        // min_size 3: 하나만 잃어도 I/O가 멈추고 다시 채울 자리도 없다.
        let (change, p) = plan_change(&report(), "vms", &req(json!({ "min_size": 3 }))).unwrap();
        assert_eq!(
            change,
            CephPoolChange {
                min_size: Some(3),
                ..Default::default()
            }
        );
        assert!(p.loss_blocks_io && !p.refill);
        assert_eq!(p.warnings, ["loss-blocks-io", "no-refill"]);

        // 자리를 osd로: 규칙이 바뀌어 데이터를 옮긴다(사본 셋 모두).
        let (change, p) = plan_change(
            &report(),
            "vms",
            &req(json!({ "placement": { "failure_domain": "osd" } })),
        )
        .unwrap();
        assert_eq!(
            change.placement,
            Some(CephPlacement {
                device_class: None,
                failure_domain: CephFailureDomain::Osd
            })
        );
        assert_eq!((change.size, change.min_size), (None, None));
        assert!(p.moves_data);
        assert_eq!(p.after.rule.as_deref(), Some("opl-rep-any-osd"));
        assert_eq!(p.places, 5);
        assert_eq!(p.written_bytes, 300);
        assert_eq!(p.warnings, ["osd-domain", "moves-data"]);
        // 같은 자리(기본)는 바꿀 것이 없다.
        let (s, _, _) = refused("vms", json!({ "placement": {} }));
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(
            describe("vms", &change),
            "ceph pool policy vms class any domain osd"
        );
    }
}
