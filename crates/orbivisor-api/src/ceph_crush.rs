//! CRUSH 계층을 노드 레이블대로(계획 131-2): `GET /ceph/crush`(읽기 — OSD가 있는 CRUSH 호스트마다 지금 자리와 레이블 `room`·
//! `row`·`rack`이 원하는 자리, 짓지 못하는 까닭)와 `POST /ceph/crush`(admin — `ceph-crush-sync` Task). 레이블이 어긋나면(Ceph 이름
//! 규칙 밖, 같은 이름이 다른 층·호스트와 겹침, 같은 버킷이 다른 부모 아래) 하나도 바꾸지 않는다.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use orbivisor_types::ceph::{
    CephCrushHost, CephCrushMove, CephCrushPlace, CephCrushView, CephReport,
};
use orbivisor_types::node::{CEPH_CRUSH_TOPOLOGY, NodeSpec};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::ceph::{
    busy, pool_node, require_ceph, require_ready, status_unreachable, status_view, unfinished,
};
use crate::cluster::require_feature;
use crate::error::{ApiError, Json};
use crate::state::AppState;
use crate::tasks::create_task;

/// Ceph 버킷 이름으로 쓸 수 있는 레이블 값(`[A-Za-z0-9._-]`, 1~64자, `default` 아님)
fn valid_bucket(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name != "default"
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// 노드 레이블이 원하는 자리(빈 값은 그 층 없음)
fn wanted(labels: &BTreeMap<String, String>) -> CephCrushPlace {
    let get = |k: &str| labels.get(k).filter(|v| !v.is_empty()).cloned();
    CephCrushPlace {
        room: get("room"),
        row: get("row"),
        rack: get("rack"),
    }
}

/// 보고서의 OSD 호스트와 노드 레이블로 맞추기 계획을 짓는다. Orbivisor 노드로 찾지 못한 호스트는 그대로 둔다.
pub(crate) fn plan(
    report: &CephReport,
    labels: &BTreeMap<String, BTreeMap<String, String>>,
) -> CephCrushView {
    let mut hosts: BTreeMap<&str, CephCrushHost> = BTreeMap::new();
    for o in report.osds.iter().filter(|o| !o.host.is_empty()) {
        hosts.entry(o.host.as_str()).or_insert_with(|| {
            let want = o
                .node
                .as_ref()
                .and_then(|n| labels.get(n))
                .map_or_else(|| o.crush.clone(), wanted);
            CephCrushHost {
                host: o.host.clone(),
                node: o.node.clone(),
                moves: want != o.crush,
                now: o.crush.clone(),
                want,
            }
        });
    }
    let mut problems = Vec::new();
    // 버킷 이름 → (층, 부모). 같은 이름은 한 층·한 부모에만 있어야 한다.
    let mut buckets: BTreeMap<&str, (&str, String)> = BTreeMap::new();
    for h in hosts.values() {
        let mut parent = "root=default".to_string();
        for (kind, name) in h.want.levels() {
            if !valid_bucket(name) {
                problems.push(format!(
                    "node {}: label {kind}={name:?} is not a valid Ceph bucket name \
                     (1 to 64 of A-Z a-z 0-9 . _ -)",
                    h.node.as_deref().unwrap_or(&h.host)
                ));
            } else if hosts.contains_key(name) {
                problems.push(format!("{kind} {name:?} has the name of a Ceph host"));
            } else {
                match buckets.get(name) {
                    Some((k, _)) if *k != kind => {
                        problems.push(format!("{name:?} is used both as a {k} and as a {kind}"))
                    }
                    Some((_, p)) if *p != parent => {
                        problems.push(format!("{kind} {name:?} is under both {p} and {parent}"))
                    }
                    _ => {
                        buckets.insert(name, (kind, parent.clone()));
                    }
                }
            }
            parent = format!("{kind}={name}");
        }
    }
    problems.sort();
    problems.dedup();
    CephCrushView {
        hosts: hosts.into_values().collect(),
        problems,
    }
}

/// 노드 이름 → 레이블
fn node_labels(state: &AppState) -> Result<BTreeMap<String, BTreeMap<String, String>>, ApiError> {
    Ok(state
        .cluster
        .list::<NodeSpec>()?
        .1
        .into_iter()
        .map(|n| (n.name, n.labels))
        .collect())
}

async fn current(state: &AppState) -> Result<CephCrushView, ApiError> {
    let ceph = require_ceph(&state.cluster)?;
    require_ready(&ceph)?;
    let view = status_view(state, &ceph, false).await?;
    if view.stale {
        return Err(status_unreachable(&view.error.unwrap_or_default()));
    }
    Ok(plan(&view.report, &node_labels(state)?))
}

/// OSD가 있는 CRUSH 호스트마다 지금 자리(`room`·`row`·`rack`)와 노드 레이블이 원하는 자리, 옮길지, 레이블대로 짓지 못하는 까닭.
#[utoipa::path(get, path = "/ceph/crush", tag = "ceph",
    responses((status = 200, body = CephCrushView), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn get_crush(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<CephCrushView>, ApiError> {
    state.authorize(&principal, Action::Read, Kind::Ceph)?;
    Ok(Json(current(&state).await?))
}

/// CRUSH 호스트를 노드 레이블대로 옮기는 `ceph-crush-sync` Task(202, mon 노드). 레이블이 어긋나면 409 `ceph_crush_invalid`,
/// 옮길 것이 없으면 409 `ceph_crush_in_sync`. 옮기면 그 호스트의 데이터가 새 자리 규칙에 따라 다시 놓일 수 있다.
#[utoipa::path(post, path = "/ceph/crush", tag = "ceph",
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody),
        (status = 503, body = crate::error::ErrorBody)))]
pub async fn sync_crush(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Ceph)?;
    require_feature(&state.cluster, CEPH_CRUSH_TOPOLOGY)?;
    let view = current(&state).await?;
    if !view.problems.is_empty() {
        return Err(ApiError::conflict(
            "ceph_crush_invalid",
            format!(
                "the node labels cannot build the CRUSH tree: {}",
                view.problems.join("; ")
            ),
        ));
    }
    let moves: Vec<CephCrushMove> = view
        .hosts
        .into_iter()
        .filter(|h| h.moves)
        .map(|h| CephCrushMove {
            host: h.host,
            place: h.want,
        })
        .collect();
    if moves.is_empty() {
        return Err(ApiError::conflict(
            "ceph_crush_in_sync",
            "every Ceph host is already where its node labels put it",
        ));
    }
    let ceph = require_ceph(&state.cluster)?;
    if let Some(t) = unfinished(&state.cluster, ceph.id)?
        .into_iter()
        .find(|t| matches!(t.spec.op, TaskOp::CephCrushSync { .. }))
    {
        return Err(busy(&state.cluster, t.id, t.spec.node)?);
    }
    let node = pool_node(&state, &ceph)?;
    audit.detail(describe(&moves));
    let task = create_task(
        &state.cluster,
        TaskOp::CephCrushSync { moves },
        ceph.id,
        node,
    )
    .await?;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// 감사 설명: `ceph crush sync node1 room=hall/rack=r1, node2 root`
fn describe(moves: &[CephCrushMove]) -> String {
    let each: Vec<String> = moves
        .iter()
        .map(|m| {
            let path: Vec<String> = m.place.levels().map(|(k, n)| format!("{k}={n}")).collect();
            if path.is_empty() {
                format!("{} root", m.host)
            } else {
                format!("{} {}", m.host, path.join("/"))
            }
        })
        .collect();
    format!("ceph crush sync {}", each.join(", "))
}

#[cfg(test)]
mod tests {
    use orbivisor_types::ceph::OsdReport;

    use super::*;

    fn osd(id: u32, host: &str, node: Option<&str>, rack: Option<&str>) -> OsdReport {
        OsdReport {
            id,
            host: host.into(),
            up: true,
            in_: true,
            node: node.map(Into::into),
            crush: CephCrushPlace {
                rack: rack.map(Into::into),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn labels(list: &[(&str, &[(&str, &str)])]) -> BTreeMap<String, BTreeMap<String, String>> {
        list.iter()
            .map(|(n, l)| {
                (
                    n.to_string(),
                    l.iter()
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                )
            })
            .collect()
    }

    #[test]
    fn plans_moves_from_node_labels() {
        let report = CephReport {
            osds: vec![
                osd(0, "node1", Some("node1"), None),
                osd(1, "node1", Some("node1"), None),
                osd(2, "node2", Some("node2"), Some("r1")),
                osd(3, "far", None, Some("r9")),
            ],
            ..Default::default()
        };
        let view = plan(
            &report,
            &labels(&[
                ("node1", &[("rack", "r1"), ("zone", "z")]),
                ("node2", &[("rack", "r1")]),
            ]),
        );
        assert!(view.problems.is_empty(), "{:?}", view.problems);
        let moves: Vec<(&str, bool)> = view
            .hosts
            .iter()
            .map(|h| (h.host.as_str(), h.moves))
            .collect();
        // 노드가 아닌 호스트(far)는 그대로
        assert_eq!(moves, [("far", false), ("node1", true), ("node2", false)]);
        assert_eq!(view.hosts[1].want.rack.as_deref(), Some("r1"));
        assert_eq!(
            describe(&[
                CephCrushMove {
                    host: "node1".into(),
                    place: CephCrushPlace {
                        room: Some("hall".into()),
                        row: None,
                        rack: Some("r1".into()),
                    },
                },
                CephCrushMove {
                    host: "node2".into(),
                    place: CephCrushPlace::default(),
                },
            ]),
            "ceph crush sync node1 room=hall/rack=r1, node2 root"
        );
    }

    #[test]
    fn refuses_labels_that_cannot_build_a_tree() {
        let report = CephReport {
            osds: vec![
                osd(0, "node1", Some("node1"), None),
                osd(1, "node2", Some("node2"), None),
                osd(2, "node3", Some("node3"), None),
            ],
            ..Default::default()
        };
        type Labels<'a> = &'a [(&'a str, &'a str)];
        let cases: [(Labels, Labels, &str); 4] = [
            (&[("rack", "a b")], &[], "label rack=\"a b\" is not a valid"),
            (&[("rack", "node3")], &[], "has the name of a Ceph host"),
            (&[("rack", "x")], &[("row", "x")], "used both as a"),
            (
                &[("rack", "r1"), ("row", "w1")],
                &[("rack", "r1"), ("row", "w2")],
                "is under both",
            ),
        ];
        for (one, two, want) in cases {
            let view = plan(&report, &labels(&[("node1", one), ("node2", two)]));
            assert!(
                view.problems.iter().any(|p| p.contains(want)),
                "{want}: {:?}",
                view.problems
            );
        }
    }
}
