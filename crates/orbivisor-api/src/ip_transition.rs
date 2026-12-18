//! 켜진 VM의 NIC 주소 바꾸기(계획 128). `PUT /vms/{key}`가 켜진 VM의 있던 NIC 주소를 바꾸면 NIC 스펙에 전환
//! (`NicSpec.ip_transition`)을 둬 옛 주소도 포트 보안이 받고 IPAM·Raft가 잡아 두게 한다([`apply`]). 리더의
//! [`IpTransitionKeeper`]가 게스트가 새 주소를 쓰거나(게스트 에이전트) VM을 다시 켜거나 시한이 지나면 지운다.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use orbivisor_types::audit::AuditTarget;
use orbivisor_types::node::LIVE_NIC_IP;
use orbivisor_types::vm::{
    MAX_TRANSITION_IPS_PER_FAMILY, MacAddr, NicIpTransition, NicSpec, Vm, VmPhase, VmSpec,
};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::audit::system_entry;
use crate::error::ApiError;
use crate::state::AppState;

/// 옛 주소를 함께 받는 시간(30분)
pub const TRANSITION_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// 키퍼 간격
pub const IP_TRANSITION_INTERVAL: Duration = Duration::from_secs(15);

/// 같은 NIC(같은 MAC·네트워크)
fn same_nic<'a>(nics: &'a [NicSpec], nic: &NicSpec) -> Option<&'a NicSpec> {
    nics.iter()
        .find(|n| n.mac.is_some() && n.mac == nic.mac && n.network == nic.network)
}

fn canonical(ips: &[IpAddr]) -> Vec<IpAddr> {
    let mut v: Vec<IpAddr> = ips.iter().map(|ip| ip.to_canonical()).collect();
    v.sort();
    v
}

/// `PUT`으로 쓸 스펙 `spec`의 NIC 전환을 정한다(계획 128 §2 — 요청의 `ip_transition`은 버린다). `current`는 저장된 VM,
/// `live`는 모든 노드가 `live-nic-ip`를 아는지, `now`는 지금(유닉스 ms)이다.
///
/// - 꺼진 VM·템플릿: 전환이 없다(켜진 VM의 주소를 바꾸지 않았으니 받을 옛 주소도 없다).
/// - 켜진 VM의 있던 NIC(같은 MAC·네트워크)에 주소가 있었고 바뀌면: `live`가 아니면 409 `vm_running`(계획 65 그대로), VM이
///   `running`이 아니거나 `started_at`이 없으면 409 `vm_running`, 아니면 옛 주소 = (살아 있는 전환의 옛 주소 ∪ 지금 주소) −
///   새 주소로 30분짜리 전환을 둔다. 체계마다 [`MAX_TRANSITION_IPS_PER_FAMILY`]를 넘으면 409 `ip_transition_busy`. 새 주소가
///   옛 주소를 모두 품으면(주소 더하기) 전환이 없다.
/// - 주소가 그대로인 NIC는 살아 있는 전환을 그대로 둔다.
pub(crate) fn apply(
    current: &Vm,
    spec: &mut VmSpec,
    stopped: bool,
    live: bool,
    now: u64,
) -> Result<(), ApiError> {
    let started = current.status.started_at;
    for (i, nic) in spec.nics.iter_mut().enumerate() {
        nic.ip_transition = None;
        if stopped || spec.template {
            continue;
        }
        let Some(old) = same_nic(&current.spec.nics, nic) else {
            continue;
        };
        let carried = old.live_transition(started).cloned();
        if old.ips.is_empty() || canonical(&old.ips) == canonical(&nic.ips) {
            nic.ip_transition = carried;
            continue;
        }
        if !live {
            return Err(ApiError::conflict(
                "vm_running",
                format!(
                    "cannot change the addresses of NIC {i} of VM {:?} while it is running until every node is upgraded; stop it first",
                    current.name
                ),
            ));
        }
        let Some(boot) = started.filter(|_| current.status.phase == VmPhase::Running) else {
            return Err(ApiError::conflict(
                "vm_running",
                format!(
                    "cannot change the addresses of NIC {i} of VM {:?} while it is starting, stopping or migrating (or was started before this version — restart it once)",
                    current.name
                ),
            ));
        };
        let new = canonical(&nic.ips);
        let mut olds: Vec<IpAddr> = Vec::new();
        for ip in carried
            .iter()
            .flat_map(|t| t.old_ips.iter())
            .chain(old.ips.iter())
            .map(|ip| ip.to_canonical())
        {
            if !new.contains(&ip) && !olds.contains(&ip) {
                olds.push(ip);
            }
        }
        if olds.is_empty() {
            continue;
        }
        for v4 in [true, false] {
            if olds.iter().filter(|ip| ip.is_ipv4() == v4).count() > MAX_TRANSITION_IPS_PER_FAMILY {
                return Err(ApiError::conflict(
                    "ip_transition_busy",
                    format!(
                        "NIC {i} of VM {:?} still allows {} old addresses from earlier changes; wait until the guest uses its address (or restart the VM) before changing it again",
                        current.name, MAX_TRANSITION_IPS_PER_FAMILY
                    ),
                ));
            }
        }
        olds.sort_by_key(|ip| !ip.is_ipv4());
        nic.ip_transition = Some(NicIpTransition {
            old_ips: olds,
            boot,
            started_at: now,
            expires_at: now + TRANSITION_TIMEOUT.as_millis() as u64,
        });
    }
    Ok(())
}

/// 감사 줄에 덧붙일 전환 시작(`nic0 ips 10.0.0.5 -> 10.0.0.9 (old allowed for 30 min)`)
pub(crate) fn audit(spec: &VmSpec, before: Option<&VmSpec>) -> Vec<String> {
    let Some(before) = before else {
        return Vec::new();
    };
    let list = |ips: &[IpAddr]| {
        ips.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("+")
    };
    spec.nics
        .iter()
        .enumerate()
        .filter_map(|(i, nic)| {
            let t = nic.ip_transition.as_ref()?;
            let old = same_nic(&before.nics, nic)?;
            (old.ip_transition.as_ref().map(|o| o.started_at) != Some(t.started_at)).then(|| {
                format!(
                    "nic{i} ips {} -> {} (old {} allowed for {} min)",
                    list(&old.ips),
                    list(&nic.ips),
                    list(&t.old_ips),
                    TRANSITION_TIMEOUT.as_secs() / 60
                )
            })
        })
        .collect()
}

/// 전환이 끝난 까닭
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// 게스트 에이전트가 새 주소를 알림
    Guest,
    /// VM을 껐거나 다시 켬(살아 있지 않음)
    Restarted,
    /// 시한이 지남
    Timeout,
}

impl EndReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Guest => "guest",
            Self::Restarted => "restarted",
            Self::Timeout => "timeout",
        }
    }
}

/// 게스트가 알린 NIC(MAC → 주소들)에서 이 NIC의 새 주소가 모두 보이는지
fn guest_uses(nic: &NicSpec, guest: &[(MacAddr, Vec<IpAddr>)]) -> bool {
    let Some(mac) = nic.mac else {
        return false;
    };
    let Some((_, seen)) = guest.iter().find(|(m, _)| *m == mac) else {
        return false;
    };
    !nic.ips.is_empty() && nic.ips.iter().all(|ip| seen.contains(&ip.to_canonical()))
}

/// NIC 하나의 전환을 끝낼지(게스트 정보 `guest`는 읽었을 때만)
pub(crate) fn end_reason(
    nic: &NicSpec,
    started_at: Option<u64>,
    now: u64,
    guest: Option<&[(MacAddr, Vec<IpAddr>)]>,
) -> Option<EndReason> {
    nic.ip_transition.as_ref()?;
    let Some(t) = nic.live_transition(started_at) else {
        return Some(EndReason::Restarted);
    };
    if now >= t.expires_at {
        return Some(EndReason::Timeout);
    }
    guest
        .is_some_and(|g| guest_uses(nic, g))
        .then_some(EndReason::Guest)
}

/// 주소 전환 키퍼. 모든 노드에서 띄우고 리더인 노드에서만 일한다.
pub struct IpTransitionKeeper {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

impl IpTransitionKeeper {
    pub fn spawn(state: Arc<AppState>, every: Duration) -> Self {
        let (shutdown, rx) = oneshot::channel();
        Self {
            shutdown,
            task: tokio::spawn(run(state, every, rx)),
        }
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(());
        let _ = self.task.await;
    }
}

async fn run(state: Arc<AppState>, every: Duration, mut shutdown: oneshot::Receiver<()>) {
    let mut interval = tokio::time::interval(every);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let ticker = IpTransitionTicker::new(state);
    loop {
        tokio::select! {
            _ = &mut shutdown => return,
            _ = interval.tick() => {}
        }
        tokio::select! {
            _ = &mut shutdown => return,
            _ = Box::pin(ticker.tick_once()) => {}
        }
    }
}

/// 한 고리의 일(시험이 직접 부른다)
pub struct IpTransitionTicker {
    state: Arc<AppState>,
}

impl IpTransitionTicker {
    pub fn new(state: Arc<AppState>) -> Self {
        Self { state }
    }

    /// 리더이고 모든 노드가 `live-nic-ip`를 알리면 끝난 전환을 지운다. 지운 것마다 `(VM 이름, NIC 순번, 까닭)`.
    pub async fn tick_once(&self) -> Vec<(String, usize, EndReason)> {
        let cluster = &self.state.cluster;
        if cluster.members().leader != Some(cluster.id()) {
            return Vec::new();
        }
        if !crate::cluster::missing_feature(cluster, LIVE_NIC_IP).is_ok_and(|m| m.is_empty()) {
            return Vec::new();
        }
        if cluster.read_barrier().await.is_err() {
            return Vec::new();
        }
        let Ok((_, vms)) = cluster.list::<VmSpec>() else {
            return Vec::new();
        };
        let mut ended = Vec::new();
        for vm in vms
            .iter()
            .filter(|v| v.spec.nics.iter().any(|n| n.ip_transition.is_some()))
        {
            ended.extend(Box::pin(self.end_vm(vm)).await);
        }
        ended
    }

    async fn end_vm(&self, vm: &Vm) -> Vec<(String, usize, EndReason)> {
        let now = orbivisor_types::task::now_ms();
        let started = vm.status.started_at;
        // 시한·재시작으로 끝나지 않는 전환이 있을 때만 게스트에 묻는다(캐시 — 60초마다 모음).
        let waiting = vm
            .spec
            .nics
            .iter()
            .any(|n| n.ip_transition.is_some() && end_reason(n, started, now, None).is_none());
        let guest: Option<Vec<(MacAddr, Vec<IpAddr>)>> = if waiting {
            crate::guest::cached_info(&self.state, vm)
                .await
                .map(|info| {
                    info.interfaces
                        .iter()
                        .filter_map(|g| {
                            let mac: MacAddr =
                                g.mac.as_deref()?.to_ascii_lowercase().parse().ok()?;
                            Some((
                                mac,
                                g.addresses.iter().map(|a| a.ip.to_canonical()).collect(),
                            ))
                        })
                        .collect()
                })
        } else {
            None
        };
        let mut spec = vm.spec.clone();
        let mut ended = Vec::new();
        for (i, nic) in spec.nics.iter_mut().enumerate() {
            if let Some(reason) = end_reason(nic, started, now, guest.as_deref()) {
                nic.ip_transition = None;
                ended.push((vm.name.clone(), i, reason));
            }
        }
        if ended.is_empty() {
            return ended;
        }
        // 리비전으로 쓴다 — 그사이 바뀌었으면 다음 고리에서 다시 본다.
        if let Err(e) = self
            .state
            .cluster
            .update_spec(vm.id, Some(vm.revision), vm.labels.clone(), &spec)
            .await
        {
            tracing::debug!(vm = %vm.name, error = %e, "address transition keeper: not written");
            return Vec::new();
        }
        for (name, i, reason) in &ended {
            self.state.audit.record(system_entry(
                "vm.ip-transition.end",
                AuditTarget {
                    kind: "vms".into(),
                    key: name.clone(),
                },
                format!(
                    "VM {name} NIC {i}: stopped allowing its old addresses ({})",
                    reason.as_str()
                ),
            ));
        }
        ended
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use orbivisor_types::resource::Resource;

    fn running(ips: &[&str]) -> Vm {
        let mut vm: Vm = Resource::new(
            "web",
            serde_json::from_value(serde_json::json!({
                "cpu": { "cores": 1 }, "memory_mib": 256, "machine": "virt", "power": "running",
                "nics": [{ "network": "t", "model": "virtio", "mac": "52:54:00:00:00:01", "ips": ips }]
            }))
            .unwrap(),
        );
        vm.status.phase = VmPhase::Running;
        vm.status.started_at = Some(100);
        vm
    }

    fn ips(v: &[&str]) -> Vec<IpAddr> {
        v.iter().map(|s| s.parse().unwrap()).collect()
    }

    fn change(vm: &Vm, to: &[&str]) -> VmSpec {
        let mut spec = vm.spec.clone();
        spec.nics[0].ips = ips(to);
        spec
    }

    #[test]
    fn changing_a_running_nic_starts_a_transition() {
        let vm = running(&["10.0.0.5"]);
        let mut spec = change(&vm, &["10.0.0.9"]);
        apply(&vm, &mut spec, false, true, 1000).unwrap();
        let t = spec.nics[0].ip_transition.clone().unwrap();
        assert_eq!(t.old_ips, ips(&["10.0.0.5"]));
        assert_eq!((t.boot, t.started_at), (100, 1000));
        assert_eq!(t.expires_at, 1000 + 30 * 60 * 1000);
        assert_eq!(
            audit(&spec, Some(&vm.spec)),
            vec!["nic0 ips 10.0.0.5 -> 10.0.0.9 (old 10.0.0.5 allowed for 30 min)"]
        );
        // 그대로 다시 보내면(웹의 다른 칸 바꾸기) 전환이 이어진다 — 요청의 칸은 버린다.
        let mut next = vm.clone();
        next.spec = spec.clone();
        let mut again = spec.clone();
        again.nics[0].ip_transition = None;
        apply(&next, &mut again, false, true, 2000).unwrap();
        assert_eq!(again.nics[0].ip_transition, Some(t.clone()));
        assert!(audit(&again, Some(&next.spec)).is_empty());
        // 클라이언트가 지어낸 전환은 버린다.
        let mut forged = vm.spec.clone();
        forged.nics[0].ip_transition = Some(NicIpTransition {
            old_ips: ips(&["10.0.0.77"]),
            ..t.clone()
        });
        apply(&vm, &mut forged, false, true, 2000).unwrap();
        assert_eq!(forged.nics[0].ip_transition, None);
        // 꺼진 VM은 전환이 없다.
        let mut spec = change(&vm, &["10.0.0.9"]);
        apply(&vm, &mut spec, true, true, 1000).unwrap();
        assert_eq!(spec.nics[0].ip_transition, None);
    }

    #[test]
    fn running_changes_are_refused_when_not_possible() {
        let vm = running(&["10.0.0.5"]);
        // 버전이 섞인 클러스터: 지금처럼 409 `vm_running`
        let e = apply(&vm, &mut change(&vm, &["10.0.0.9"]), false, false, 1).unwrap_err();
        assert_eq!((e.status, e.code), (StatusCode::CONFLICT, "vm_running"));
        // 켜는 중·started_at 없음
        let mut starting = vm.clone();
        starting.status.phase = VmPhase::Starting;
        let e = apply(&starting, &mut change(&vm, &["10.0.0.9"]), false, true, 1).unwrap_err();
        assert_eq!(e.code, "vm_running");
        let mut old = vm.clone();
        old.status.started_at = None;
        let e = apply(&old, &mut change(&vm, &["10.0.0.9"]), false, true, 1).unwrap_err();
        assert_eq!(e.code, "vm_running");
    }

    /// 전환 중에 또 바꾸면 옛 주소를 모은다. 되돌리면 그 주소는 옛 목록에서 빠진다. 체계마다 둘을 넘으면 409.
    #[test]
    fn changing_again_during_a_transition() {
        let vm = running(&["10.0.0.5"]);
        let mut b = change(&vm, &["10.0.0.9"]);
        apply(&vm, &mut b, false, true, 1000).unwrap();
        let mut at_b = vm.clone();
        at_b.spec = b;
        // 되돌리기 A: 옛 목록은 B만
        let mut back = change(&at_b, &["10.0.0.5"]);
        apply(&at_b, &mut back, false, true, 2000).unwrap();
        assert_eq!(
            back.nics[0].ip_transition.as_ref().unwrap().old_ips,
            ips(&["10.0.0.9"])
        );
        // C로: 옛 목록은 A·B, 시한은 새로
        let mut c = change(&at_b, &["10.0.0.11"]);
        apply(&at_b, &mut c, false, true, 2000).unwrap();
        let t = c.nics[0].ip_transition.clone().unwrap();
        assert_eq!(t.old_ips, ips(&["10.0.0.5", "10.0.0.9"]));
        assert_eq!(t.expires_at, 2000 + 30 * 60 * 1000);
        let mut at_c = vm.clone();
        at_c.spec = c;
        let e = apply(&at_c, &mut change(&at_c, &["10.0.0.12"]), false, true, 3000).unwrap_err();
        assert_eq!(
            (e.status, e.code),
            (StatusCode::CONFLICT, "ip_transition_busy")
        );
        // 다시 켠 VM에서는 앞 전환이 살아 있지 않다 — 새로 하나
        let mut rebooted = at_c.clone();
        rebooted.status.started_at = Some(200);
        let mut d = change(&rebooted, &["10.0.0.12"]);
        apply(&rebooted, &mut d, false, true, 3000).unwrap();
        let t = d.nics[0].ip_transition.clone().unwrap();
        assert_eq!((t.old_ips, t.boot), (ips(&["10.0.0.11"]), 200));
        // 주소 더하기(IPv6)는 전환이 없다.
        let mut add = change(&vm, &["10.0.0.5", "fd00::5"]);
        apply(&vm, &mut add, false, true, 1).unwrap();
        assert_eq!(add.nics[0].ip_transition, None);
    }

    #[test]
    fn transitions_end_on_guest_restart_or_timeout() {
        let vm = running(&["10.0.0.5"]);
        let mut spec = change(&vm, &["10.0.0.9"]);
        apply(&vm, &mut spec, false, true, 1000).unwrap();
        let nic = &spec.nics[0];
        let mac: MacAddr = "52:54:00:00:00:01".parse().unwrap();
        assert_eq!(end_reason(nic, Some(100), 2000, None), None);
        let old = [(mac, ips(&["10.0.0.5"]))];
        assert_eq!(end_reason(nic, Some(100), 2000, Some(&old)), None);
        let other = [("52:54:00:00:00:02".parse().unwrap(), ips(&["10.0.0.9"]))];
        assert_eq!(end_reason(nic, Some(100), 2000, Some(&other)), None);
        let new = [(mac, ips(&["10.0.0.5", "10.0.0.9"]))];
        assert_eq!(
            end_reason(nic, Some(100), 2000, Some(&new)),
            Some(EndReason::Guest)
        );
        assert_eq!(
            end_reason(nic, Some(101), 2000, None),
            Some(EndReason::Restarted)
        );
        assert_eq!(
            end_reason(nic, None, 2000, None),
            Some(EndReason::Restarted)
        );
        let end = 1000 + 30 * 60 * 1000;
        assert_eq!(
            end_reason(nic, Some(100), end, None),
            Some(EndReason::Timeout)
        );
        assert_eq!(end_reason(&vm.spec.nics[0], Some(100), end, None), None);
        // 포트 보안이 받는 주소
        assert_eq!(
            nic.allowed_ips(Some(100), 2000),
            ips(&["10.0.0.9", "10.0.0.5"])
        );
        assert_eq!(nic.allowed_ips(Some(100), end), ips(&["10.0.0.9"]));
        assert_eq!(nic.allowed_ips(Some(5), 2000), ips(&["10.0.0.9"]));
    }
}
