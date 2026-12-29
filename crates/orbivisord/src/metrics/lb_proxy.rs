//! 부하 분산 프록시의 측정(계획 178-4). [`crate::lb_proxy`]가 2초마다 받는 HAProxy의 통계에서 늘어난 만큼을 세고, 5초마다 부하
//! 분산기마다의 한 점을 기록([`History`])에 적는다. 멤버의 지난 1분과 5xx를 세는 지난 5분은 메모리에 둔다.
//!
//! - 통계는 설정을 다시 읽으면 0부터 다시 센다. 설정이나 다시 띄운 횟수가 바뀌었거나 줄어든 수가 있으면 처음부터 센 것으로 본다. 다시
//!   읽기 직전 2초의 몫과 옛 작업자에 남은 연결의 통신량은 빠진다.
//! - 요청의 경로와 본문은 받지 않는다.
//! - 프록시는 바깥에서 온 바이트를 읽는 VM이라 그 답을 믿지 않는다. 터무니없는 수가 와도 넘치지 않게 실수로 더한다.

use std::collections::{HashMap, VecDeque};
use std::net::SocketAddrV4;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use orbivisor_restore::proxy::{ProxyRow, ProxyStatus};
use orbivisor_types::load_balancer::LbProtocol;
use orbivisor_types::metrics::{LbMemberRate, LbProxyTraffic};
use uuid::Uuid;

use super::history::History;

/// 기록의 `Raw5s` 칸
const INTERVAL: Duration = Duration::from_secs(5);
/// 멤버의 값을 고르는 1분과 5xx를 세는 5분
const MEMBER_TICKS: usize = 12;
const TICKS: usize = 60;

/// (리스너 포트, 몇째 규칙, 멤버)
type MemberKey = (u16, Option<u32>, SocketAddrV4);

#[derive(Debug, Clone, Copy, Default)]
struct Flow {
    new: f64,
    bytes_in: f64,
    bytes_out: f64,
    /// 물을 때마다 열려 있던 연결의 합
    open: f64,
}

/// 5초 동안 늘어난 만큼
#[derive(Debug, Default)]
struct Tick {
    secs: f64,
    /// 물은 횟수
    polls: f64,
    requests: f64,
    /// 2xx~5xx
    codes: [f64; 4],
    tls_failed: f64,
    answered: f64,
    wait_ms: f64,
    members: HashMap<MemberKey, Flow>,
}

/// 프록시 하나
struct Proxy {
    lb: Uuid,
    epoch: (Option<String>, u32),
    /// 앞 답의 [`counters`]
    rows: HashMap<RowKey, [u64; 10]>,
    at: Instant,
    now: Tick,
    /// 끝난 칸들. 답이 없던 칸은 `secs`가 0이다.
    ticks: VecDeque<Tick>,
    up: HashMap<MemberKey, Option<bool>>,
}

/// 이 노드에서 도는 프록시 VM마다의 셈
#[derive(Default)]
pub struct ProxyTraffic(Mutex<HashMap<Uuid, Proxy>>);

/// `tcp-80`과 `tcp-80-r0`([`orbivisor_types::lb_proxy::proxy_name`])의 포트와 규칙
fn place(proxy: &str) -> Option<(u16, Option<u32>)> {
    let rest = proxy.strip_prefix("tcp-")?;
    match rest.split_once("-r") {
        Some((port, rule)) => Some((port.parse().ok()?, Some(rule.parse::<u32>().ok()? + 1))),
        None => Some((rest.parse().ok()?, None)),
    }
}

/// 세는 줄: 리스너의 `FRONTEND`나 멤버. 다른 줄은 버린다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RowKey {
    Front(u16),
    Member(MemberKey),
}

fn row_key(row: &ProxyRow) -> Option<RowKey> {
    let (port, rule) = place(&row.proxy)?;
    if row.name == "FRONTEND" {
        return Some(RowKey::Front(port));
    }
    Some(RowKey::Member((port, rule, row.name.parse().ok()?)))
}

/// HAProxy의 상태 글(`UP 1/3`은 죽어 가는 중이지만 아직 받는다)
fn up(status: &str) -> Option<bool> {
    if status.starts_with("UP") {
        Some(true)
    } else if status.starts_with("DOWN") {
        Some(false)
    } else {
        None
    }
}

/// 늘기만 하는 값들
fn counters(r: &ProxyRow) -> [u64; 10] {
    let [a, b, c, d, e] = r.responses;
    let (total, bytes_in, bytes_out) = (r.total, r.bytes_in, r.bytes_out);
    [
        total,
        bytes_in,
        bytes_out,
        r.requests,
        r.tls_failed,
        a,
        b,
        c,
        d,
        e,
    ]
}

impl Proxy {
    fn observe(&mut self, epoch: (Option<String>, u32), rows: Vec<ProxyRow>, at: Instant) {
        let rows: Vec<_> = (rows.iter())
            .filter_map(|r| Some((row_key(r)?, counters(r), r)))
            .collect();
        let fell = |(key, now, _): &(RowKey, [u64; 10], &ProxyRow)| {
            let old = self.rows.get(key).copied().unwrap_or_default();
            now.iter().zip(old).any(|(now, old)| *now < old)
        };
        if self.epoch != epoch || rows.iter().any(fell) {
            self.rows.clear();
        }
        let t = &mut self.now;
        t.secs += (at - self.at).as_secs_f64();
        t.polls += 1.0;
        self.up.clear();
        for (key, now, r) in &rows {
            let old = self.rows.get(key).copied().unwrap_or_default();
            let more: [f64; 10] = std::array::from_fn(|i| (now[i] - old[i]) as f64);
            let [
                new,
                bytes_in,
                bytes_out,
                requests,
                tls_failed,
                _,
                codes @ ..,
            ] = more;
            match key {
                RowKey::Front(_) => {
                    t.requests += requests;
                    t.tls_failed += tls_failed;
                    for (sum, n) in t.codes.iter_mut().zip(codes) {
                        *sum += n;
                    }
                }
                RowKey::Member(key) => {
                    let answered: f64 = codes.iter().sum();
                    t.answered += answered;
                    t.wait_ms += answered * r.response_ms as f64;
                    let f = t.members.entry(*key).or_default();
                    f.new += new;
                    f.bytes_in += bytes_in;
                    f.bytes_out += bytes_out;
                    f.open += r.current as f64;
                    self.up.insert(*key, up(&r.status));
                }
            }
        }
        let rows = rows.into_iter().map(|(key, now, _)| (key, now)).collect();
        (self.epoch, self.rows, self.at) = (epoch, rows, at);
    }

    /// 칸 하나를 끝내고 그 점([`orbivisor_types::metrics::LB_PROXY_FIELDS`] 순서)을 돌려준다. 프록시가 답하지 않았으면 `None`이다.
    fn tick(&mut self) -> Option<[f64; 8]> {
        let t = std::mem::take(&mut self.now);
        let [ok, moved, client, server] = t.codes;
        let values = [
            t.requests,
            ok,
            moved,
            client,
            server,
            t.tls_failed,
            t.answered,
            t.wait_ms,
        ];
        let point = (t.secs > 0.0).then(|| values.map(|v| v / t.secs));
        self.ticks.push_back(t);
        if self.ticks.len() > TICKS {
            self.ticks.pop_front();
        }
        // 멤버의 셈은 1분만 쓴다.
        if let Some(i) = self.ticks.len().checked_sub(MEMBER_TICKS + 1) {
            self.ticks[i].members = HashMap::new();
        }
        point
    }

    /// 지금 있는 멤버마다의 지난 1분
    fn members(&self) -> Vec<LbMemberRate> {
        let recent = || self.ticks.iter().rev().take(MEMBER_TICKS);
        let secs = recent().map(|t| t.secs).sum::<f64>().max(1.0);
        let polls = recent().map(|t| t.polls).sum::<f64>().max(1.0);
        (self.up.iter())
            .map(|(key, up)| {
                let mut sum = Flow::default();
                for f in recent().filter_map(|t| t.members.get(key)) {
                    sum.new += f.new;
                    sum.bytes_in += f.bytes_in;
                    sum.bytes_out += f.bytes_out;
                    sum.open += f.open;
                }
                let (port, rule, member) = *key;
                LbMemberRate {
                    protocol: LbProtocol::Tcp,
                    port,
                    rule,
                    ip: *member.ip(),
                    member_port: member.port(),
                    up: *up,
                    new: sum.new / secs,
                    open: sum.open / polls,
                    bytes_in: sum.bytes_in / secs,
                    bytes_out: sum.bytes_out / secs,
                }
            })
            .collect()
    }
}

impl ProxyTraffic {
    fn lock(&self) -> MutexGuard<'_, HashMap<Uuid, Proxy>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 부하 분산기 `lb`의 프록시 `vm`이 지금 답한 것. 처음 본 것은 견줄 것이 없어 세지 않는다.
    pub fn observe(&self, vm: Uuid, lb: Uuid, status: &ProxyStatus, rows: Vec<ProxyRow>) {
        self.observe_at(vm, lb, status, rows, Instant::now());
    }

    fn observe_at(
        &self,
        vm: Uuid,
        lb: Uuid,
        status: &ProxyStatus,
        rows: Vec<ProxyRow>,
        at: Instant,
    ) {
        // HAProxy가 통계를 내지 못한 답은 잰 것이 아니다: 앞 누계를 두고, 멤버가 살아 있다고도 하지 않는다.
        if rows.is_empty() {
            return;
        }
        let epoch = (status.revision.clone(), status.restarts);
        let mut proxies = self.lock();
        if let Some(p) = proxies.get_mut(&vm).filter(|p| p.lb == lb) {
            p.observe(epoch, rows, at);
            return;
        }
        let mut up_now = HashMap::new();
        let mut base = HashMap::new();
        for r in &rows {
            let Some(key) = row_key(r) else { continue };
            base.insert(key, counters(r));
            if let RowKey::Member(key) = key {
                up_now.insert(key, up(&r.status));
            }
        }
        proxies.insert(
            vm,
            Proxy {
                lb,
                epoch,
                rows: base,
                at,
                now: Tick::default(),
                ticks: VecDeque::new(),
                up: up_now,
            },
        );
    }

    /// 이 노드에 없는 프록시를 잊는다.
    pub fn retain(&self, here: impl Fn(Uuid) -> bool) {
        self.lock().retain(|vm, _| here(*vm));
    }

    fn tick(&self) -> HashMap<Uuid, [f64; 8]> {
        let mut out: HashMap<Uuid, [f64; 8]> = HashMap::new();
        for p in self.lock().values_mut() {
            if let Some(point) = p.tick() {
                let sum = out.entry(p.lb).or_default();
                for (a, b) in sum.iter_mut().zip(point) {
                    *a += b;
                }
            }
        }
        out
    }

    pub fn members(&self, lb: Uuid) -> Vec<LbMemberRate> {
        let proxies = self.lock();
        let of = proxies.values().filter(|p| p.lb == lb);
        of.flat_map(Proxy::members).collect()
    }

    /// 프록시마다 하나. 지난 10초에 답하지 않은 프록시는 지금을 모르므로 뺀다.
    pub fn all(&self) -> Vec<LbProxyTraffic> {
        (self.lock().iter())
            .filter(|(_, p)| p.at.elapsed() < 2 * INTERVAL)
            .map(|(vm, p)| LbProxyTraffic {
                lb: p.lb,
                vm: *vm,
                whole: p.ticks.len() == TICKS,
                answers: (p.ticks.iter().flat_map(|t| t.codes)).sum::<f64>() as u64,
                errors: p.ticks.iter().map(|t| t.codes[3]).sum::<f64>() as u64,
                members: p.members(),
            })
            .collect()
    }
}

/// 끝나지 않으므로 부른 쪽이 멈춘다.
pub async fn run(history: Arc<History>) {
    use orbivisor_types::clock::{Clock, SystemClock};

    let mut interval = tokio::time::interval(INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        let points = history.proxies.tick();
        if points.is_empty() {
            continue;
        }
        let history = history.clone();
        let write = tokio::task::spawn_blocking(move || {
            let t = SystemClock.now_ms();
            for (lb, point) in points {
                history.record_lb_proxy(lb, t, point.map(|v| Some(v as f32)));
            }
        });
        if let Err(e) = write.await {
            tracing::warn!(error = %e, "cannot record the load balancer proxy metrics");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LB: Uuid = Uuid::from_u128(1);
    const VM: Uuid = Uuid::from_u128(2);

    /// 요청 `n`개: 그 가운데 `bad`개는 5xx이고 모두 멤버 10.0.0.9:8080이 답했다.
    fn rows(n: u64, bad: u64, state: &str) -> Vec<ProxyRow> {
        let front = ProxyRow {
            proxy: "tcp-80".into(),
            name: "FRONTEND".into(),
            status: "OPEN".into(),
            requests: n,
            tls_failed: n / 10,
            responses: [0, n - bad, 0, 0, bad],
            ..Default::default()
        };
        let server = ProxyRow {
            proxy: "tcp-80-r1".into(),
            name: "10.0.0.9:8080".into(),
            status: state.into(),
            current: 3,
            total: n,
            bytes_in: n * 100,
            bytes_out: n * 1000,
            responses: [0, n - bad, 0, 0, bad],
            response_ms: 20,
            ..Default::default()
        };
        let sum = ProxyRow {
            name: "BACKEND".into(),
            ..server.clone()
        };
        vec![front, server, sum]
    }

    struct Rig {
        traffic: ProxyTraffic,
        at: Instant,
        status: ProxyStatus,
    }

    impl Rig {
        fn poll(&mut self, n: u64, bad: u64, state: &str) {
            self.at += Duration::from_secs(2);
            self.traffic
                .observe_at(VM, LB, &self.status, rows(n, bad, state), self.at);
        }
    }

    impl Rig {
        /// HAProxy가 통계를 내지 못했을 때의 답
        fn poll_empty(&mut self) {
            self.at += Duration::from_secs(2);
            self.traffic
                .observe_at(VM, LB, &self.status, Vec::new(), self.at);
        }
    }

    fn rig() -> Rig {
        // 답이 막 온 것으로 보이게 지난 때부터 센다.
        let at = Instant::now().checked_sub(Duration::from_secs(8)).unwrap();
        Rig {
            traffic: ProxyTraffic::default(),
            at,
            status: ProxyStatus {
                revision: Some("a".into()),
                running: true,
                ..Default::default()
            },
        }
    }

    #[test]
    fn growth_becomes_rates_and_the_first_answer_is_only_a_base() {
        let mut r = rig();
        r.poll(1000, 100, "UP");
        assert!(r.traffic.tick().is_empty());
        r.poll(1010, 100, "UP");
        r.poll(1040, 110, "UP 1/3");
        let got = r.traffic.tick()[&LB];
        // 4초에 요청 40개, 그 가운데 5xx 10개, 한 요청에 20ms
        assert_eq!(got, [10.0, 7.5, 0.0, 0.0, 2.5, 1.0, 10.0, 200.0]);
        let seen = r.traffic.all();
        assert_eq!((seen.len(), seen[0].answers, seen[0].errors), (1, 40, 10));
        let m = &seen[0].members;
        assert_eq!(m.len(), 1, "{m:?}");
        assert_eq!(
            (m[0].port, m[0].rule, m[0].member_port),
            (80, Some(2), 8080)
        );
        assert_eq!((m[0].up, m[0].new, m[0].open), (Some(true), 10.0, 3.0));
        assert_eq!((m[0].bytes_in, m[0].bytes_out), (1000.0, 10_000.0));
        // 답이 없던 5초는 0이 아니라 모름이다.
        assert!(r.traffic.tick().is_empty());
        r.traffic.retain(|vm| vm != VM);
        assert!(r.traffic.all().is_empty());
    }

    /// Q-1976: 통계를 못 읽은 답은 누계를 되돌리지 않는다.
    #[test]
    fn an_answer_without_statistics_keeps_the_base() {
        let mut r = rig();
        r.poll(1000, 100, "UP");
        r.poll_empty();
        r.poll(1020, 100, "UP");
        // 4초에 요청 20개
        assert_eq!(r.traffic.tick()[&LB][0], 5.0);
    }

    /// Q-1978: 통계를 내지 못하는 프록시는 답한 프록시가 아니다(멤버 경보가 "모름"이 된다).
    #[test]
    fn a_proxy_without_statistics_has_not_answered() {
        let mut r = rig();
        r.poll_empty();
        assert!(r.traffic.all().is_empty());
        r.at = Instant::now().checked_sub(Duration::from_secs(20)).unwrap();
        r.poll(1000, 100, "UP");
        for _ in 0..8 {
            r.poll_empty();
        }
        assert!(r.traffic.all().is_empty());
    }

    #[test]
    fn a_reload_starts_from_zero() {
        let mut r = rig();
        r.poll(1000, 0, "UP");
        // 새 설정: 그새 옛 수를 넘었어도 처음부터 센 것이다.
        r.status.revision = Some("b".into());
        r.poll(1200, 0, "DOWN");
        assert_eq!(r.traffic.tick()[&LB][0], 600.0);
        assert_eq!(r.traffic.members(LB)[0].up, Some(false));
        // 설정은 같은데 줄었다(VM이 다시 켜졌다).
        r.poll(20, 0, "no check");
        assert_eq!(r.traffic.tick()[&LB][0], 10.0);
        assert_eq!(r.traffic.members(LB)[0].up, None);
    }

    #[test]
    fn absurd_numbers_do_not_overflow() {
        let mut r = rig();
        r.poll(0, 0, "UP");
        for _ in 0..3 {
            r.poll(0, 0, "UP");
            r.at += Duration::from_secs(2);
            let mut rows = rows(0, 0, "UP");
            for row in &mut rows {
                (row.total, row.requests, row.current) = (u64::MAX, u64::MAX, u64::MAX);
                (row.responses, row.response_ms) = ([u64::MAX; 5], u64::MAX);
            }
            r.traffic.observe_at(VM, LB, &r.status, rows, r.at);
        }
        r.traffic.tick();
        assert_eq!(r.traffic.all()[0].errors, u64::MAX);
        assert!(r.traffic.members(LB)[0].new.is_finite());
    }

    #[test]
    fn old_ticks_leave() {
        let mut r = rig();
        r.poll(0, 0, "UP");
        r.poll(100, 50, "UP");
        r.traffic.tick();
        for _ in 0..MEMBER_TICKS {
            r.traffic.tick();
        }
        assert_eq!(r.traffic.members(LB)[0].new, 0.0);
        let seen = &r.traffic.all()[0];
        assert_eq!((seen.errors, seen.whole), (50, false));
        for _ in 0..TICKS {
            r.traffic.tick();
        }
        let seen = &r.traffic.all()[0];
        assert_eq!((seen.errors, seen.whole), (0, true));
    }
}
