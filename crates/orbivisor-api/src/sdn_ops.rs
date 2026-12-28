//! SDN 중앙·chassis 일의 몸(계획 92-2): 첫 세우기·중앙 더하기·빼기·chassis 설치. API 처리기(`sdn.rs` — 권한·감사)와
//! 자동 관리자(`sdn_auto.rs` — 사람 없이)가 같은 검사·409·`pending` 잡기를 쓴다. 감사 설명은 `note`로 넘긴다(처리기는
//! 감사 항목에, 관리자는 시스템 항목에 적는다 — 검사가 그 뒤에 실패해도 처리기의 감사 기록은 계획 92 전과 같다).

use std::net::IpAddr;

use axum::http::StatusCode;
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::node::{Node, NodeSpec, SDN, SDN_FAILOVER};
use orbivisor_types::resource::Resource;
use orbivisor_types::sdn::{
    MAX_CENTRALS, SDN_NAME, Sdn, SdnAuto, SdnAutoState, SdnPhase, SdnSpec, central_address,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use uuid::Uuid;

use crate::cluster::require_feature;
use crate::error::ApiError;
use crate::resources::lookup;
use crate::sdn::{
    HVF, central_ip, central_node, check_busy, create_exclusive, find_sdn, half_member,
    is_central_op, live_central, not_ready, ovn_node, request_node, require_ready, unfinished,
};
use crate::state::AppState;
use crate::tasks::create_task;

/// 감사 설명을 받는 곳
pub(crate) type Note<'a> = &'a mut (dyn FnMut(String) + Send);

/// 첫 세우기(`POST /sdn`의 몸): 노드 `key`에 `sdn-init` Task를 만든다. 검사·409는 처리기의 글과 같다.
pub(crate) async fn init(
    state: &AppState,
    key: &str,
    address: Option<IpAddr>,
    note: Note<'_>,
) -> Result<Task, ApiError> {
    require_feature(&state.cluster, SDN)?;
    let node = central_node(state, key)?;
    let existing = find_sdn(&state.cluster)?;
    // 같은 노드에서 끝나지 않은 첫 세우기를 주소 없이 다시 하면 지난번 주소로 이어서 한다(리뷰 1 I-7 — 기본 주소로
    // 바뀌면 이미 만든 DB의 Raft 주소와 단위가 어긋난다).
    let given = address.or_else(|| {
        existing
            .as_ref()
            .filter(|s| s.status.phase != SdnPhase::Ready && s.status.init_node == Some(node.id))
            .and_then(|s| s.status.init_address)
    });
    let address_ip = central_ip(&node, given)?;
    let moved = match &existing {
        Some(sdn) => moved_init(state, sdn, &node)?,
        None => None,
    };
    let check = |sdn: Option<&Sdn>| -> Result<(), ApiError> {
        let Some(sdn) = sdn else {
            return Ok(());
        };
        let s = &sdn.status;
        if s.phase == SdnPhase::Ready {
            // 준비된 SDN에서는 첫 세우기 노드가 아직 중앙일 때만 다시 한다(멈춘 단위·빠진 chassis 고치기).
            if s.init_node != Some(node.id) || !s.centrals.iter().any(|c| c.node == node.id) {
                return Err(ApiError::conflict(
                    "sdn_exists",
                    "SDN (OVN) is already set up; add central nodes with `sdn central add`",
                ));
            }
            if let Some(c) = s.centrals.iter().find(|c| c.node == node.id)
                && address.is_some_and(|a| a.to_canonical() != c.address)
            {
                return Err(ApiError::conflict(
                    "sdn_exists",
                    format!(
                        "node {:?} is an OVN central on {}; retry without address",
                        node.name, c.address
                    ),
                ));
            }
        }
        let abandoned = moved_init(state, sdn, &node)?;
        check_busy(&state.cluster, sdn, abandoned)
    };
    let mut detail = format!("sdn init {} (address {address_ip})", node.name);
    if existing.is_some() {
        detail.push_str(", retry");
    }
    if let Some(old) = moved {
        let name = crate::backups::node_name(state, old).unwrap_or_else(|_| old.to_string());
        detail.push_str(&format!(", moved from {name}"));
    }
    note(detail);
    let op = TaskOp::SdnInit {
        address: given.map(|a| a.to_canonical()),
    };
    let task = create_exclusive(state, op, node.id, check, |s| {
        s.init_node = Some(node.id);
        if s.phase != SdnPhase::Ready {
            s.init_address = Some(address_ip);
        }
    })
    .await?;
    if let Some(old) = moved {
        abandon_tasks(&state.cluster, old, &node.name).await?;
    }
    Ok(task)
}

/// 첫 세우기를 다른 노드 `node`에서 다시 하려 하면: 옛 첫 세우기 노드가 지워졌거나 꺼져 있고 아직 중앙이 없으면 그
/// 노드를 돌려주고 옮기게 한다. 아니면 409 `sdn_exists`(그 노드에서 다시 하라). 같은 노드면 None
fn moved_init(state: &AppState, sdn: &Sdn, node: &Node) -> Result<Option<Uuid>, ApiError> {
    let Some(init) = sdn.status.init_node.filter(|init| *init != node.id) else {
        return Ok(None);
    };
    if sdn.status.phase == SdnPhase::Ready {
        // 준비된 SDN의 다시 하기는 위에서 거절한다.
        return Ok(None);
    }
    let other = state.cluster.get::<NodeSpec>(init)?;
    if sdn.status.centrals.is_empty() && other.as_ref().is_none_or(|n| !n.status.online) {
        return Ok(Some(init));
    }
    let name = other.map_or_else(|| init.to_string(), |n| n.name);
    Err(ApiError::conflict(
        "sdn_exists",
        format!("SDN (OVN) is being set up on node {name:?}; retry there"),
    ))
}

/// 첫 세우기를 노드 `old`에서 `to`로 옮겼으면 `old`의 끝나지 않은 SDN Task를 실패로 끝낸다(리비전 확인 쓰기). 이미 돌고
/// 있던 Task는 자리를 잃어 스스로 멈춘다.
async fn abandon_tasks(cluster: &Cluster, old: Uuid, to: &str) -> Result<(), ApiError> {
    let error = format!("the SDN (OVN) setup was moved to node {to:?}");
    loop {
        let tasks: Vec<Task> = unfinished(cluster)?
            .into_iter()
            .filter(|t| t.spec.node == old && is_central_op(&t.spec.op))
            .collect();
        let Some(t) = tasks.first() else {
            return Ok(());
        };
        let failed = TaskStatus::finished(
            orbivisor_types::task::TaskState::Failed,
            Some(error.clone()),
            Some(&t.status),
        );
        match cluster
            .update_status_checked::<TaskSpec>(t.id, t.revision, &failed)
            .await
        {
            Ok(_) | Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
            Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// 중앙 수가 짝수면 그 경고(장애를 하나 적은 홀수만큼만 견딘다)
pub(crate) fn even_warning(count: usize) -> Option<String> {
    count.is_multiple_of(2).then(|| {
        format!(
            "SDN (OVN) will have {count} central nodes; an even number tolerates no more failures than one fewer; \
             use 3 or 5"
        )
    })
}

/// 중앙 더하기(`POST /sdn/centrals`의 몸): `sdn-central-add` Task와 짝수 경고(있을 때)
pub(crate) async fn add_central(
    state: &AppState,
    key: &str,
    note: Note<'_>,
) -> Result<(Task, Option<String>), ApiError> {
    require_feature(&state.cluster, SDN)?;
    require_ready(&state.cluster)?;
    let node = central_node(state, key)?;
    central_ip(&node, None)?;
    let check = |sdn: Option<&Sdn>| -> Result<(), ApiError> {
        let Some(sdn) = sdn else {
            return Err(not_ready("SDN (OVN) is not set up"));
        };
        if sdn.status.phase != SdnPhase::Ready {
            return Err(not_ready("SDN (OVN) is still being set up"));
        }
        if sdn.status.centrals.iter().any(|c| c.node == node.id) {
            return Err(ApiError::conflict(
                "sdn_exists",
                format!("node {:?} is already an OVN central", node.name),
            ));
        }
        if sdn.status.centrals.len() >= MAX_CENTRALS {
            return Err(ApiError::conflict(
                "sdn_limit",
                format!("SDN (OVN) can have at most {MAX_CENTRALS} central nodes"),
            ));
        }
        check_busy(&state.cluster, sdn, None)
    };
    let count = require_ready(&state.cluster)?.status.centrals.len() + 1;
    note(format!("sdn central add {}", node.name));
    let task = create_exclusive(state, TaskOp::SdnCentralAdd, node.id, check, |_| {}).await?;
    Ok((task, even_warning(count)))
}

/// 죽은 하나뿐인 중앙 대신 노드 `key`에 새 중앙을 세우는 `sdn-central-rebuild` Task(계획 186). 자동 관리자만 부른다 — 언제 해도
/// 되는지는 [`orbivisor_types::sdn::auto::plan`]이 정하고, 여기서는 옛 중앙이 그새 돌아왔는지만 다시 본다.
pub(crate) async fn rebuild_central(
    state: &AppState,
    key: &str,
    note: Note<'_>,
) -> Result<Task, ApiError> {
    require_feature(&state.cluster, SDN_FAILOVER)?;
    let sdn = require_ready(&state.cluster)?;
    let node = central_node(state, key)?;
    central_ip(&node, None)?;
    let check = |sdn: Option<&Sdn>| -> Result<(), ApiError> {
        let Some(sdn) = sdn else {
            return Err(not_ready("SDN (OVN) is not set up"));
        };
        let gone = match sdn.status.centrals.as_slice() {
            [c] if c.node != node.id => state
                .cluster
                .get::<NodeSpec>(c.node)?
                .is_none_or(|n| !n.status.online),
            _ => false,
        };
        if !gone {
            return Err(ApiError::conflict(
                "sdn_exists",
                "only a single OVN central that is offline can be rebuilt on another node",
            ));
        }
        check_busy(&state.cluster, sdn, None)
    };
    let old = sdn.status.centrals.first().map(|c| c.node);
    let old = old.map_or_else(String::new, |id| {
        crate::backups::node_name(state, id).unwrap_or_else(|_| id.to_string())
    });
    note(format!(
        "sdn central rebuild on {} (replaces {old})",
        node.name
    ));
    create_exclusive(state, TaskOp::SdnCentralRebuild, node.id, check, |_| {}).await
}

/// 중앙 빼기(`DELETE /sdn/centrals/{node}`의 몸): 온라인 노드는 `sdn-central-remove`, 꺼졌거나 지운 노드는 살아 있는
/// 다른 중앙의 `sdn-central-kick`. 짝수 경고(목록의 중앙을 뺄 때만)와 빼는 노드 id를 함께 돌려준다.
pub(crate) async fn remove_central(
    state: &AppState,
    key: &str,
    note: Note<'_>,
) -> Result<(Task, Option<String>, Uuid), ApiError> {
    require_feature(&state.cluster, SDN)?;
    let sdn = require_ready(&state.cluster)?;
    let target = removal_target(&state.cluster, &sdn, key)?;
    let id = target.id;
    let alive = target.node.as_ref().is_some_and(|n| n.status.online);
    let check = |sdn: Option<&Sdn>| -> Result<(), ApiError> {
        let Some(sdn) = sdn.filter(|s| s.status.phase == SdnPhase::Ready) else {
            return Err(not_ready("SDN (OVN) is not set up"));
        };
        let listed = sdn.status.centrals.iter().any(|c| c.node == id);
        let departed = sdn.status.departed.iter().any(|d| d.node == id);
        if !listed && !departed && !target.node.as_ref().is_some_and(half_member) {
            return Err(ApiError::bad_request(format!(
                "node {:?} is not an OVN central",
                target.name
            )));
        }
        if listed && sdn.status.centrals.len() <= 1 {
            return Err(ApiError::conflict(
                "sdn_last_central",
                "the last OVN central node cannot be removed",
            ));
        }
        check_busy(&state.cluster, sdn, None)
    };
    check(Some(&sdn))?;
    let centrals = &sdn.status.centrals;
    let listed = centrals.iter().any(|c| c.node == id);
    // 목록의 중앙을 뺄 때만 수가 바뀐다(리뷰 2 m-4 — 목록 밖의 멤버를 치울 때는 경고하지 않는다).
    let warning = listed.then(|| even_warning(centrals.len() - 1)).flatten();
    let task = if alive {
        note(format!("sdn central remove {}", target.name));
        create_exclusive(state, TaskOp::SdnCentralRemove, id, check, |_| {}).await?
    } else {
        let address = target.address.ok_or_else(|| {
            ApiError::bad_request(format!(
                "cannot tell the OVN central address of node {:?}; kick it out by hand on a central with \
                 `ovs-appctl -t /run/orbivisor/ovn/nb.ctl cluster/kick OVN_Northbound SERVER` (and sb.ctl OVN_Southbound)",
                target.name
            ))
        })?;
        let by = live_central(&state.cluster, &sdn, id)?.ok_or_else(|| {
            ApiError::conflict(
                "node_offline",
                format!(
                    "node {:?} is offline and no other OVN central is online to kick it out of the OVN cluster",
                    target.name
                ),
            )
        })?;
        note(format!(
            "sdn central remove {} (offline; kicked out by {})",
            target.name, by.name
        ));
        create_exclusive(
            state,
            TaskOp::SdnCentralKick { node: id, address },
            by.id,
            check,
            |_| {},
        )
        .await?
    };
    Ok((task, warning, id))
}

/// 중앙 빼기의 대상: 노드(있으면)와 그 Raft 주소(목록의 주소, 지운 노드 기록의 주소, 아니면 노드의 기본 중앙 주소)
struct RemovalTarget {
    id: Uuid,
    name: String,
    node: Option<Node>,
    address: Option<IpAddr>,
}

/// `DELETE /sdn/centrals/{key}`의 `key`: 노드 이름·id, 없으면 지운 노드 기록(`departed`)의 이름·id나 목록에 남은 중앙의
/// id(옛 `cluster leave`가 남긴 것 — 리뷰 2 N-1). 어느 것도 아니면 404.
fn removal_target(cluster: &Cluster, sdn: &Sdn, key: &str) -> Result<RemovalTarget, ApiError> {
    let listed = |id: Uuid| {
        sdn.status
            .centrals
            .iter()
            .find(|c| c.node == id)
            .map(|c| c.address)
    };
    match lookup::<NodeSpec>(cluster, key) {
        Ok(node) => Ok(RemovalTarget {
            id: node.id,
            name: node.name.clone(),
            address: listed(node.id).or_else(|| central_address(&node)),
            node: Some(node),
        }),
        Err(e) if e.status == StatusCode::NOT_FOUND => {
            if let Some(d) = sdn
                .status
                .departed
                .iter()
                .find(|d| d.name == key || d.node.to_string() == key)
            {
                return Ok(RemovalTarget {
                    id: d.node,
                    name: d.name.clone(),
                    node: None,
                    address: Some(d.address),
                });
            }
            match sdn
                .status
                .centrals
                .iter()
                .find(|c| c.node.to_string() == key)
            {
                Some(c) => Ok(RemovalTarget {
                    id: c.node,
                    name: c.node.to_string(),
                    node: None,
                    address: Some(c.address),
                }),
                None => Err(e),
            }
        }
        Err(e) => Err(e),
    }
}

/// chassis 설치(`POST /sdn/chassis`의 몸): 노드들(`keys`, 또는 `all`이면 아직 준비된 chassis가 아닌 모든 온라인 Linux
/// 노드)마다 `sdn-chassis-install` Task. `all`이 건너뛴 오프라인 노드의 경고(있을 때)를 함께 돌려준다.
pub(crate) async fn install_chassis(
    state: &AppState,
    keys: &[String],
    all: bool,
    note: Note<'_>,
) -> Result<(Vec<Task>, Option<String>), ApiError> {
    require_feature(&state.cluster, SDN)?;
    require_ready(&state.cluster)?;
    let mut skipped = Vec::new();
    let nodes: Vec<Node> = if all {
        let (_, mut all) = state.cluster.list::<NodeSpec>()?;
        all.sort_by(|a, b| a.name.cmp(&b.name));
        let mut picked = Vec::new();
        for n in all {
            let ready = n
                .status
                .sdn
                .as_ref()
                .is_some_and(|s| s.chassis == orbivisor_types::sdn::ChassisState::Ready);
            if n.spec.witness || n.status.hypervisor == HVF || ready {
                continue;
            }
            if !n.status.online {
                skipped.push(n.name.clone());
                continue;
            }
            picked.push(ovn_node(state, n)?);
        }
        if picked.is_empty() {
            return Err(ApiError::bad_request(
                "every online Linux node is already a ready SDN (OVN) chassis",
            ));
        }
        picked
    } else {
        let mut picked: Vec<Node> = Vec::new();
        for key in keys {
            let n = ovn_node(state, request_node(&state.cluster, key)?)?;
            if !picked.iter().any(|p| p.id == n.id) {
                picked.push(n);
            }
        }
        picked
    };
    let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
    note(format!("sdn chassis install {}", names.join(",")));
    let mut tasks = Vec::new();
    for node in &nodes {
        tasks.push(create_task(&state.cluster, TaskOp::SdnChassisInstall, node.id, node.id).await?);
    }
    let warning = (!skipped.is_empty()).then(|| {
        format!(
            "skipped offline nodes: {}; install them when they are back",
            skipped.join(", ")
        )
    });
    Ok((tasks, warning))
}

/// 자동 관리를 켠 채 첫 중앙을 세우는 중인 새 `Sdn`(계획 92 §4.2·§8): 첫 노드 `node`(없으면 자동 관리자가 고름)와 그 주소.
/// 자동 관리자가 첫 중앙을 세운다(`sdn-init` — 주소 없이 부르면 `init_address`로 이어 감).
pub(crate) fn auto_sdn(
    lockdown: bool,
    auto: SdnAuto,
    node: Option<Uuid>,
    address: Option<IpAddr>,
) -> Sdn {
    let mut sdn: Sdn = Resource::new(
        SDN_NAME,
        SdnSpec {
            lockdown,
            auto: Some(auto),
        },
    );
    sdn.status.init_node = node;
    sdn.status.init_address = address.map(|a| a.to_canonical());
    sdn
}

/// 새 클러스터의 SDN(계획 92 §4.2 — SDN을 켠 `cluster init`의 bootstrap이 부른다): 잠금을 켜고 자동 관리(기본값)를 켠 채
/// 첫 노드 `node`에서 세우는 중인 `Sdn`과 표지 `created_with_cluster`. 꾸러미는 자동 관리자의 첫 `sdn-init`이 깐다.
pub async fn install_new_cluster_sdn(cluster: &Cluster, node: Uuid) -> Result<(), ClusterError> {
    let mut sdn = auto_sdn(true, SdnAuto::default(), Some(node), None);
    sdn.status.auto = Some(SdnAutoState {
        created_with_cluster: true,
        ..SdnAutoState::default()
    });
    cluster.create(&sdn).await.map(|_| ())
}
