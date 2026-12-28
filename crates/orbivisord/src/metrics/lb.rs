//! 부하 분산기 측정(계획 178): 5초마다 이 노드의 conntrack에서 OVN이 나눈 연결을 떠 부하 분산기마다 새 연결·열린 연결·
//! 통신량을 기록([`History`])에 적고, 멤버마다의 지난 1분을 메모리에 둔다. 노드마다 자기가 나눈 몫이고 읽는 쪽(API)이 더한다.
//!
//! - 부하 분산기가 하나도 없으면 conntrack을 읽지 않는다.
//! - 연결은 VIP와 포트로 부하 분산기에 잇는다. 서로 다른 네트워크의 부하 분산기 둘이 같은 VIP와 포트를 쓰면 멤버 주소로
//!   가리고, 그래도 하나로 정해지지 않으면 어느 쪽에도 넣지 않는다(남의 통신량을 보이지 않게).
//! - 바이트는 `nf_conntrack_acct`가 켜진 뒤에 생긴 연결만 센다. 꺼져 있으면 켜고, 켜지 못하면 바이트를 모름으로 둔다.

// 측정은 Linux에서만 돈다(다른 곳에서는 시험만 부른다).
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::Ipv4Addr;
use std::sync::Arc;

use orbivisor_cluster::Cluster;
use orbivisor_driver::conntrack::{Tally, Target};
#[cfg(target_os = "linux")]
use orbivisor_types::load_balancer::LoadBalancerSpec;
use orbivisor_types::load_balancer::{LbProtocol, LoadBalancer, MemberNic, vips};
use orbivisor_types::metrics::LbMemberRate;
#[cfg(target_os = "linux")]
use orbivisor_types::vm::VmSpec;
use orbivisor_types::vm::{MacAddr, Vm};
use uuid::Uuid;

use super::history::History;

/// 측정 주기(기록의 `Raw5s` 칸)
#[cfg(target_os = "linux")]
const INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
/// 멤버마다의 값을 이만큼의 측정으로 고른다(1분).
const WINDOW: usize = 12;
#[cfg(target_os = "linux")]
const ACCT: &str = "/proc/sys/net/netfilter/nf_conntrack_acct";

type Addr = (Ipv4Addr, u16);

/// (프로토콜, VIP와 포트) → 그 VIP를 쓰는 부하 분산기와 멤버 주소들
type Vips = HashMap<(LbProtocol, Addr), Vec<(Uuid, HashSet<Addr>)>>;

fn protocol(number: u8) -> Option<LbProtocol> {
    match number {
        6 => Some(LbProtocol::Tcp),
        17 => Some(LbProtocol::Udp),
        _ => None,
    }
}

/// 멤버로 고른 VM NIC의 IPv4 주소와 네트워크
pub(crate) fn member_nic(vms: &[Vm], vm: Uuid, mac: MacAddr) -> Option<MemberNic> {
    let v = vms.iter().find(|v| v.id == vm)?;
    let n = v.spec.nics.iter().find(|n| n.mac == Some(mac))?;
    let ip = n.ips.iter().find_map(|ip| match ip {
        std::net::IpAddr::V4(v4) => Some(*v4),
        std::net::IpAddr::V6(_) => None,
    })?;
    Some(MemberNic {
        ip,
        network: n.network.clone(),
    })
}

fn vip_table(lbs: &[LoadBalancer], vms: &[Vm]) -> Vips {
    let nic = |vm: Uuid, mac| member_nic(vms, vm, mac);
    let addr = |s: &str| {
        let a: std::net::SocketAddrV4 = s.parse().ok()?;
        Some((*a.ip(), a.port()))
    };
    let mut out = Vips::new();
    for lb in lbs {
        let spec = lb.front_spec();
        for p in spec.protocols() {
            for (vip, members) in vips(&spec, p, nic) {
                let Some(vip) = addr(&vip) else { continue };
                let members = members.split(',').filter_map(addr).collect();
                out.entry((p, vip)).or_default().push((lb.id, members));
            }
        }
    }
    out
}

/// 연결 묶음이 어느 부하 분산기의 것인지. 하나로 정해지지 않으면 `None`이다.
fn owner(table: &Vips, (proto, vip, member): &Target) -> Option<(Uuid, LbProtocol)> {
    let p = protocol(*proto)?;
    let found = table.get(&(p, *vip))?;
    if let [(id, _)] = found.as_slice() {
        return Some((*id, p));
    }
    let mut with_member = found.iter().filter(|(_, m)| m.contains(member));
    let (id, _) = with_member.next()?;
    with_member.next().is_none().then_some((*id, p))
}

/// (리스너 프로토콜, 포트, 멤버)
type MemberKey = (LbProtocol, u16, Addr);

/// 부하 분산기 → 멤버 → 셈
type Tallies = HashMap<Uuid, BTreeMap<MemberKey, Tally>>;

/// 지난 1분의 측정들과 그것에서 낸 값
#[derive(Default)]
struct Window {
    /// 측정마다 (걸린 초, 셈)
    ticks: VecDeque<(f64, Tallies)>,
}

impl Window {
    /// 이번 측정을 넣고 부하 분산기마다의 점(초당 새 연결, 열린 연결, 받은·보낸 바이트/초)을 돌려준다. 통신이 없던 부하 분산기는
    /// 0이다. `bytes`가 거짓이면 바이트를 모른다.
    fn push(
        &mut self,
        table: &Vips,
        secs: f64,
        tallies: &BTreeMap<Target, Tally>,
        bytes: bool,
    ) -> HashMap<Uuid, [Option<f32>; 4]> {
        let mut now: Tallies = (table.values().flatten())
            .map(|(id, _)| (*id, BTreeMap::new()))
            .collect();
        for (target, t) in tallies {
            let Some((id, p)) = owner(table, target) else {
                continue;
            };
            // 안 VIP와 바깥 VIP의 같은 리스너는 한 줄이다.
            let m = (now.entry(id).or_default())
                .entry((p, target.1.1, target.2))
                .or_default();
            m.new += t.new;
            m.open += t.open;
            m.bytes_in += t.bytes_in;
            m.bytes_out += t.bytes_out;
        }
        let points = now
            .iter()
            .map(|(id, members)| {
                let sum = |f: fn(&Tally) -> u64| members.values().map(f).sum::<u64>() as f64;
                let rate = |v: f64| Some((v / secs) as f32);
                let flow = |v: f64| if bytes { rate(v) } else { None };
                let point = [
                    rate(sum(|t| t.new)),
                    Some(sum(|t| t.open) as f32),
                    flow(sum(|t| t.bytes_in)),
                    flow(sum(|t| t.bytes_out)),
                ];
                (*id, point)
            })
            .collect();
        self.ticks.push_back((secs, now));
        if self.ticks.len() > WINDOW {
            self.ticks.pop_front();
        }
        points
    }

    fn members(&self) -> HashMap<Uuid, Vec<LbMemberRate>> {
        let secs: f64 = self.ticks.iter().map(|(s, _)| s).sum();
        let count = self.ticks.len() as f64;
        let mut sums = Tallies::new();
        for (id, members) in self.ticks.iter().flat_map(|(_, t)| t) {
            for (key, t) in members {
                let s = sums.entry(*id).or_default().entry(*key).or_default();
                s.new += t.new;
                s.open += t.open;
                s.bytes_in += t.bytes_in;
                s.bytes_out += t.bytes_out;
            }
        }
        sums.into_iter()
            .map(|(id, members)| {
                let rows = members
                    .into_iter()
                    .map(|((protocol, port, (ip, member_port)), t)| LbMemberRate {
                        protocol,
                        port,
                        ip,
                        member_port,
                        new: t.new as f64 / secs,
                        open: t.open as f64 / count,
                        bytes_in: t.bytes_in as f64 / secs,
                        bytes_out: t.bytes_out as f64 / secs,
                    })
                    .collect();
                (id, rows)
            })
            .collect()
    }
}

/// 측정을 돈다. 끝나지 않으므로 부른 쪽이 멈춘다. conntrack이 없는 곳(Linux 아님)에서는 아무것도 하지 않는다.
#[cfg(not(target_os = "linux"))]
pub async fn run(_cluster: Arc<Cluster>, _history: Arc<History>) {
    std::future::pending::<()>().await;
}

#[cfg(target_os = "linux")]
pub async fn run(cluster: Arc<Cluster>, history: Arc<History>) {
    use orbivisor_driver::conntrack::{Counter, dump_balanced};
    use orbivisor_types::clock::{Clock, SystemClock};

    let mut interval = tokio::time::interval(INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut counter = Counter::default();
    let mut window = Window::default();
    let mut last: Option<std::time::Instant> = None;
    let mut warned = false;
    loop {
        interval.tick().await;
        let (Ok((_, lbs)), Ok((_, vms))) =
            (cluster.list::<LoadBalancerSpec>(), cluster.list::<VmSpec>())
        else {
            continue;
        };
        let table = vip_table(&lbs, &vms);
        if table.is_empty() {
            if last.take().is_some() {
                counter = Counter::default();
                window = Window::default();
                history.set_lb_members(HashMap::new());
            }
            continue;
        }
        let history = history.clone();
        let taken = tokio::task::spawn_blocking(move || {
            let bytes = accounting();
            let dump = match dump_balanced() {
                Ok(d) => d,
                Err(e) => {
                    // 지난 1분이 멈춘 값으로 남지 않게
                    history.set_lb_members(HashMap::new());
                    return Err((e, counter, window));
                }
            };
            let at = std::time::Instant::now();
            let tallies = counter.observe(&dump);
            // 처음 뜬 것은 견줄 것이 없다.
            if let Some(before) = last {
                let secs = (at - before).as_secs_f64();
                let t = SystemClock.now_ms();
                for (id, point) in window.push(&table, secs, &tallies, bytes) {
                    history.record_lb(id, t, point);
                }
                history.set_lb_members(window.members());
            }
            Ok((counter, window, at))
        })
        .await;
        match taken {
            Ok(Ok((c, w, at))) => {
                (counter, window, last) = (c, w, Some(at));
                warned = false;
            }
            Ok(Err((e, c, w))) => {
                (counter, window) = (c, w);
                if !std::mem::replace(&mut warned, true) {
                    tracing::warn!(error = %e, "cannot read conntrack; load balancer metrics are missing");
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "the load balancer metrics reader failed");
                (counter, window, last) = (Counter::default(), Window::default(), None);
            }
        }
    }
}

/// 연결마다의 바이트 셈을 켠다(꺼져 있을 때만 쓴다). 켜져 있으면 참
#[cfg(target_os = "linux")]
fn accounting() -> bool {
    match std::fs::read_to_string(ACCT) {
        Ok(v) if v.trim() == "0" => match std::fs::write(ACCT, "1") {
            Ok(()) => {
                tracing::info!("turned on nf_conntrack_acct for load balancer traffic");
                true
            }
            Err(e) => {
                tracing::debug!(error = %e, "cannot turn on nf_conntrack_acct");
                false
            }
        },
        Ok(_) => true,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(last: u8, port: u16) -> Addr {
        (Ipv4Addr::new(10, 0, 0, last), port)
    }

    fn table(rows: &[(u128, Addr, &[Addr])]) -> Vips {
        let mut out = Vips::new();
        for (id, vip, members) in rows {
            out.entry((LbProtocol::Tcp, *vip))
                .or_default()
                .push((Uuid::from_u128(*id), members.iter().copied().collect()));
        }
        out
    }

    fn tally(new: u64, open: u64, bytes: u64) -> Tally {
        Tally {
            new,
            open,
            bytes_in: bytes,
            bytes_out: bytes * 2,
        }
    }

    #[test]
    fn a_vip_shared_by_two_networks_is_told_apart_by_the_member_or_left_out() {
        let t = table(&[
            (1, a(100, 80), &[a(1, 80), a(9, 80)]),
            (2, a(100, 80), &[a(2, 80), a(9, 80)]),
            (3, a(101, 80), &[a(3, 80)]),
        ]);
        let who = |vip, member| owner(&t, &(6, vip, member)).map(|(id, _)| id.as_u128());
        assert_eq!(who(a(100, 80), a(2, 80)), Some(2));
        assert_eq!(who(a(100, 80), a(9, 80)), None);
        assert_eq!(who(a(100, 80), a(7, 80)), None);
        // 하나뿐인 VIP는 뗀 멤버의 남은 연결도 그 부하 분산기의 것이다.
        assert_eq!(who(a(101, 80), a(7, 80)), Some(3));
        assert_eq!(who(a(102, 80), a(3, 80)), None);
        assert_eq!(owner(&t, &(17, a(101, 80), a(3, 80))), None);
    }

    #[test]
    fn a_tick_becomes_rates_and_an_idle_balancer_is_zero() {
        let t = table(&[
            (1, a(100, 80), &[a(1, 80), a(2, 80)]),
            (2, a(101, 80), &[a(3, 80)]),
        ]);
        let one = Uuid::from_u128(1);
        let mut w = Window::default();
        let seen = BTreeMap::from([
            ((6, a(100, 80), a(1, 80)), tally(10, 4, 1000)),
            ((6, a(100, 80), a(2, 80)), tally(5, 2, 500)),
        ]);
        let p = w.push(&t, 5.0, &seen, true);
        assert_eq!(p[&one], [Some(3.0), Some(6.0), Some(300.0), Some(600.0)]);
        assert_eq!(p[&Uuid::from_u128(2)], [Some(0.0); 4]);
        let p = w.push(&t, 5.0, &BTreeMap::new(), false);
        assert_eq!(p[&one], [Some(0.0), Some(0.0), None, None]);
        let m = &w.members()[&one];
        assert_eq!((m[0].ip, m[0].new, m[0].open), (a(1, 80).0, 1.0, 2.0));
        // 1분이 지난 측정은 빠진다.
        for _ in 0..WINDOW {
            w.push(&t, 5.0, &BTreeMap::new(), true);
        }
        assert!(!w.members().contains_key(&one));
    }
}
