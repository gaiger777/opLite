//! SDN(OVN, 계획 65 §13)의 API: `/sdn`(첫 중앙 세우기·중앙 더하기·빼기·chassis 설치 — 모두 admin, Task를 돌려준다 —
//! 와 상태), SDN 네트워크의 서브넷 바꾸기(`PATCH /networks/{key}`)와 주소 목록(`GET /networks/{key}/ips`).
//!
//! 중앙 Task(`sdn-init`·`sdn-central-add`·`sdn-central-remove`)는 클러스터 전체에서 한 번에 하나다: API가
//! `SdnStatus.pending`을 리비전 확인 쓰기로 잡은 뒤 Task를 만든다(계획 56 Ceph와 같다 — 잡힌 자리의 Task가 끝나지
//! 않았으면 409 `sdn_busy`). chassis 설치는 노드마다 함께 돈다. API는 Raft만 쓰고 OVN을 부르지 않는다(주소 목록의 `live`만
//! NB·SB를 읽는다).

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use orbivisor_cluster::types::Rejection;
use orbivisor_cluster::{Cluster, ClusterError};
use orbivisor_types::ipam;
use orbivisor_types::network::{Network, NetworkSpec, NetworkStatus, Subnet};
use orbivisor_types::node::{Node, NodeSpec, SDN, SDN_BUILTIN, SDN_ROUTING, SDN_SERVICES};
use orbivisor_types::resource::{Kind, Resource};
use orbivisor_types::sdn::auto::{AutoInputs, DEFAULT_CENTRALS, DEFAULT_REPLACE_AFTER_SECS};
use orbivisor_types::sdn::{
    AutoPreview, LockdownCheck, SDN_NAME, Sdn, SdnAuto, SdnAutoRequest, SdnChassisRequest,
    SdnDeparted, SdnInitRequest, SdnLockdownRequest, SdnNodeRequest, SdnPending, SdnPhase, SdnSpec,
    SdnStatus, SdnView, allow_sets, central_address, lockdown_outside, lockdown_warnings,
};
use orbivisor_types::task::{Task, TaskOp, TaskSpec, TaskStatus};
use orbivisor_types::vm::VmSpec;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::audit::AuditNote;
use crate::auth::{Action, Principal};
use crate::backups::check_online;
use crate::ceph::{PENDING_GRACE, made_within};
use crate::cluster::{host_of, require_feature};
use crate::error::{ApiError, Json, Query};
use crate::resources::{if_match, lookup};
use crate::revision::WARNING;
use crate::state::AppState;

/// macOS 노드의 하이퍼바이저(OVN chassis가 될 수 없다)
pub(crate) const HVF: &str = "qemu-hvf";

/// `Sdn` 리소스(없으면 None)
pub(crate) fn find_sdn(cluster: &Cluster) -> Result<Option<Sdn>, ApiError> {
    Ok(cluster.get_by_name::<SdnSpec>(SDN_NAME)?)
}

pub(crate) fn not_ready(message: impl Into<String>) -> ApiError {
    ApiError::conflict("sdn_not_ready", message)
}

/// SDN이 세워졌어야 한다(없거나 세우는 중이면 409 `sdn_not_ready`).
pub(crate) fn require_ready(cluster: &Cluster) -> Result<Sdn, ApiError> {
    match find_sdn(cluster)? {
        Some(sdn) if sdn.status.phase == SdnPhase::Ready && !sdn.status.centrals.is_empty() => {
            Ok(sdn)
        }
        Some(_) => Err(not_ready(
            "SDN (OVN) is still being set up; wait for `sdn init` to finish",
        )),
        None => Err(not_ready(
            "SDN (OVN) is not set up; run `orbivisorctl sdn init NODE` first",
        )),
    }
}

/// 서브넷이 계획 66의 칸(`floating_pools`·`ipv6_mode`)을 쓴다(옛 노드가 풀지 못한다).
pub(crate) fn subnet_uses_routing(subnet: &Subnet) -> bool {
    !subnet.floating_pools.is_empty() || subnet.ipv6_mode.is_some()
}

/// 노드 `node`의 SDN 설정(`NodeSpec.sdn`, 계획 66 §7)을 `new`(None은 지우기)로 바꿔도 되는지 보고 감사 설명을 돌려준다.
/// 모든 노드가 `sdn-routing`을 알아야 하고(409 `cluster_upgrading`, 검증보다 먼저), 위트니스·macOS 노드는 chassis가 될 수
/// 없고(400), 검증(physnet 이름·브리지·게이트웨이)은 400 `invalid_node_sdn`, SDN이 세워지지 않았으면 409 `sdn_not_ready`
/// (지우기는 빼고), 빠지거나 브리지가 바뀌는 physnet을 쓰는 공급자 네트워크 NIC의 VM이 이 노드에서 돌면 409
/// `physnet_in_use`(`details.vms`). 브리지만 바뀌는 physnet은 이 노드가 그 physnet으로 나가는 라우터의 게이트웨이
/// 후보이거나(`details.routers`) 이 노드의 VM에 그 physnet의 유동 IP가 붙었을 때도(`details.floating_ips`) 409다.
pub(crate) fn check_node_sdn(
    state: &AppState,
    node: &Node,
    new: Option<&orbivisor_types::sdn::NodeSdnConfig>,
) -> Result<String, ApiError> {
    require_feature(&state.cluster, SDN_ROUTING)?;
    if let Some(new) = new {
        if node.spec.witness {
            return Err(ApiError::bad_request(format!(
                "node {:?} is a witness and cannot be an SDN (OVN) chassis",
                node.name
            )));
        }
        if node.status.hypervisor == HVF {
            return Err(ApiError::bad_request(format!(
                "node {:?} runs macOS; physnets and gateways need Linux SDN (OVN) chassis",
                node.name
            )));
        }
        new.validate()
            .map_err(|e| ApiError::bad_request(e.to_string()).with_code("invalid_node_sdn"))?;
        require_ready(&state.cluster)?;
    }
    // 빠지는 physnet과 브리지가 바뀌는 physnet(에이전트가 veth를 다른 브리지로 옮겨 돌던 VM이 다른 L2로 간다 — 리뷰 1 #3)
    let removed: Vec<&String> = node
        .spec
        .sdn
        .iter()
        .flat_map(|s| s.physnets.iter())
        .filter(|(p, bridge)| new.is_none_or(|n| n.physnets.get(*p) != Some(*bridge)))
        .map(|(p, _)| p)
        .collect();
    if !removed.is_empty() {
        let (_, networks) = state.cluster.list::<NetworkSpec>()?;
        let (_, vms) = state.cluster.list::<VmSpec>()?;
        let physnet_of = |name: &str| {
            networks
                .iter()
                .find(|n| n.name == name)
                .and_then(|n| n.spec.physnet())
        };
        let hit = |name: &str| physnet_of(name).is_some_and(|p| removed.iter().any(|r| *r == p));
        let on_node = |vm: &orbivisor_types::vm::Vm| {
            vm.status.node == Some(node.id)
                && !matches!(vm.status.phase, orbivisor_types::vm::VmPhase::Stopped)
                || vm
                    .status
                    .migration
                    .as_ref()
                    .is_some_and(|m| m.node == node.id)
        };
        let users: Vec<String> = vms
            .iter()
            .filter(|vm| on_node(vm))
            .filter(|vm| vm.spec.nics.iter().any(|nic| hit(&nic.network)))
            .map(|vm| vm.name.clone())
            .collect();
        // 브리지만 바뀌는 physnet은 준비 상태가 그대로라 OvnSync가 아무것도 옮기지 않는다(BFD도 Geneve로 살아 있다): 이
        // 노드가 그 physnet으로 나가는 라우터의 게이트웨이 후보이거나 이 노드의 VM에 그 physnet의 유동 IP가 분산으로
        // 붙었으면 SNAT·유동 IP가 말없이 다른 L2로 간다(리뷰 2 I-3). physnet을 빼는 것은 준비가 떨어져 게이트웨이·유동 IP가
        // 다른 노드·중앙으로 넘어가므로 막지 않는다 — 먼저 빼고 새 브리지로 다시 넣으면 된다.
        let moved = |name: &str| {
            physnet_of(name).is_some_and(|p| {
                new.is_some_and(|n| n.physnets.contains_key(p)) && removed.iter().any(|r| *r == p)
            })
        };
        let (_, nodes) = state.cluster.list::<NodeSpec>()?;
        let ids: std::collections::BTreeSet<uuid::Uuid> = nodes.iter().map(|n| n.id).collect();
        let (_, routers) = state
            .cluster
            .list::<orbivisor_types::router::RouterSpec>()?;
        let gateways: Vec<String> = routers
            .iter()
            .filter(|r| {
                r.spec.external.as_ref().is_some_and(|e| {
                    moved(&e.network)
                        && physnet_of(&e.network).is_some_and(|p| {
                            crate::ovn_sync::nb::gateway_candidates(&nodes, p)
                                .iter()
                                .any(|(n, _)| *n == node.id)
                        })
                })
            })
            .map(|r| r.name.clone())
            .collect();
        let (_, fips) = state
            .cluster
            .list::<orbivisor_types::floating_ip::FloatingIpSpec>()?;
        let distributed: Vec<String> = fips
            .iter()
            .filter(|f| moved(&f.spec.network))
            .filter(|f| {
                f.spec.target.is_some_and(|t| {
                    vms.iter().find(|v| v.id == t.vm).is_some_and(|vm| {
                        crate::ovn_sync::nb::chassis_nodes(vm, &ids).contains(&node.id)
                    })
                })
            })
            .map(|f| f.name.clone())
            .collect();
        if !users.is_empty() || !gateways.is_empty() || !distributed.is_empty() {
            let mut what = Vec::new();
            if !users.is_empty() {
                what.push(format!("VMs {}", users.join(", ")));
            }
            if !gateways.is_empty() {
                what.push(format!("the gateway of routers {}", gateways.join(", ")));
            }
            if !distributed.is_empty() {
                what.push(format!("floating IPs {}", distributed.join(", ")));
            }
            let mut e = ApiError::conflict(
                "physnet_in_use",
                format!(
                    "{} on node {:?} use physnet(s) {} being removed or moved to another bridge; stop or move \
                     the VMs first, and to move a physnet that routers or floating IPs use here, remove it first \
                     (they move to other nodes) and then add it with the new bridge",
                    what.join("; "),
                    node.name,
                    removed
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
            let mut details = serde_json::json!({ "vms": users });
            if !gateways.is_empty() {
                details["routers"] = serde_json::json!(gateways);
            }
            if !distributed.is_empty() {
                details["floating_ips"] = serde_json::json!(distributed);
            }
            e.details = Some(details);
            return Err(e);
        }
    }
    Ok(match new {
        None => format!("node sdn {} cleared", node.name),
        Some(n) => {
            let mut parts: Vec<String> = n
                .physnets
                .iter()
                .map(|(p, b)| format!("--physnet {p}={b}"))
                .collect();
            parts.push(match n.gateway {
                Some(g) => format!("--gateway {g}"),
                None => "--no-gateway".into(),
            });
            format!("node sdn {} {}", node.name, parts.join(" "))
        }
    })
}

/// 요청 본문의 노드(이름이나 id). 없으면 400이다.
pub(crate) fn request_node(cluster: &Cluster, key: &str) -> Result<Node, ApiError> {
    lookup::<NodeSpec>(cluster, key).map_err(|e| {
        if e.status == StatusCode::NOT_FOUND {
            ApiError::bad_request(format!("node {key:?} not found"))
        } else {
            e
        }
    })
}

/// OVN을 돌릴 노드: 위트니스·macOS가 아니고(400), Geneve 주소(`NodeStatus.underlay`)가 있고(400), 온라인이다(409
/// `node_offline`).
pub(crate) fn ovn_node(state: &AppState, node: Node) -> Result<Node, ApiError> {
    if node.spec.witness {
        return Err(ApiError::bad_request(format!(
            "node {:?} is a witness and cannot run OVN",
            node.name
        )));
    }
    if node.status.hypervisor == HVF {
        return Err(ApiError::bad_request(format!(
            "node {:?} runs macOS; SDN (OVN) needs Linux nodes",
            node.name
        )));
    }
    if node.status.underlay.is_none() {
        return Err(ApiError::bad_request(format!(
            "node {:?} has no underlay address (the Geneve tunnel address); set [network] underlay",
            node.name
        )));
    }
    check_online(state, node.id)?;
    Ok(node)
}

/// 중앙을 돌릴 노드: [`ovn_node`]이고 유지보수 중이 아니다(400).
pub(crate) fn central_node(state: &AppState, key: &str) -> Result<Node, ApiError> {
    let node = ovn_node(state, request_node(&state.cluster, key)?)?;
    if node.spec.maintenance {
        return Err(ApiError::bad_request(format!(
            "node {:?} is in maintenance; end it before making it an OVN central",
            node.name
        )));
    }
    Ok(node)
}

/// 노드 인증서의 이름(SAN): 노드 주소와 클러스터 링크의 호스트, 같은 기계의 이름(opld `cert_names`와 같다)
fn cert_names(node: &Node) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let hosts = host_of(&node.spec.address)
        .into_iter()
        .chain(
            node.status
                .cluster_addresses
                .iter()
                .filter_map(|a| host_of(a)),
        )
        .chain(["localhost", "127.0.0.1", "::1"]);
    for host in hosts {
        if !names.iter().any(|n| n == host) {
            names.push(host.to_string());
        }
    }
    names
}

/// 노드의 주소(노드 주소와 클러스터 링크의 호스트 가운데 IP인 것): 중앙 주소가 될 수 있는 것
fn node_ips(node: &Node) -> Vec<IpAddr> {
    let mut ips: Vec<IpAddr> = Vec::new();
    let hosts = host_of(&node.spec.address).into_iter().chain(
        node.status
            .cluster_addresses
            .iter()
            .filter_map(|a| host_of(a)),
    );
    for ip in hosts.filter_map(|h| h.parse::<IpAddr>().ok()) {
        let ip = ip.to_canonical();
        if !ips.contains(&ip) {
            ips.push(ip);
        }
    }
    ips
}

/// 중앙 주소 `address`(주지 않았으면 노드 주소의 IP나 underlay)를 정한다(리뷰 1 I-5). 준 주소는 노드의 주소(노드 주소와
/// 클러스터 링크의 호스트 — 노드 인증서의 이름 안이라 OvnSync가 그 이름으로 NB·SB 인증서를 확인한다)여야 하고, 지정 안 함
/// (`0.0.0.0`·`::`)·링크 로컬·멀티캐스트는 늘, 루프백은 노드 자신의 주소가 루프백일 때(한 기계의 클러스터)가 아니면
/// 거절한다(400) — 다른 중앙과 chassis가 닿을 수 없다. 정할 수 없으면 400.
pub(crate) fn central_ip(node: &Node, address: Option<IpAddr>) -> Result<IpAddr, ApiError> {
    let ip = match address {
        Some(ip) => ip.to_canonical(),
        None => central_address(node).ok_or_else(|| {
            ApiError::bad_request(format!(
                "cannot tell the OVN central address of node {:?} from its address {:?}; give address",
                node.name, node.spec.address
            ))
        })?,
    };
    let link_local = match ip {
        IpAddr::V4(v) => v.is_link_local(),
        IpAddr::V6(v) => v.is_unicast_link_local(),
    };
    if ip.is_unspecified() || ip.is_multicast() || link_local {
        return Err(ApiError::bad_request(format!(
            "address {ip} cannot be an OVN central address (other centrals and chassis must reach it); \
             use a unicast address of node {:?}",
            node.name
        )));
    }
    let own = node_ips(node);
    if address.is_some() && !own.contains(&ip) {
        let names = cert_names(node);
        return Err(ApiError::bad_request(format!(
            "address {ip} is not in the certificate of node {:?} ({}); use one of its addresses",
            node.name,
            names
                .iter()
                .filter(|n| n.parse::<IpAddr>().is_ok_and(|a| own.contains(&a)))
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    if ip.is_loopback() && (own.is_empty() || !own.iter().all(IpAddr::is_loopback)) {
        return Err(ApiError::bad_request(format!(
            "address {ip} is a loopback address; other centrals and chassis cannot reach it — use an address of node {:?}",
            node.name
        )));
    }
    Ok(ip)
}

/// SDN Task(`op`가 sdn-*) 가운데 끝나지 않은 것
pub(crate) fn unfinished(cluster: &Cluster) -> Result<Vec<Task>, ApiError> {
    Ok(cluster
        .list::<TaskSpec>()?
        .1
        .into_iter()
        .filter(|t| t.spec.op.is_sdn() && !t.status.state.is_finished())
        .collect())
}

/// 중앙 Task(첫 세우기·중앙 더하기·빼기·잠금 바꾸기)인지
pub(crate) fn is_central_op(op: &TaskOp) -> bool {
    matches!(
        op,
        TaskOp::SdnInit { .. }
            | TaskOp::SdnCentralAdd
            | TaskOp::SdnCentralRemove
            | TaskOp::SdnCentralRebuild
            | TaskOp::SdnLockdown { .. }
    )
}

/// 다른 중앙 Task `task`(노드 `node`)가 끝나지 않았다(409 `sdn_busy`). 그 노드가 꺼져 있거나 없으면 알린다.
fn busy(cluster: &Cluster, task: Uuid, node: Uuid) -> Result<ApiError, ApiError> {
    let mut message = format!("another SDN central task is running (task {task})");
    match cluster.get::<NodeSpec>(node)? {
        Some(n) if n.status.online => {}
        found => {
            let name = found.map_or_else(|| node.to_string(), |n| n.name);
            message.push_str(&format!(
                "; node {name:?} is offline; bring it back or remove it with `cluster remove-node`"
            ));
        }
    }
    Ok(ApiError::conflict("sdn_busy", message))
}

/// 자리를 잡은 Task가 아직 끝나지 않았는지(아직 만들어지지 않았으면 [`PENDING_GRACE`] 동안은 도는 것으로 본다)
fn pending_running(cluster: &Cluster, p: &SdnPending) -> Result<bool, ApiError> {
    Ok(match cluster.get::<TaskSpec>(p.task)? {
        Some(t) => !t.status.state.is_finished(),
        None => made_within(p.task, PENDING_GRACE),
    })
}

/// 중앙 Task는 한 번에 하나다(409 `sdn_busy`): 잡힌 자리의 Task가 끝나지 않았거나 끝나지 않은 중앙 Task가 있으면
/// 거절한다. `abandoned`(꺼지거나 지워진 옛 첫 세우기 노드)의 Task는 버려진 것으로 본다.
pub(crate) fn check_busy(
    cluster: &Cluster,
    sdn: &Sdn,
    abandoned: Option<Uuid>,
) -> Result<(), ApiError> {
    if let Some(p) = &sdn.status.pending
        && Some(p.node) != abandoned
        && pending_running(cluster, p)?
    {
        return Err(busy(cluster, p.task, p.node)?);
    }
    let tasks = unfinished(cluster)?;
    match tasks
        .iter()
        .find(|t| is_central_op(&t.spec.op) && Some(t.spec.node) != abandoned)
    {
        Some(t) => Err(busy(cluster, t.id, t.spec.node)?),
        None => Ok(()),
    }
}

/// 한 번에 하나인 중앙 Task(`op`, 노드 `node`)를 만든다: 새로 읽은 리소스로 `check`를 하고, 상태를 `change`로 바꾸며
/// 자리(`pending`)를 리비전 확인 쓰기로 잡은 뒤 Task를 만든다. 리소스가 없으면(첫 세우기) 자리를 가진 리소스를 만든다.
/// Task를 만들지 못하면 자리를 놓는다.
pub(crate) async fn create_exclusive(
    state: &AppState,
    op: TaskOp,
    node: Uuid,
    check: impl Fn(Option<&Sdn>) -> Result<(), ApiError>,
    change: impl Fn(&mut SdnStatus),
) -> Result<Task, ApiError> {
    let mut task: Task = Resource::new(
        "",
        TaskSpec {
            op: op.clone(),
            target: Uuid::nil(),
            node,
        },
    );
    task.name = task.id.to_string();
    let pending = SdnPending {
        op: op.clone(),
        node,
        task: task.id,
    };
    loop {
        let found = find_sdn(&state.cluster)?;
        check(found.as_ref())?;
        let Some(sdn) = found else {
            // 새 클러스터는 OVN 접근 잠금을 켠 채 세운다(계획 67 §10.4 — 첫 중앙부터 `sb.json`). 옛 노드가 있으면 그
            // 칸을 풀지 못하므로 끈 채로 둔다(관리자가 업그레이드 뒤 `sdn lockdown on`).
            let lockdown = matches!(op, TaskOp::SdnInit { .. })
                && crate::cluster::missing_feature(&state.cluster, SDN_SERVICES)?.is_empty();
            let mut sdn: Sdn = Resource::new(
                SDN_NAME,
                SdnSpec {
                    lockdown,
                    auto: None,
                },
            );
            change(&mut sdn.status);
            sdn.status.pending = Some(pending.clone());
            match state.cluster.create(&sdn).await {
                Ok(_) => {
                    task.spec.target = sdn.id;
                    break;
                }
                // 다른 요청이 그새 만들었다: 다시 읽어 확인한다.
                Err(ClusterError::Rejected(Rejection::NameTaken { .. })) => continue,
                Err(e) => return Err(e.into()),
            }
        };
        let mut status = sdn.status.clone();
        change(&mut status);
        status.pending = Some(pending.clone());
        match state
            .cluster
            .update_status_checked::<SdnSpec>(sdn.id, sdn.revision, &status)
            .await
        {
            Ok(_) => {
                task.spec.target = sdn.id;
                break;
            }
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    crate::tasks::label_task(&state.cluster, &mut task);
    match state.cluster.create(&task).await {
        Ok(revision) => {
            task.revision = revision;
            Ok(task)
        }
        Err(e) => {
            release_pending(&state.cluster, task.id).await;
            Err(e.into())
        }
    }
}

/// Task `task`가 잡은 자리를 놓는다(다른 Task의 자리면 그대로). 실패는 로그만 남긴다.
async fn release_pending(cluster: &Cluster, task: Uuid) {
    let result = crate::tasks::sdn::update_sdn(cluster, |s| {
        if s.pending.as_ref().is_some_and(|p| p.task == task) {
            s.pending = None;
            return true;
        }
        false
    })
    .await;
    if let Err(e) = result {
        tracing::warn!(error = %e, "cannot release the SDN task slot");
    }
}

/// SDN(OVN)의 상태: 단계, 중앙과 각 중앙이 알린 Raft 역할·northd, 리더 OvnSync의 마지막 동기화, 위트니스가 아닌 노드마다의
/// chassis 상태, 끝나지 않은 SDN Task. 설정 전이면 `phase`가 없다.
#[utoipa::path(get, path = "/sdn", tag = "sdn",
    responses((status = 200, body = SdnView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn get_sdn(
    State(state): State<Arc<AppState>>,
    principal: Principal,
) -> Result<Json<SdnView>, ApiError> {
    state.authorize(&principal, Action::Read, Kind::Sdn)?;
    let sdn = find_sdn(&state.cluster)?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let tasks = unfinished(&state.cluster)?
        .into_iter()
        .map(|t| t.id)
        .collect();
    Ok(Json(SdnView::new(sdn.as_ref(), &nodes, tasks)))
}

/// SDN(OVN)을 세운다: 노드 `node`에 OVN 꾸러미를 apt로 설치하고 NB·SB ovsdb Raft 클러스터와 northd를 Orbivisor 단위로
/// 세우고 chassis로 구성하는 `sdn-init` Task(202). `address`는 NB·SB가 들을 주소(없으면 노드 주소의 IP, 노드 인증서의
/// 이름 안의 노드 주소여야 하고 루프백·링크 로컬은 안 된다). 실패했으면 같은 노드로 다시 부르면 이어서 하고(주소를
/// 주지 않으면 지난번 주소로), 첫 세우기 노드가 꺼졌거나 지워졌고 아직 중앙이 없으면 다른 노드로 옮겨 다시 한다. 노드가 없거나 위트니스·macOS·유지보수·underlay 없음·인증서 밖 주소면 400,
/// 오프라인이면 409 `node_offline`, 옛 노드가 남았으면 409 `cluster_upgrading`, 이미 세웠거나 다른 노드에서 세우는 중이면
/// 409 `sdn_exists`, 다른 중앙 Task가 끝나지 않았으면 409 `sdn_busy`.
#[utoipa::path(post, path = "/sdn", tag = "sdn",
    request_body = SdnInitRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn init_sdn(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<SdnInitRequest>,
) -> Result<(StatusCode, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Sdn)?;
    let task =
        crate::sdn_ops::init(&state, &req.node, req.address, &mut |d| audit.detail(d)).await?;
    forget_auto_records(&state.cluster, &[task.spec.node]).await;
    Ok((StatusCode::ACCEPTED, Json(task)))
}

/// SDN 자동 관리(계획 92)를 켜거나 바꾼다(200 `SdnView`): SDN이 없으면 자동 관리를 켠 채 첫 중앙을 세우는 중인 SDN을
/// 만들고(잠금은 모든 노드가 `sdn-services`를 알면 켬, `node`·`address`는 첫 중앙 — 없으면 자동 관리자가 고름), 있으면 자동 관리의
/// 뜻만 통째로 바꾼다(빠진 칸은 기본값). 꾸러미 설치·중앙 일은 리더의 자동 관리자가 Task로 한다. `dry_run`이면 아무것도 쓰지
/// 않고 켰을 때 할 일(첫 중앙·더할 중앙·chassis를 깔 노드·빠지는 노드와 까닭)을 돌려준다(200 `AutoPreview`). 값이 틀리면 400
/// `invalid_sdn_auto`, 없는 노드·SDN이 있는데 `node`·`address`·`node` 없는 `address`면 400, 첫 노드 오류는 `POST /sdn`과
/// 같고, 옛 노드가 남았으면 409 `cluster_upgrading`.
#[utoipa::path(put, path = "/sdn/auto", tag = "sdn",
    params(AutoQuery),
    request_body = SdnAutoRequest,
    responses((status = 200, body = SdnView),
        (status = 200, description = "The preview only (dry_run)", body = AutoPreview),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn set_auto(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Query(query): Query<AutoQuery>,
    Json(req): Json<SdnAutoRequest>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;
    state.authorize(&principal, Action::Write, Kind::Sdn)?;
    require_feature(&state.cluster, SDN)?;
    require_feature(&state.cluster, SDN_BUILTIN)?;
    let ids = |keys: &[String]| -> Result<BTreeSet<Uuid>, ApiError> {
        keys.iter()
            .map(|k| Ok(request_node(&state.cluster, k)?.id))
            .collect()
    };
    let auto = SdnAuto {
        centrals: req.centrals.unwrap_or(DEFAULT_CENTRALS),
        replace_after_secs: req.replace_after_secs.unwrap_or(DEFAULT_REPLACE_AFTER_SECS),
        no_chassis: ids(&req.no_chassis)?,
        no_central: ids(&req.no_central)?,
    };
    auto.validate()
        .map_err(|m| ApiError::bad_request(m).with_code("invalid_sdn_auto"))?;
    if req.address.is_some() && req.node.is_none() {
        return Err(ApiError::bad_request(
            "address is the first OVN central's address; give node too",
        ));
    }
    let existing = find_sdn(&state.cluster)?;
    if existing.is_some() && (req.node.is_some() || req.address.is_some()) {
        return Err(ApiError::bad_request(
            "SDN (OVN) already exists; node and address only choose where a new SDN is first set up \
             (set it up on another node with `orbivisorctl sdn init NODE`)",
        ));
    }
    let first = match &req.node {
        Some(key) => {
            let node = central_node(&state, key)?;
            central_ip(&node, req.address)?;
            Some(node)
        }
        None => None,
    };
    let lockdown = crate::cluster::missing_feature(&state.cluster, SDN_SERVICES)?.is_empty();
    let after = |existing: Option<&Sdn>| match existing {
        Some(sdn) => {
            let mut sdn = sdn.clone();
            sdn.spec.auto = Some(auto.clone());
            sdn
        }
        None => crate::sdn_ops::auto_sdn(
            lockdown,
            auto.clone(),
            first.as_ref().map(|n| n.id),
            req.address,
        ),
    };
    if query.dry_run {
        audit.dry_run();
        let (_, nodes) = state.cluster.list::<NodeSpec>()?;
        let voters: BTreeSet<Uuid> = state.cluster.members().voters.keys().map(|n| n.0).collect();
        let preview = orbivisor_types::sdn::auto::preview(&AutoInputs {
            sdn: &after(existing.as_ref()),
            nodes: &nodes,
            unfinished_sdn_tasks: &[],
            voters: &voters,
            now: crate::auth::unix_now(),
            offline_since: &BTreeMap::new(),
        });
        return Ok(Json(preview).into_response());
    }
    let mut detail = format!(
        "sdn auto on (centrals {}, replace after {}s",
        auto.centrals, auto.replace_after_secs
    );
    for (what, keys) in [
        ("no chassis", &req.no_chassis),
        ("no central", &req.no_central),
    ] {
        if !keys.is_empty() {
            detail.push_str(&format!(", {what} {}", keys.join(",")));
        }
    }
    detail.push(')');
    if existing.is_none() {
        detail = format!("sdn enable; {detail}");
        if let Some(n) = &first {
            detail.push_str(&format!(", first central {}", n.name));
        }
    }
    audit.detail(detail);
    let mut existing = existing;
    loop {
        let result = match &existing {
            Some(sdn) if sdn.spec.auto.as_ref() == Some(&auto) => break,
            Some(sdn) => {
                let next = after(Some(sdn));
                state
                    .cluster
                    .update_spec(sdn.id, Some(sdn.revision), sdn.labels.clone(), &next.spec)
                    .await
            }
            None => state.cluster.create(&after(None)).await,
        };
        match result {
            Ok(_) => break,
            // 다른 요청이 그새 만들거나 바꿨다: 다시 읽어 그 위에 쓴다.
            Err(ClusterError::Rejected(
                Rejection::RevisionMismatch { .. } | Rejection::NameTaken { .. },
            )) => existing = find_sdn(&state.cluster)?,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(view(&state)?.into_response())
}

/// SDN 자동 관리를 끈다(200 `SdnView`): SDN은 그대로이고 손으로 관리한다(계획 65~67). 이미 꺼졌으면 그대로 돌려준다. SDN이
/// 없으면 404.
#[utoipa::path(delete, path = "/sdn/auto", tag = "sdn",
    responses((status = 200, body = SdnView), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_auto(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<Json<SdnView>, ApiError> {
    state.authorize(&principal, Action::Write, Kind::Sdn)?;
    audit.detail("sdn auto off".to_string());
    loop {
        let sdn = find_sdn(&state.cluster)?
            .ok_or_else(|| ApiError::not_found("SDN (OVN) is not set up"))?;
        if sdn.spec.auto.is_none() {
            break;
        }
        let spec = SdnSpec {
            auto: None,
            ..sdn.spec.clone()
        };
        match state
            .cluster
            .update_spec(sdn.id, Some(sdn.revision), sdn.labels.clone(), &spec)
            .await
        {
            Ok(_) => break,
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => return Err(e.into()),
        }
    }
    view(&state)
}

/// 아직 준비되지 않은 SDN을 끈다(204, 계획 92 §4.3 — `cluster init`이 켰지만 세울 수 없는 곳): 첫 중앙을 세우는 중이고 중앙이
/// 없으며 도는 SDN Task가 없을 때만 `Sdn`을 지운다. 노드에 반쯤 깔린 꾸러미는 지우지 않는다(다음에 켜면 이어 씀). 준비된
/// SDN은 끌 수 없다(409 `sdn_exists` — 자동 관리만 `DELETE /sdn/auto`로 끔), SDN Task가 돌면 409 `sdn_busy`, SDN이 없으면
/// 404, 옛 노드가 남았으면 409 `cluster_upgrading`.
#[utoipa::path(delete, path = "/sdn", tag = "sdn",
    responses((status = 204), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn delete_sdn(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
) -> Result<StatusCode, ApiError> {
    state.authorize(&principal, Action::Write, Kind::Sdn)?;
    require_feature(&state.cluster, SDN_BUILTIN)?;
    audit.detail("sdn disable".to_string());
    loop {
        let sdn = find_sdn(&state.cluster)?
            .ok_or_else(|| ApiError::not_found("SDN (OVN) is not set up"))?;
        if sdn.status.phase == SdnPhase::Ready || !sdn.status.centrals.is_empty() {
            return Err(ApiError::conflict(
                "sdn_exists",
                "SDN (OVN) is set up and cannot be turned off; turn automatic management off with \
                 `orbivisorctl sdn auto off`",
            ));
        }
        if let Some(p) = &sdn.status.pending
            && pending_running(&state.cluster, p)?
        {
            return Err(busy(&state.cluster, p.task, p.node)?);
        }
        if let Some(t) = unfinished(&state.cluster)?.first() {
            return Err(ApiError::conflict(
                "sdn_busy",
                format!(
                    "an SDN task is running (task {}); wait for it to finish, then try again",
                    t.id
                ),
            ));
        }
        match state
            .cluster
            .delete::<SdnSpec>(sdn.id, Some(sdn.revision))
            .await
        {
            Ok(_) => return Ok(StatusCode::NO_CONTENT),
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(ClusterError::Rejected(Rejection::NotFound { .. })) => {
                return Ok(StatusCode::NO_CONTENT);
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// `GET /sdn`과 같은 보기
fn view(state: &AppState) -> Result<Json<SdnView>, ApiError> {
    let sdn = find_sdn(&state.cluster)?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let tasks = unfinished(&state.cluster)?
        .into_iter()
        .map(|t| t.id)
        .collect();
    Ok(Json(SdnView::new(sdn.as_ref(), &nodes, tasks)))
}

/// `PUT /sdn/auto`의 질의
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct AutoQuery {
    /// 참이면 쓰지 않고 할 일만 돌려준다(200 `AutoPreview`).
    #[serde(default)]
    pub dry_run: bool,
}

/// 응답 헤더 `orbivisor-warning`(있을 때만)
fn warning_header(warning: Option<String>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Some(value) = warning.and_then(|w| HeaderValue::from_str(&w).ok()) {
        headers.insert(WARNING, value);
    }
    headers
}

/// 노드 `node`를 OVN 중앙으로 더하는 `sdn-central-add` Task(202): NB·SB Raft 클러스터에 합류하고 northd를 띄우고
/// chassis로 구성한다. 중앙은 5개까지(409 `sdn_limit`)이고 홀수(3·5)가 정족수를 가장 잘 지킨다(짝수가 되면 응답 헤더
/// `orbivisor-warning`). SDN이 준비되지 않았으면 409 `sdn_not_ready`, 이미 중앙이면 409 `sdn_exists`, 다른 중앙 Task가
/// 끝나지 않았으면 409 `sdn_busy`, 노드 오류는 `POST /sdn`과 같다.
#[utoipa::path(post, path = "/sdn/centrals", tag = "sdn",
    request_body = SdnNodeRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>,
        headers(("orbivisor-warning" = String, description = "the central count becomes even (only then)"))),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn add_central(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<SdnNodeRequest>,
) -> Result<(StatusCode, HeaderMap, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Sdn)?;
    let (task, warning) =
        crate::sdn_ops::add_central(&state, &req.node, &mut |d| audit.detail(d)).await?;
    forget_auto_records(&state.cluster, &[task.spec.node]).await;
    Ok((StatusCode::ACCEPTED, warning_header(warning), Json(task)))
}

/// 노드 `node`를 OVN 중앙에서 빼는 Task(202). 노드가 온라인이면 그 노드의 `sdn-central-remove`: NB·SB Raft 클러스터를
/// 떠나고 단위를 멈추고 DB 파일은 이름만 바꾼다(지우지 않음 — chassis 구성은 그대로). 꺼졌거나 클러스터에서 지운
/// 노드면 살아 있는 다른 중앙의 `sdn-central-kick`: 그 노드의 Raft 주소를 NB·SB 클러스터에서 내쫓고 목록에서 뺀다(리뷰 2
/// N-1 — 그 노드의 단위와 DB는 손대지 못한다). 중앙 목록에 없지만 이 SDN의 DB를 가진 노드(끝나지 않은 중앙 더하기가 남긴
/// 멤버)와 지운 노드 기록(`strays`)도 같이 받는다(마지막 중앙 검사·짝수 경고 없음). 마지막 중앙은 뺄 수 없다(409
/// `sdn_last_central`). 노드가 중앙이 아니면 400(없으면 404), 내쫓을 살아 있는 중앙이 없으면 409 `node_offline`, SDN이
/// 준비되지 않았으면 409 `sdn_not_ready`, 다른 중앙 Task가 끝나지 않았으면 409 `sdn_busy`. 목록의 중앙을 빼서 짝수가 되면
/// 응답 헤더 `orbivisor-warning`.
#[utoipa::path(delete, path = "/sdn/centrals/{node}", tag = "sdn",
    params(("node" = String, Path, description = "node id or name (a deleted node: the name or id `strays` shows)")),
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>,
        headers(("orbivisor-warning" = String, description = "the central count becomes even (only then)"))),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn remove_central(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
) -> Result<(StatusCode, HeaderMap, Json<Task>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Sdn)?;
    let (task, warning, node) =
        crate::sdn_ops::remove_central(&state, &key, &mut |d| audit.detail(d)).await?;
    // 자동 관리면 손으로 뺀 노드를 다시 넣지 않는다(계획 92 §5.4).
    let excluded = exclude_central(&state.cluster, node).await;
    let warning = match (warning, excluded) {
        (Some(w), Some(e)) => Some(format!("{w}; {e}")),
        (w, e) => w.or(e),
    };
    Ok((StatusCode::ACCEPTED, warning_header(warning), Json(task)))
}

/// 노드 `except` 말고 온라인인 중앙(Raft에서 다른 서버를 내쫓을 노드). 없으면 None
pub(crate) fn live_central(
    cluster: &Cluster,
    sdn: &Sdn,
    except: Uuid,
) -> Result<Option<Node>, ApiError> {
    for c in sdn.status.centrals.iter().filter(|c| c.node != except) {
        if let Some(n) = cluster.get::<NodeSpec>(c.node)?
            && n.status.online
        {
            return Ok(Some(n));
        }
    }
    Ok(None)
}

/// OVN 접근 잠금(계획 67 §10)을 켜거나 끄는 `sdn-lockdown` Task(202): `SdnSpec.lockdown`을 쓰고, 중앙마다의 SDN 에이전트가
/// 하나씩(다른 중앙의 NB·SB가 정족수를 가졌을 때) SB를 역할 포트(6642 `ovn-controller`)·northd 전용 포트(6645)로 다시
/// 띄운 뒤, 모든 중앙이 잠기면 chassis·중앙이 nftables 주소 허용 목록을 맞출 때까지 기다린다(끄기는 거꾸로). 같은 값을
/// 다시 보내면 남은 일을 마저 기다린다. `dry_run`이면 바꾸지 않고 허용 집합과 그 밖에서 지금 중앙 6641·6642에 붙어 있는
/// 상대(중앙이 알린 `ss` — NAT·다른 출발 주소로 붙은 노드를 미리 찾음)를 돌려준다(200). 켜기는 그런 상대가 있으면 409
/// `lockdown_peers_outside`(`force`면 켠다 — 그 상대는 끊긴다). 옛 노드가 남았으면 409 `cluster_upgrading`, SDN이 준비되지
/// 않았으면 409 `sdn_not_ready`, 다른 중앙 Task가 끝나지 않았으면 409 `sdn_busy`.
#[utoipa::path(post, path = "/sdn/lockdown", tag = "sdn",
    params(LockdownQuery),
    request_body = SdnLockdownRequest,
    responses((status = 202, body = Resource<TaskSpec, TaskStatus>),
        (status = 200, description = "The check only (dry_run)", body = LockdownCheck),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn set_lockdown(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Query(query): Query<LockdownQuery>,
    Json(req): Json<SdnLockdownRequest>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;
    state.authorize(&principal, Action::Write, Kind::Sdn)?;
    require_feature(&state.cluster, SDN_SERVICES)?;
    let sdn = require_ready(&state.cluster)?;
    let (_, nodes) = state.cluster.list::<NodeSpec>()?;
    let outside = if req.enabled {
        lockdown_outside(&nodes, &sdn)
    } else {
        Vec::new()
    };
    if query.dry_run {
        audit.dry_run();
        let sets = allow_sets(&nodes, &sdn);
        return Ok(Json(LockdownCheck {
            enabled: req.enabled,
            members: sets.members,
            centrals: sets.centrals,
            blocked: !outside.is_empty() && !req.force,
            outside,
            warnings: if req.enabled {
                lockdown_warnings(&sdn)
            } else {
                Vec::new()
            },
        })
        .into_response());
    }
    if !outside.is_empty() && !req.force {
        let list: Vec<String> = outside
            .iter()
            .map(|p| {
                let raft = if p.raft { " (Raft)" } else { "" };
                format!("{} on {}{raft}", p.peer, p.central)
            })
            .collect();
        return Err(ApiError::conflict(
            "lockdown_peers_outside",
            format!(
                "these peers are connected to OVN centrals from addresses outside the allowed set and would be cut \
                 off: {}; they may be member nodes behind NAT or using another source address \
                 (see `sdn lockdown on --dry-run`); use --force to lock down anyway",
                list.join(", ")
            ),
        ));
    }
    let check = |sdn: Option<&Sdn>| -> Result<(), ApiError> {
        match sdn {
            Some(sdn) if sdn.status.phase == SdnPhase::Ready => {
                check_busy(&state.cluster, sdn, None)
            }
            _ => Err(not_ready("SDN (OVN) is not set up")),
        }
    };
    audit.detail(format!(
        "sdn lockdown {}{}",
        if req.enabled { "on" } else { "off" },
        if req.force && !outside.is_empty() {
            " --force"
        } else {
            ""
        }
    ));
    let op = TaskOp::SdnLockdown {
        enabled: req.enabled,
    };
    let task = create_exclusive(&state, op, state.node, check, |_| {}).await?;
    Ok((StatusCode::ACCEPTED, Json(task)).into_response())
}

/// `POST /sdn/lockdown`의 질의
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct LockdownQuery {
    /// 참이면 바꾸지 않고 허용 집합과 그 밖의 상대만 돌려준다(200).
    #[serde(default)]
    pub dry_run: bool,
}

/// 노드들(`nodes`, 또는 `all`이면 아직 준비된 chassis가 아닌 모든 온라인 Linux 노드)에 OVN chassis 꾸러미를 깔고 구성하는
/// `sdn-chassis-install` Task(노드마다 하나, 함께 돈다, 202). 새로 합류한 노드에는 자동 관리(계획 92)가 켜졌을 때만 저절로 깐다(손으로
/// 깔면 그 노드의 자동 시도 기록을 지운다). `all`이 건너뛴
/// 오프라인 노드는 응답 헤더 `orbivisor-warning`으로 알린다. `nodes`와 `all`을 함께·둘 다 안 주면 400, SDN이 준비되지
/// 않았으면 409 `sdn_not_ready`, 노드 오류는 `POST /sdn`과 같다(유지보수 노드도 된다).
#[utoipa::path(post, path = "/sdn/chassis", tag = "sdn",
    request_body = SdnChassisRequest,
    responses((status = 202, body = [Resource<TaskSpec, TaskStatus>],
        headers(("orbivisor-warning" = String, description = "offline nodes `all` skipped (only then)"))),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn install_chassis(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Json(req): Json<SdnChassisRequest>,
) -> Result<(StatusCode, HeaderMap, Json<Vec<Task>>), ApiError> {
    state.authorize(&principal, Action::Write, Kind::Sdn)?;
    req.validate().map_err(ApiError::bad_request)?;
    let (tasks, warning) =
        crate::sdn_ops::install_chassis(&state, &req.nodes, req.all, &mut |d| audit.detail(d))
            .await?;
    let nodes: Vec<Uuid> = tasks.iter().map(|t| t.spec.node).collect();
    forget_auto_records(&state.cluster, &nodes).await;
    Ok((StatusCode::ACCEPTED, warning_header(warning), Json(tasks)))
}

/// 손 요청(첫 세우기·중앙 더하기·chassis 설치)이 Task를 만들었으면 그 노드의 자동 관리 기록(시도 수·물러서기·멈춤)을
/// 지운다(계획 92 §5.3 "지금 다시"). 실패는 로그만 남긴다(다음 자동 시도가 조금 늦을 뿐).
async fn forget_auto_records(cluster: &Cluster, nodes: &[Uuid]) {
    let result = crate::tasks::sdn::update_sdn(cluster, |s| {
        let Some(auto) = s.auto.as_mut() else {
            return false;
        };
        let before = auto.nodes.len();
        auto.nodes.retain(|id, _| !nodes.contains(id));
        auto.nodes.len() != before
    })
    .await;
    if let Err(e) = result {
        tracing::warn!(error = %e, "cannot clear the SDN automatic management records");
    }
}

/// 자동 관리 중에 손으로 중앙 `node`를 뺐으면 `SdnSpec.auto.no_central`에 더해 다시 넣지 않는다(계획 92 §5.4). 더했으면
/// 그 경고 줄(되돌리는 명령)
async fn exclude_central(cluster: &Cluster, node: Uuid) -> Option<String> {
    loop {
        let sdn = find_sdn(cluster).ok()??;
        let auto = sdn.spec.auto.as_ref()?;
        if auto.no_central.contains(&node) {
            return None;
        }
        let mut spec = sdn.spec.clone();
        if let Some(a) = spec.auto.as_mut() {
            a.no_central.insert(node);
        }
        match cluster
            .update_spec(sdn.id, Some(sdn.revision), sdn.labels.clone(), &spec)
            .await
        {
            Ok(_) => break,
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => {
                tracing::warn!(error = %e, "cannot exclude a removed OVN central from automatic management");
                return None;
            }
        }
    }
    let name = cluster
        .get::<NodeSpec>(node)
        .ok()
        .flatten()
        .map_or_else(|| node.to_string(), |n| n.name);
    Some(format!(
        "automatic SDN management will not make node {name:?} a central again; undo with \
         `orbivisorctl sdn auto set --allow-central {name}`"
    ))
}

/// 지운 노드 `node`를 자동 관리의 목록(`no_chassis`·`no_central`)과 기록(`auto.nodes`)에서 뺀다(계획 92 §5.4). 실패는
/// 로그만 남긴다(없는 노드의 기록은 다음 판단이 지운다).
pub(crate) async fn forget_auto_node(cluster: &Cluster, node: Uuid) {
    loop {
        let Ok(Some(sdn)) = find_sdn(cluster) else {
            return;
        };
        let Some(auto) = sdn.spec.auto.as_ref() else {
            break;
        };
        if !auto.no_chassis.contains(&node) && !auto.no_central.contains(&node) {
            break;
        }
        let mut spec = sdn.spec.clone();
        if let Some(a) = spec.auto.as_mut() {
            a.no_chassis.remove(&node);
            a.no_central.remove(&node);
        }
        match cluster
            .update_spec(sdn.id, Some(sdn.revision), sdn.labels.clone(), &spec)
            .await
        {
            Ok(_) => break,
            Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => continue,
            Err(e) => {
                tracing::warn!(error = %e, "cannot forget a removed node in SDN automatic management");
                return;
            }
        }
    }
    forget_auto_records(cluster, &[node]).await;
}

/// 중앙 목록에 없지만 이 SDN의 NB·SB DB를 가진 노드(실패한 `sdn-central-add`가 합류만 하고 남긴 멤버 — 리뷰 1 I-7).
/// 노드의 `SdnAgent`가 알린다(`NodeSdn.central`, 준비된 SDN에서만).
pub(crate) fn half_member(node: &Node) -> bool {
    node.status
        .sdn
        .as_ref()
        .is_some_and(|s| s.central.is_some())
}

/// 꺼진 노드 `node`를 지우기 전에 본다(설계 §7.1): 목록의 OVN 중앙이면 409 `sdn_central_on_node`(먼저 `sdn central
/// remove` — 꺼진 노드는 다른 중앙이 내쫓는다). 목록 밖에서 이 SDN의 DB를 알린 노드(반쯤 합류한 멤버)는 막지 않고 지운 뒤
/// 내쫓을 기록을 돌려준다(리뷰 2 N-2 — 죽은 노드를 영영 지우지 못하게 되지 않게). 부르는 쪽이 노드를 지운 뒤
/// [`kick_departed`]로 넘긴다.
pub(crate) fn check_node_removal(
    cluster: &Cluster,
    node: &Node,
) -> Result<Option<SdnDeparted>, ApiError> {
    let Some(sdn) = find_sdn(cluster)? else {
        return Ok(None);
    };
    if let Some(c) = sdn.status.centrals.iter().find(|c| c.node == node.id) {
        let mut message = format!(
            "node {:?} is an OVN central ({}); remove it with `orbivisorctl sdn central remove {}` first \
             (another central kicks an offline node out of the OVN cluster)",
            node.name, c.address, node.name
        );
        // 자동 관리(계획 92)는 오래 꺼진 중앙을 바꾼 뒤 스스로 내쫓는다.
        if let Some(auto) = &sdn.spec.auto {
            message.push_str(&format!(
                "; automatic SDN management replaces a central that has been offline for {} minutes and then \
                 removes it",
                auto.replace_after_secs / 60
            ));
        }
        return Err(ApiError::conflict("sdn_central_on_node", message));
    }
    if sdn.status.phase != SdnPhase::Ready || !half_member(node) {
        return Ok(None);
    }
    Ok(Some(SdnDeparted {
        node: node.id,
        name: node.name.clone(),
        address: central_address(node).unwrap_or(IpAddr::from([0, 0, 0, 0])),
    }))
}

/// 지운 노드 `departed`가 OVN Raft에 남았을 수 있다: 기록(`SdnStatus.departed`)에 적고 살아 있는 중앙의
/// `sdn-central-kick` Task로 내쫓는다(리뷰 2 N-2). 할 수 없으면(살아 있는 중앙이 없음, 다른 중앙 Task가 돎) 기록만 두고
/// 나중에 `sdn central remove NAME`을 하라고 알린다. 노드 지우기 응답의 경고 줄을 돌려준다.
pub(crate) async fn kick_departed(state: &AppState, departed: SdnDeparted) -> Vec<String> {
    let name = departed.name.clone();
    if departed.address.is_unspecified() {
        return vec![format!(
            "node {name:?} held OVN central databases but its address is unknown; on a central run \
             `ovs-appctl -t /run/orbivisor/ovn/nb.ctl cluster/status OVN_Northbound` and kick its server with \
             `cluster/kick` (and the same for sb.ctl OVN_Southbound)"
        )];
    }
    let record = departed.clone();
    if let Err(e) = crate::tasks::sdn::update_sdn(&state.cluster, |s| {
        if s.departed.iter().any(|d| d.node == record.node) {
            return false;
        }
        s.departed.push(record.clone());
        true
    })
    .await
    {
        return vec![format!(
            "node {name:?} held OVN central databases and could not be recorded ({e}); kick its server \
             ssl:{}:6643 and :6644 out of the OVN clusters by hand with `ovs-appctl … cluster/kick`",
            departed.address
        )];
    }
    let later =
        format!("run `orbivisorctl sdn central remove {name}` to kick it out of the OVN cluster");
    let sdn = match find_sdn(&state.cluster) {
        Ok(Some(s)) => s,
        _ => return vec![format!("node {name:?} held OVN central databases; {later}")],
    };
    let by = match live_central(&state.cluster, &sdn, departed.node) {
        Ok(Some(n)) => n,
        _ => {
            return vec![format!(
                "node {name:?} held OVN central databases and no OVN central is online; {later}"
            )];
        }
    };
    let id = departed.node;
    let check = |sdn: Option<&Sdn>| -> Result<(), ApiError> {
        let Some(sdn) = sdn.filter(|s| s.status.phase == SdnPhase::Ready) else {
            return Err(not_ready("SDN (OVN) is not set up"));
        };
        if !sdn.status.departed.iter().any(|d| d.node == id) {
            return Err(ApiError::bad_request("already kicked out"));
        }
        check_busy(&state.cluster, sdn, None)
    };
    let op = TaskOp::SdnCentralKick {
        node: id,
        address: departed.address,
    };
    match create_exclusive(state, op, by.id, check, |_| {}).await {
        Ok(task) => vec![format!(
            "node {name:?} held OVN central databases; node {:?} kicks it out of the OVN cluster (task {})",
            by.name, task.id
        )],
        Err(e) => vec![format!(
            "node {name:?} held OVN central databases; {later} ({})",
            e.message
        )],
    }
}

/// `PATCH /networks/{key}`: 네트워크의 서브넷 목록 전체(계획 65 §9 — 계획 107부터 bridge·vxlan 네트워크도)
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NetworkPatch {
    /// 새 서브넷 목록. 이미 있는 서브넷(같은 `cidr`)은 `gateway`를 바꿀 수 없고 `dns_servers`·`pools`·`dhcp`·
    /// `description`을 바꾼다. 빠진 서브넷은 쓰는 NIC가 없어야 한다.
    pub subnets: Vec<Subnet>,
}

/// 네트워크의 서브넷을 바꾼다(`If-Match`로 리비전 확인 — 계획 107부터 커널 네트워크(bridge·vxlan)도, 모든 노드가
/// `kernel-ipam`을 알 때, bridge는 루트 `cluster.admin`): 서브넷 더하기, `dns_servers`·`pools`·`dhcp` 바꾸기, 쓰는 NIC가
/// 없는 서브넷 빼기. 서브넷을 더하면 그 네트워크에서 주소가 하나도 없는 NIC(켜진 VM 포함)가 새 서브넷의 주소를
/// 받는다(리뷰 2 N-4 — 서브넷이 있는 네트워크의 주소 없는 NIC는 OVN 포트가 꺼진다. 켜진 게스트는 다음 DHCP 갱신에서 받는다).
/// 그만큼 빈 주소가 없으면 409 `ip_exhausted`(아무것도 바꾸지 않음). 이미 주소가 있는 NIC에 빠진 체계는 채우지 않는다
/// (`orbivisorctl network ips NAME --fill`). 풀을 줄여도 이미 준 풀 밖 주소는 남는다. 뒷받침 칸(브리지·VLAN·VNI·공급자)은
/// 이 경로로 바꿀 수 없다(본문에 칸이 없다). 서브넷 검증·`gateway` 바꾸기는 400 `invalid_subnet`, 빼는 서브넷의 주소를 쓰는
/// VM이 있으면 409 `subnet_in_use`(부른 사용자가 읽을 수 없는 VM은 수로만), 옛 노드가 남았으면 409 `cluster_upgrading`. 네트워크를 쓴 뒤
/// 채우지 못한 VM(그새 바뀜)은 응답 헤더 `orbivisor-warning`으로 알린다.
#[utoipa::path(patch, path = "/networks/{key}", tag = "networks",
    request_body = NetworkPatch,
    params(("key" = String, Path, description = "id or name"), ("If-Match" = Option<u64>, Header)),
    responses((status = 200, body = Resource<NetworkSpec, NetworkStatus>,
        headers(("orbivisor-warning" = String, description = "interfaces that could not get an address (only then)"))),
        (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn patch_network(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    audit: AuditNote,
    Path(key): Path<String>,
    headers: HeaderMap,
    Json(req): Json<NetworkPatch>,
) -> Result<(HeaderMap, Json<Network>), ApiError> {
    let network = lookup::<NetworkSpec>(&state.cluster, &key)?;
    // 커널 네트워크의 서브넷(계획 107 §4)은 옛 노드가 뜻을 모른다(검증보다 먼저).
    if network.spec.is_sdn() {
        require_feature(&state.cluster, SDN)?;
    } else {
        require_feature(&state.cluster, orbivisor_types::node::KERNEL_IPAM)?;
    }
    // 서브넷의 유동 IP 풀·IPv6 모드(계획 66)는 옛 노드가 풀지 못한다(검증보다 먼저).
    if req.subnets.iter().any(subnet_uses_routing) {
        require_feature(&state.cluster, SDN_ROUTING)?;
    }
    if network.spec.is_provider() {
        crate::resources::require_host_admin(&state, &principal, "changing a provider network")?;
    }
    // 브리지 네트워크의 서브넷은 노드의 물리 망 주소다(만들기와 같이 루트 `cluster.admin`).
    if network.spec.bridge.is_some() {
        crate::resources::require_host_admin(&state, &principal, "changing a bridge network")?;
    }
    let mut spec = network.spec.clone();
    spec.subnets = req.subnets;
    spec.validate()
        .map_err(|e| ApiError::bad_request(e.to_string()).with_code("invalid_subnet"))?;
    for new in &spec.subnets {
        if let Some(old) = network.spec.subnets.iter().find(|o| o.cidr == new.cidr)
            && old.gateway() != new.gateway()
        {
            return Err(ApiError::bad_request(format!(
                "subnet {}: the gateway cannot change ({} now); remove the subnet and add it again",
                new.cidr,
                old.gateway()
            ))
            .with_code("invalid_subnet"));
        }
    }
    let removed: Vec<&Subnet> = network
        .spec
        .subnets
        .iter()
        .filter(|o| !spec.subnets.iter().any(|n| n.cidr == o.cidr))
        .collect();
    // 라우터 외부 주소·유동 IP가 쓰는 서브넷은 뺄 수 없다(계획 66 §8).
    for subnet in &removed {
        crate::routing::check_subnet_unused(&state, &network.name, &subnet.cidr)?;
    }
    // IPv6 모드를 바꾸면 EUI-64와 풀 주소가 서로 달라진다: 그 서브넷 주소를 쓰는 NIC가 있으면 막는다(§10 — 몰래 주소를
    // 바꾸지 않는다). 그런 서브넷은 빠지는 서브넷처럼 쓰는 VM을 찾는다.
    let mode_changed: Vec<&Subnet> = network
        .spec
        .subnets
        .iter()
        .filter(|o| {
            spec.subnets
                .iter()
                .any(|n| n.cidr == o.cidr && n.ipv6_mode != o.ipv6_mode)
        })
        .collect();
    let added: Vec<Subnet> = spec
        .subnets
        .iter()
        .filter(|n| !network.spec.subnets.iter().any(|o| o.cidr == n.cidr))
        .cloned()
        .collect();
    crate::routing::check_router_overlap(&state, &network, &added)?;
    let (_, vms) = state.cluster.list::<VmSpec>()?;
    let sees = crate::ipam::readable(&state, Some(&principal));
    for (subnet, why) in removed.iter().map(|s| (s, "has addresses of VMs")).chain(
        mode_changed
            .iter()
            .map(|s| (s, "changes its IPv6 mode but has addresses of VMs")),
    ) {
        let users: Vec<&orbivisor_types::vm::Vm> = vms
            .iter()
            .filter(|vm| {
                vm.spec.nics.iter().any(|n| {
                    n.network == network.name && n.ips.iter().any(|ip| subnet.cidr.contains(*ip))
                })
            })
            .collect();
        if users.is_empty() {
            continue;
        }
        // 부른 사용자가 읽을 수 없는 VM(다른 폴더)은 이름을 대지 않는다(리뷰 2 m-1).
        let mut named: Vec<&str> = users
            .iter()
            .filter(|vm| sees(vm))
            .map(|vm| vm.name.as_str())
            .collect();
        let hidden = users.len() - named.len();
        let other = format!("{hidden} VM(s) you cannot see");
        if hidden > 0 {
            named.push(&other);
        }
        return Err(ApiError::conflict(
            "subnet_in_use",
            format!(
                "subnet {} of network {:?} {why} {}; remove those NICs or change their addresses first",
                subnet.cidr,
                network.name,
                named.join(", ")
            ),
        ));
    }
    let held = crate::ipam::load_held(&state.cluster)?;
    let (empty, short) = crate::ipam::fill_shortages(&vms, &held, &network.name, &added);
    if !short.is_empty() {
        return Err(ApiError::conflict(
            "ip_exhausted",
            format!(
                "network {:?}: {empty} interface(s) have no address and would get one from the new subnets, \
                 but {} cannot give that many; use a larger subnet or pool, or give those interfaces addresses first",
                network.name,
                short.join(", ")
            ),
        ));
    }
    let cidrs: Vec<String> = spec.subnets.iter().map(|s| s.cidr.to_string()).collect();
    let revision = if_match(&headers)?.unwrap_or(network.revision);
    let written = state
        .cluster
        .update_spec(network.id, Some(revision), network.labels.clone(), &spec)
        .await?;
    let (filled, failed) = if empty > 0 && !added.is_empty() {
        Box::pin(fill_empty_nics(&state, &network.name, &added)).await
    } else {
        (0, Vec::new())
    };
    let mut detail = format!("network subnets {} [{}]", network.name, cidrs.join(", "));
    if filled > 0 {
        detail.push_str(&format!(", gave addresses to {filled} interface(s)"));
    }
    audit.detail(detail);
    let warning = (!failed.is_empty()).then(|| {
        format!(
            "could not give addresses to the interfaces of VMs {}; run `orbivisorctl network ips {} --fill`",
            failed.join(", "),
            network.name
        )
    });
    let mut out = network;
    out.spec = spec;
    out.revision = written;
    Ok((warning_header(warning), Json(out)))
}

/// 서브넷을 더한 뒤 네트워크 `network`의 주소 없는 NIC에 새 서브넷 `added`의 주소를 준다(VM마다 리비전 확인 쓰기 — 그새
/// 바뀌었거나 다른 노드가 같은 주소를 잡았으면 다시 고른다). 채운 NIC 수와 채우지 못한 VM 이름(까닭)을 돌려준다.
async fn fill_empty_nics(
    state: &AppState,
    network: &str,
    added: &[Subnet],
) -> (usize, Vec<String>) {
    let mut filled = 0;
    let mut failed = Vec::new();
    let ids: Vec<Uuid> = match state.cluster.list::<VmSpec>() {
        Ok((_, vms)) => vms
            .iter()
            .filter(|v| {
                !v.spec.template
                    && v.spec
                        .nics
                        .iter()
                        .any(|n| n.network == network && n.ips.is_empty())
            })
            .map(|v| v.id)
            .collect(),
        Err(e) => return (0, vec![format!("(cannot list VMs: {e})")]),
    };
    for id in ids {
        let mut done = false;
        let mut name = id.to_string();
        for _ in 0..crate::ipam::RETRIES * 2 {
            let _lock = state.vm_lock.lock().await;
            let vms = match state.cluster.list::<VmSpec>() {
                Ok((_, vms)) => vms,
                Err(e) => {
                    failed.push(format!("{name} ({e})"));
                    done = true;
                    break;
                }
            };
            let Some(vm) = vms.iter().find(|v| v.id == id) else {
                done = true;
                break;
            };
            name = vm.name.clone();
            let held = match crate::ipam::load_held(&state.cluster) {
                Ok(h) => h,
                Err(e) => {
                    failed.push(format!("{name} ({})", e.message));
                    done = true;
                    break;
                }
            };
            let mut used = crate::ipam::network_used(&vms, &held, network);
            let mut spec = vm.spec.clone();
            let count = match crate::ipam::fill_empty(&mut spec, network, added, &mut used) {
                Ok(0) => {
                    done = true;
                    break;
                }
                Ok(n) => n,
                Err(e) => {
                    failed.push(format!("{name} ({e})"));
                    done = true;
                    break;
                }
            };
            match state
                .cluster
                .update_spec(vm.id, Some(vm.revision), vm.labels.clone(), &spec)
                .await
            {
                Ok(_) => {
                    filled += count;
                    done = true;
                    break;
                }
                Err(ClusterError::Rejected(Rejection::RevisionMismatch { .. })) => {}
                Err(e) if crate::ipam::is_ip_taken(&e) => {}
                Err(e) => {
                    failed.push(format!("{name} ({e})"));
                    done = true;
                    break;
                }
            }
        }
        if !done {
            failed.push(format!("{name} (it kept changing)"));
        }
    }
    (filled, failed)
}

/// 서브넷 하나의 크기와 사용
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SubnetUsage {
    #[schema(value_type = String)]
    pub cidr: String,
    /// 자동 할당 범위의 주소 수(예약 빼고, 아주 크면 u64 끝에서 멈춤)
    pub size: u64,
    /// 이 서브넷에서 NIC·라우터 외부·유동 IP가 쓰는 주소 수(풀 밖 주소 포함)
    pub used: u64,
    /// 자동 할당 범위에서 남은 주소 수
    pub free: u64,
    /// 유동 IP 풀(계획 66 — 라우터 외부 주소와 유동 IP의 자리)의 크기·사용·남음. 풀이 없으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub floating: Option<FloatingUsage>,
}

/// 유동 IP 풀의 크기와 사용
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FloatingUsage {
    pub size: u64,
    pub used: u64,
    pub free: u64,
}

/// 할당 행의 종류(계획 66 §8)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AllocationKind {
    /// VM NIC
    #[default]
    Nic,
    /// 라우터 외부 주소(`vm`·`vm_name`은 라우터의 id·이름)
    Router,
    /// 유동 IP(`vm`·`vm_name`은 유동 IP의 id·이름, 붙은 VM은 `target`)
    FloatingIp,
    /// 부하 분산기의 VIP나 바깥 VIP(`vm`·`vm_name`은 부하 분산기의 id·이름 — 계획 67)
    LbVip,
    /// 부하 분산기의 건강 검사 출발 주소(`vm`·`vm_name`은 부하 분산기의 id·이름 — 계획 67 §7.3)
    LbMonitor,
}

impl AllocationKind {
    fn is_nic(&self) -> bool {
        *self == AllocationKind::Nic
    }
}

/// NIC(또는 라우터 외부·유동 IP) 하나의 주소
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IpAllocation {
    /// 없으면 `nic`
    #[serde(default, skip_serializing_if = "AllocationKind::is_nic")]
    #[schema(default)]
    pub kind: AllocationKind,
    pub vm: Uuid,
    pub vm_name: String,
    /// 유동 IP가 붙은 VM의 이름(부른 사용자가 읽을 수 있을 때만)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub target: Option<String>,
    /// NIC 순번(0부터)
    pub nic: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub mac: Option<String>,
    #[schema(value_type = Vec<String>)]
    pub ips: Vec<IpAddr>,
    /// 논리 포트의 지금 상태(OVN에서 읽음). 읽지 못했으면 null
    pub live: Option<PortLive>,
}

/// OVN의 논리 포트 상태
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PortLive {
    /// 포트가 바인딩되어 흐름이 깔렸다(NB `up`).
    pub up: bool,
    /// 바인딩한 노드(이름, 모르는 chassis면 그 이름). 바인딩 전이거나 SB를 읽지 못했으면 없다.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub node: Option<String>,
}

/// `GET /networks/{key}/ips`의 질의
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct IpsQuery {
    /// 거짓이면 OVN 포트 상태(`live`)를 읽지 않는다(목록의 사용률처럼 주소만 볼 때 — 그때 `live`는 모두 null이고
    /// `live_error`도 없다). 기본 참
    #[serde(default = "yes")]
    pub live: bool,
}

fn yes() -> bool {
    true
}

/// `GET /networks/{key}/ips`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NetworkIps {
    pub network: String,
    pub subnets: Vec<SubnetUsage>,
    /// 템플릿이 아닌 VM의 이 네트워크 NIC마다(VM 이름, NIC 순). 부른 사용자가 읽을 수 있는 VM의 것만 있다.
    pub allocations: Vec<IpAllocation>,
    /// 부른 사용자가 읽을 수 없는 VM(다른 폴더)의 NIC 수: 목록에서 빠졌지만 `subnets`의 사용 수에는 들었다.
    #[serde(default, skip_serializing_if = "is_zero")]
    #[schema(default)]
    pub hidden: usize,
    /// OVN을 읽지 못한 까닭(그때 `live`는 모두 null)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(nullable = false, default)]
    pub live_error: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// 주소의 비트(IPv4는 아래 32비트)
fn bits(ip: IpAddr) -> u128 {
    match ip.to_canonical() {
        IpAddr::V4(v) => u32::from(v).into(),
        IpAddr::V6(v) => v.into(),
    }
}

/// 자동 할당 범위(비트, 양 끝 포함). 풀이 없으면 CIDR에서 망 주소·브로드캐스트를 뺀 것이다.
fn ranges(subnet: &Subnet) -> Vec<(u128, u128)> {
    if !subnet.pools.is_empty() {
        return subnet
            .pools
            .iter()
            .map(|p| (bits(p.start), bits(p.end)))
            .collect();
    }
    let host = if subnet.is_ipv4() { 32 } else { 128 } - u32::from(subnet.cidr.prefix);
    let first = bits(subnet.cidr.addr);
    let last = first | ((1u128 << host) - 1);
    let last = if subnet.is_ipv4() { last - 1 } else { last };
    vec![(first + 1, last)]
}

/// 주소가 자동 할당 범위 안이고 예약이 아닌지
fn in_pool(subnet: &Subnet, ip: IpAddr) -> bool {
    let b = bits(ip);
    ip.to_canonical().is_ipv4() == subnet.is_ipv4()
        && ranges(subnet).iter().any(|(s, e)| (*s..=*e).contains(&b))
        && !ipam::reserved(subnet).contains(&ip.to_canonical())
}

/// 유동 IP 풀의 범위(비트)
fn floating_ranges(subnet: &Subnet) -> Vec<(u128, u128)> {
    subnet
        .floating_pools
        .iter()
        .map(|p| (bits(p.start), bits(p.end)))
        .collect()
}

/// 범위들의 크기(예약 빼고)
fn ranges_size(subnet: &Subnet, ranges: &[(u128, u128)]) -> u128 {
    let total = ranges
        .iter()
        .fold(0u128, |sum, (a, b)| sum.saturating_add(b - a + 1));
    let reserved = ipam::reserved(subnet)
        .into_iter()
        .filter(|ip| ranges.iter().any(|(s, e)| (*s..=*e).contains(&bits(*ip))))
        .count() as u128;
    total.saturating_sub(reserved)
}

/// 자동 할당 범위의 크기(예약 빼고)
fn pool_size(subnet: &Subnet) -> u128 {
    ranges_size(subnet, &ranges(subnet))
}

/// SDN 네트워크의 주소: 서브넷마다 크기·사용·남음(모든 VM), NIC마다 VM·MAC·주소와 OVN 논리 포트의 `up`·바인딩
/// 노드(API 노드가 NB·SB 팔로어에서도 읽는다 — 못 읽으면 `live` null과 `live_error`). 네트워크 읽기 권한. NIC 목록은
/// 부른 사용자가 읽을 수 있는 VM의 것뿐이고 나머지는 `hidden` 수로만 알린다(리뷰 1 I-1 — 네트워크를 함께 쓰는 다른
/// 폴더의 VM 이름·주소를 드러내지 않게). `live=false`면 OVN을 읽지 않는다(목록의 사용률). 커널 네트워크(계획 107)는 OVN
/// 포트가 없어 `live`를 채우지 않는다. 서브넷 없는 커널 네트워크면 409 `network_immutable`.
#[utoipa::path(get, path = "/networks/{key}/ips", tag = "networks",
    params(("key" = String, Path, description = "id or name"), IpsQuery),
    responses((status = 200, body = NetworkIps), (status = "4XX", body = crate::error::ErrorBody)))]
pub async fn network_ips(
    State(state): State<Arc<AppState>>,
    principal: Principal,
    Path(key): Path<String>,
    Query(query): Query<IpsQuery>,
) -> Result<Json<NetworkIps>, ApiError> {
    let network = lookup::<NetworkSpec>(&state.cluster, &key)?;
    if !crate::ipam::managed(&network.spec) {
        return Err(ApiError::conflict(
            "network_immutable",
            format!(
                "network {:?} has no subnets and no IPAM; add a subnet with `network subnet add`",
                network.name
            ),
        ));
    }
    let (_, mut vms) = state.cluster.list::<VmSpec>()?;
    vms.retain(|v| !v.spec.template);
    vms.sort_by(|a, b| a.name.cmp(&b.name));
    let mut allocations = Vec::new();
    for vm in &vms {
        for (i, nic) in vm.spec.nics.iter().enumerate() {
            if nic.network != network.name {
                continue;
            }
            allocations.push(IpAllocation {
                kind: AllocationKind::Nic,
                target: None,
                vm: vm.id,
                vm_name: vm.name.clone(),
                nic: i,
                mac: nic.mac.map(|m| m.to_string()),
                ips: nic.ips.clone(),
                live: None,
            });
        }
    }
    // 라우터 외부 주소와 유동 IP(계획 66 §8 — 공급자 네트워크)
    let (_, routers) = state
        .cluster
        .list::<orbivisor_types::router::RouterSpec>()?;
    let (_, fips) = state
        .cluster
        .list::<orbivisor_types::floating_ip::FloatingIpSpec>()?;
    let mut routing: Vec<(IpAllocation, bool)> = Vec::new();
    for r in &routers {
        if let Some(e) = r
            .spec
            .external
            .as_ref()
            .filter(|e| e.network == network.name)
        {
            let sees = state.authz.allows(
                &principal,
                orbivisor_types::authz::Privilege::SystemRead,
                crate::authz::AuthzObject::authz_target(r),
            );
            routing.push((
                IpAllocation {
                    kind: AllocationKind::Router,
                    vm: r.id,
                    vm_name: r.name.clone(),
                    target: None,
                    nic: 0,
                    mac: None,
                    ips: e.ips.clone(),
                    live: None,
                },
                sees,
            ));
        }
    }
    for f in fips.iter().filter(|f| f.spec.network == network.name) {
        let sees = state.authz.allows(
            &principal,
            orbivisor_types::authz::Privilege::SystemRead,
            crate::authz::AuthzObject::authz_target(f),
        );
        let target = f
            .spec
            .target
            .and_then(|t| vms.iter().find(|v| v.id == t.vm))
            .filter(|vm| {
                state.authz.allows(
                    &principal,
                    orbivisor_types::authz::Privilege::SystemRead,
                    crate::authz::AuthzObject::authz_target(*vm),
                )
            })
            .map(|vm| vm.name.clone());
        routing.push((
            IpAllocation {
                kind: AllocationKind::FloatingIp,
                vm: f.id,
                vm_name: f.name.clone(),
                target,
                nic: 0,
                mac: None,
                ips: f.spec.address.into_iter().collect(),
                live: None,
            },
            sees,
        ));
    }
    // 부하 분산기의 VIP·바깥 VIP·건강 검사 주소(계획 67)
    let (_, lbs) = state
        .cluster
        .list::<orbivisor_types::load_balancer::LoadBalancerSpec>()?;
    for l in &lbs {
        let sees = state.authz.allows(
            &principal,
            orbivisor_types::authz::Privilege::SystemRead,
            crate::authz::AuthzObject::authz_target(l),
        );
        let vips: Vec<IpAddr> = l
            .spec
            .vip
            .filter(|_| l.spec.network == network.name)
            .into_iter()
            .chain(
                l.spec
                    .external
                    .as_ref()
                    .filter(|e| e.network == network.name)
                    .and_then(|e| e.ip),
            )
            .map(IpAddr::V4)
            .collect();
        let monitor = l.spec.monitor_for(&network.name).map(IpAddr::V4);
        for (kind, ips) in [
            (AllocationKind::LbVip, vips),
            (AllocationKind::LbMonitor, monitor.into_iter().collect()),
        ] {
            if ips.is_empty() {
                continue;
            }
            routing.push((
                IpAllocation {
                    kind,
                    vm: l.id,
                    vm_name: l.name.clone(),
                    target: None,
                    nic: 0,
                    mac: None,
                    ips,
                    live: None,
                },
                sees,
            ));
        }
    }
    let subnets = network
        .spec
        .subnets
        .iter()
        .map(|s| {
            let size = pool_size(s);
            let used: Vec<IpAddr> = allocations
                .iter()
                .chain(routing.iter().map(|(a, _)| a))
                .flat_map(|a| a.ips.iter().copied())
                .filter(|ip| s.cidr.contains(*ip))
                .collect();
            let in_pool = used.iter().filter(|ip| in_pool(s, **ip)).count() as u128;
            let floating = (!s.floating_pools.is_empty()).then(|| {
                let ranges = floating_ranges(s);
                let size = ranges_size(s, &ranges);
                let taken = used
                    .iter()
                    .filter(|ip| ranges.iter().any(|(a, b)| (*a..=*b).contains(&bits(**ip))))
                    .count() as u128;
                FloatingUsage {
                    size: u64::try_from(size).unwrap_or(u64::MAX),
                    used: u64::try_from(taken).unwrap_or(u64::MAX),
                    free: u64::try_from(size.saturating_sub(taken)).unwrap_or(u64::MAX),
                }
            });
            SubnetUsage {
                cidr: s.cidr.to_string(),
                size: u64::try_from(size).unwrap_or(u64::MAX),
                used: used.len() as u64,
                free: u64::try_from(size.saturating_sub(in_pool)).unwrap_or(u64::MAX),
                floating,
            }
        })
        .collect();
    let readable: Vec<Uuid> = state
        .authz
        .filter(&principal, vms.iter())?
        .into_iter()
        .map(|v| v.id)
        .collect();
    let all = allocations.len() + routing.len();
    allocations.retain(|a| readable.contains(&a.vm));
    allocations.extend(
        routing
            .into_iter()
            .filter(|(_, sees)| *sees)
            .map(|(a, _)| a),
    );
    let hidden = all - allocations.len();
    let live_error = if allocations.is_empty() || !query.live || !network.spec.is_sdn() {
        None
    } else {
        Box::pin(read_live(&state, &mut allocations)).await.err()
    };
    Ok(Json(NetworkIps {
        network: network.name,
        subnets,
        allocations,
        hidden,
        live_error,
    }))
}

/// OVN을 읽을 설정과 중앙들(보기의 `live` — 이 노드가 OVN을 읽지 않거나 SDN이 준비되지 않았으면 까닭)
pub(crate) type OvnReader<'a> = (
    &'a crate::ovn_sync::OvnSyncConfig,
    Vec<crate::ovn_sync::CentralHost>,
    Vec<Node>,
);

pub(crate) fn ovn_reader(state: &AppState) -> Result<OvnReader<'_>, String> {
    let Some(config) = &state.ovn else {
        return Err("this node does not read OVN".into());
    };
    let sdn = find_sdn(&state.cluster)
        .map_err(|e| e.message)?
        .filter(|s| s.status.phase == SdnPhase::Ready && !s.status.centrals.is_empty())
        .ok_or("SDN (OVN) is not ready")?;
    let (_, nodes) = state
        .cluster
        .list::<NodeSpec>()
        .map_err(|e| e.to_string())?;
    let centrals = crate::ovn_sync::central_hosts(&sdn, &nodes);
    Ok((config, centrals, nodes))
}

/// 할당마다 OVN 논리 포트의 지금 상태를 채운다.
async fn read_live(state: &AppState, allocations: &mut [IpAllocation]) -> Result<(), String> {
    let (config, centrals, nodes) = ovn_reader(state)?;
    let ports = crate::ovn_sync::read_ports(config, &centrals)
        .await
        .map_err(|e| e.to_string())?;
    let names: BTreeMap<String, &str> = nodes
        .iter()
        .map(|n| (n.id.to_string(), n.name.as_str()))
        .collect();
    for a in allocations.iter_mut().filter(|a| a.kind.is_nic()) {
        let Ok(mac) = a.mac.as_deref().unwrap_or_default().parse() else {
            continue;
        };
        let port = orbivisor_types::sdn::port_name(a.vm, mac);
        let found = ports.get(&port);
        a.live = Some(PortLive {
            up: found.is_some_and(|p| p.up),
            node: found
                .and_then(|p| p.chassis.as_ref())
                .map(|c| names.get(c).map_or_else(|| c.clone(), |n| (*n).to_string())),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subnet(json: serde_json::Value) -> Subnet {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn pool_size_leaves_out_reserved_addresses() {
        // /24: 망 주소·브로드캐스트 밖 254개에서 게이트웨이를 뺀다.
        assert_eq!(
            pool_size(&subnet(serde_json::json!({ "cidr": "10.0.0.0/24" }))),
            253
        );
        let pools = subnet(serde_json::json!({
            "cidr": "10.0.0.0/24", "pools": [{ "start": "10.0.0.10", "end": "10.0.0.19" }]
        }));
        assert_eq!(pool_size(&pools), 10);
        let v6 = subnet(serde_json::json!({ "cidr": "fd00::/64", "dhcp": false }));
        assert_eq!(pool_size(&v6), (1u128 << 64) - 2);
    }

    #[test]
    fn even_central_counts_warn() {
        use crate::sdn_ops::even_warning;
        assert!(even_warning(1).is_none());
        assert!(even_warning(3).is_none());
        assert!(even_warning(2).unwrap().contains("2 central nodes"));
        assert!(!warning_header(even_warning(4)).is_empty());
        assert!(warning_header(None).is_empty());
    }

    #[test]
    fn cert_names_follow_the_node_address_and_links() {
        let mut node: Node = Resource::new(
            "n1",
            NodeSpec {
                folder: None,
                sdn: None,
                address: "10.0.0.5:8006".into(),
                maintenance: false,
                witness: false,
                roles: None,
                host_resources: None,
                gpu: None,
            },
        );
        node.status.cluster_addresses = vec!["10.1.0.5:8007".into()];
        assert_eq!(
            cert_names(&node),
            ["10.0.0.5", "10.1.0.5", "localhost", "127.0.0.1", "::1"]
        );
        // 루프백·지정 안 함·링크 로컬·멀티캐스트는 400(리뷰 1 I-5)
        for bad in [
            "127.0.0.1",
            "::1",
            "0.0.0.0",
            "169.254.0.5",
            "fe80::1",
            "224.0.0.1",
        ] {
            let err = central_ip(&node, Some(bad.parse().unwrap())).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{bad}");
        }
        // 노드 자신의 주소가 루프백이면(한 기계의 클러스터) 루프백이 그 노드의 주소다.
        let mut local = node.clone();
        local.spec.address = "127.0.0.1:8006".into();
        local.status.cluster_addresses.clear();
        assert_eq!(
            central_ip(&local, Some("127.0.0.1".parse().unwrap())).unwrap(),
            "127.0.0.1".parse::<IpAddr>().unwrap()
        );
        assert!(central_ip(&local, Some("::1".parse().unwrap())).is_err());
        // IPv4 대응 IPv6는 IPv4로 본다.
        assert_eq!(
            central_ip(&node, Some("::ffff:10.1.0.5".parse().unwrap())).unwrap(),
            "10.1.0.5".parse::<IpAddr>().unwrap()
        );
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(central_ip(&node, None).unwrap(), ip("10.0.0.5"));
        assert_eq!(
            central_ip(&node, Some(ip("10.1.0.5"))).unwrap(),
            ip("10.1.0.5")
        );
        let err = central_ip(&node, Some(ip("10.9.9.9"))).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert!(
            err.message.contains("not in the certificate"),
            "{}",
            err.message
        );
    }
}
