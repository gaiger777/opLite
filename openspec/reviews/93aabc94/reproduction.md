# 격리 시험과 재현 범위

[검토 요약](../../revision-93aabc94.md) · [상태 대조](issues.tsv) · [실행 집계](tests.tsv)

두 시점의 결과를 구분한다. `a4cb899c`는 문서를 병합한 직후이고 제품 코드는 `eacc3851`과 같다. `93aabc94`에는 EVPN 변경이 추가됐다. 두 시험 모두 이전 빌드로 `dd3d6195`를 사용했다. 테스트용 노드·임시 디렉터리·모의 응답만 사용했다. 배포 클러스터의 데이터나 사용자의 작업 트리에 시험 코드를 추가하지 않았다.

## 순차 업그레이드 시험

Q-1991의 재현은 아래 명령으로 만든 앞 판과 두 대상 판에서 같은 저장소 시험을 사용한다. 앞 판 노드 3개가 켜져 자료를 준비하고 기능 공지를 읽은 직후, `crates/orbivisord/tests/upgrade.rs::rolling_upgrade_from_the_previous_build`가 `MIXED_CHECKED`에 없는 기능을 찾는다. 이 목록에서 중단하면 실제 교체·읽기 쓰기 유지·새 기능 거절·되돌리기 단언은 실행되지 않는다. 더 새 데이터 디렉터리 거부 시험은 독립적이다.

| 대상 | 목록에 없는 기능 | 결과 |
|---|---|---|
| `a4cb899c` | `wire-encryption`, `port-mirror`, `sdn-failover`, `router-bgp` | 순차 교체 전 실패 |
| `93aabc94` | 앞의 네 가지와 `evpn-zone` | 순차 교체 전 실패 |

`lb-proxy`·`lb-tls`는 목록에 있다. 실제 공통 기능 검사와 시험 등록 누락은 별개다. 시험을 통과시키기 위해 목록을 수정하지 않았다.

별도로 `93aabc94` API에 `lb-proxy`, `lb-tls`, `wire-encryption`, `port-mirror`, `router-bgp`, `evpn-zone` 중 한 기능만 빠진 모의 노드를 넣었다. 해당 기능이 필요한 경보 조건을 단독으로 넣거나 `any`로 묶어 생성 요청을 보냈다. 6종씩 두 경우 모두 409 `cluster_upgrading`을 받았다. 이 12개 요청은 `sdn-failover`나 실제 노드 교체를 다루지 않는다.

## 입력에 따른 차이

| 항목 | 입력 | 관찰한 결과 |
|---|---|---|
| Q-1976 | 같은 프록시에서 2초 간격으로 누계 1,000, 빈 행, 1,020 | 직전 기준이 사라져 4초 동안의 요청 수가 1,020건, 초당 255건으로 계산된다. 두 정상 표본의 차는 20건이다. |
| Q-1977 | 마지막 표본을 10초보다 오래된 것으로 설정한 뒤 추가 수집 없이 집계 | 전체 현재 관측에서 빠지지만 상세 멤버에는 초당 10건과 열린 연결 3개가 남는다. 최근 구간 평균의 의도는 미확인이다. |
| Q-1978 | 장애 검사 대상이 있는 두 프록시에서 무응답과 빈 통계 응답 비교 | 멤버 장애와 정상 멤버 없음 두 조건 모두 무응답은 `None`, 빈 행은 `Some(false)`다. 실제 알림 전송은 확인하지 않았다. |
| Q-1988 | 같은 노드의 정상 대상 둘. 한 VM IP만 검색 | `impactOf`에서 2→0이 2→1로 바뀐다. 노드 전원을 끄지 않았다. |
| Q-1989 | 이전 응답처럼 포트 배열을 생략 | `vipText`에서 TypeError가 발생한다. 구판과 신판의 실제 동시 배포 여부는 미확인이다. |
| Q-1346·1347·1353 | 미할당 주소 검색, 검사하지 않은 멤버, 같은 네트워크의 두 NIC | 검색 결과가 비고, 정상 수 대신 대상 수가 나오며, 두 NIC 주소가 함께 출력된다. |
| Q-1506 | 식으로 출력한 뒤 다시 읽기 | 새 부하 분산 조건 둘은 왕복한다. 암호화·미러링·BGP·EVPN과 기존 `pool_path_down`은 `unknown condition`이다. |
| Q-1960·1961 | 디스크 사용 3 GiB·할당 2 GiB | 한국어 도움말은 “할당의 할당 초과”다. 표만 비율을 숨기고 카드·노드·하드웨어는 150%를 보인다. |
| Q-1964·1965 | 전부 실패, 자동 확장 조회만 실패, 미지원 응답을 각각 주입 | 상세 400과 목록 200 빈 결과, 성공한 통신 조회에 빈 자동 확장과 빈 오류 목록, 미지원 409를 구분했다. 화면은 이 시험에서 다시 열지 않았다. |
| Q-1967·1968 | 기능을 하나씩 누락한 노드, 빈 규칙 목록 | `lb-metrics` 누락 시 직접·트리 모두 409, 웹 추천은 12개, API 생성 10개다. `sdn-services`만 빠지면 단독 409, 트리 201이다. |
| Q-1969 | 추천 이름에 다른 조건을 전달 | 이름에 따른 한국어 제목이 우선한다. 추천 규칙 12개 제목도 확인했다. |
| Q-1971·1975 | 이중화 번역을 미리 불러오지 않고 설정만 있는 VM을 조회 | Primary와 Not started가 보이며 Secondary 행은 없다. 실제 복제 동작은 별개다. |

실패 증상을 확인하는 별도 시험은 그 증상이 나타나면 통과한다. 저장소 회귀 시험 성공 건수에는 합산하지 않는다. 처음 웹 모의 입력을 대조할 때 `takenDefaults`의 대체 규칙 이름 포함 여부와 식 파서 범위를 관찰한 뒤 재현 조건을 명시했다.

## 재실행 방법

저장소 루트, Python 3.11 이상, Rust 툴체인, Node와 pnpm, 저장소의 빌드 의존성이 필요하다. 다음 명령은 소스 사본을 임시 경로에 준비한다. 실제 실행에서는 서로 다른 빌드의 잠금과 시험 대기를 줄이기 위해 작업 디렉터리를 분리했다.

```bash
export REVIEW_DIR="$(mktemp -d)"
for ref in dd3d6195 a4cb899c 93aabc94; do
  mkdir "$REVIEW_DIR/$ref"
  git archive "$ref" | tar -xf - -C "$REVIEW_DIR/$ref"
done
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
(cd "$REVIEW_DIR/dd3d6195" && cargo build --locked -p orbivisord --bin orbivisord)
export ORBIVISOR_UPGRADE_FROM="$REVIEW_DIR/dd3d6195/target/debug"
for ref in a4cb899c 93aabc94; do
  (cd "$REVIEW_DIR/$ref" && cargo test --locked -p orbivisord --features upgrade-it --test upgrade -- --nocapture --test-threads=1)
done
```

다음 Python 블록은 앞서 만든 임시 사본에만 추가 시험을 쓴다. 각 사본을 새로 만든 뒤 한 번만 실행한다.

```python
from pathlib import Path
import os
root = Path(os.environ['REVIEW_DIR'])
old, newer = root/'a4cb899c', root/'93aabc94'
assert not (old/'.git').exists() and not (newer/'.git').exists()
def append_module(path, body):
    s = path.read_text().rstrip()
    assert s.endswith('}') and 'reverse_lb_q' not in s
    path.write_text(s[:-1]+body+'}\n')
def append_file(path,body):
    with path.open('a') as f:
        f.write('\n'+body+'\n')
a=old/'crates/orbivisor-api/tests'
s=(a/'lb_autoscale.rs').read_text()
s=s.replace('        let column = match &q.scope {','''        if let Some(why) = failure_scope(q) {
            return Err(why);
        }
        let column = match &q.scope {''')
x='''
static REVIEW_FAIL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn failure_scope(q: &HistoryQuery) -> Option<HistoryError> {
    match REVIEW_FAIL.load(std::sync::atomic::Ordering::SeqCst) {
        1 => Some(HistoryError::Io("no data".to_owned())),
        2 if matches!(q.scope, HistoryScope::LbScale { .. }) => Some(HistoryError::Io("missing scale".to_owned())),
        3 => Some(HistoryError::Unsupported),
        _ => None,
    }
}
#[tokio::test]
async fn review_history_empty_paths() {
    let rig = Rig::start().await;
    rig.enable().await;
    let path = "/load-balancers/front/metrics?range=hour";
    let admin = &rig.admin;
    let (ok, data) = admin.get(path).await;
    assert_eq!(ok, StatusCode::OK);
    assert_eq!(data["autoscale"]["lb_members"]["avg"][0], 2.0);
    REVIEW_FAIL.store(1, std::sync::atomic::Ordering::SeqCst);
    let (bad, body) = admin.get(path).await;
    assert_eq!(bad, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "lb_member_unreachable");
    let (list, empty) = admin.get("/metrics/load-balancers").await;
    assert_eq!(list, StatusCode::OK);
    assert_eq!(empty, json!({"items": {}, "start": 0, "step_ms": 0}));
    REVIEW_FAIL.store(2, std::sync::atomic::Ordering::SeqCst);
    let (ok, data) = admin.get(path).await;
    assert_eq!(ok, StatusCode::OK);
    assert_eq!(data["autoscale"], json!({}));
    assert_eq!(data["unreachable"],json!([]));
    assert_eq!(data["unsupported"],json!([]));
    assert_eq!(data["columns"]["lb_new"]["avg"][0], 2.0);
    REVIEW_FAIL.store(3, std::sync::atomic::Ordering::SeqCst);
    let (old, body) = admin.get(path).await;
    assert_eq!(old, StatusCode::CONFLICT);
    assert_eq!(body["code"], "cluster_upgrading");
}
'''
(a/'review_history.rs').write_text(s+x)
s=(a/'alerts.rs').read_text()
y='''
#[tokio::test]
async fn review_mixed_rules() {
    use orbivisor_types::node::{FEATURES, LB_METRICS, SDN_SERVICES};
    for absent in [LB_METRICS, SDN_SERVICES] {
        let rig = Rig::start().await;
        let admin = rig.env.admin().await;
        rig.target("ops", "json").await;
        add_node(&rig.env, "old", NodeStatus {
             online: true,
             features: FEATURES.iter().filter(|f| **f != absent).map(|f| f.to_string()).collect(),
             ..NodeStatus::default()
        }).await;
        let leaf = json!({"kind": "sdn_lb_no_members"});
        let any = json!({"kind": "any", "of": [leaf.clone(), {"kind":"sdn_lb_autoscale_max"}]});
        for (i,cond) in [leaf,any].iter().enumerate() {
            let (status,body) = admin.post("/alert-rules", json!({"name":format!("review{i}"),"spec":{"condition":cond,"severity":"warning","targets":["ops"]}})).await;
            println!("without {absent} at {i}: {status:?}, code={}",body["code"]);
            if i == 0 || absent == LB_METRICS {
                assert_eq!(status, StatusCode::CONFLICT);
                assert_eq!(body["code"],"cluster_upgrading");
            } else {
                assert_eq!(status,StatusCode::CREATED);
            }
        }
        if absent == LB_METRICS {
            let (status, body) = admin.post("/alert-rules/sdn-defaults",json!({"targets":["ops"]})).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(body["created"].as_array().unwrap().len(), 10);
            assert_eq!(body["existing"], json!([]));
        }
    }
}
'''
(a/'review_alerts.rs').write_text(s+y)
append_module(old/'crates/orbivisord/src/metrics/lb_proxy.rs', r'''
    #[test]
    fn reverse_lb_q1976_empty_stats_forget_base() {
        let mut r = rig();
        r.poll(1_000, 100, "UP");
        r.at += Duration::from_secs(2);
        r.traffic.observe_at(VM, LB, &r.status, Vec::new(), r.at);
        r.poll(1_020, 100, "UP");
        let tick = r.traffic.tick();
        let seen = r.traffic.all();
        assert_eq!(tick[&LB][0], 255.0);
        assert_eq!((seen[0].answers, seen[0].errors), (1020, 100));
        eprintln!("Q-1976 new={} answers={} errors={}",tick[&LB][0],seen[0].answers,seen[0].errors);
    }

    #[test]
    fn reverse_lb_q1977_members_outlive_online_window() {
        let mut r = rig();
        r.at = Instant::now().checked_sub(Duration::from_secs(20)).unwrap();
        r.poll(100, 0, "UP");
        r.poll(120, 0, "UP");
        r.traffic.tick();
        r.traffic.tick();
        r.traffic.tick();
        assert!(r.traffic.all().is_empty());
        let m = r.traffic.members(LB);
        assert_eq!((m[0].new, m[0].open), (10.0, 3.0));
        eprintln!("Q-1977 all=0 new={} open={}",m[0].new,m[0].open);
    }
''')
append_file(old/'crates/orbivisor-types/src/alert/sdn/tests.rs', r'''#[test]
fn reverse_lb_q1978_no_stats_seen_as_no_failure() {
    let s = sdn(&[1]);
    let spec = json!({
        "network": "t1", "vip": "10.10.0.50", "proxy": {},
        "listeners": [{
            "protocol": "tcp", "port": 80, "health": {},
            "members": [{"ip": "10.10.0.8", "port": 8080}, {"ip": "10.10.0.9", "port": 8080}],
            "http": {"rules": [{"hosts": ["a.test"], "members": [{"ip": "10.10.0.9", "port": 81}]}]}
        }]
    });
    let mut lb: LoadBalancer = Resource::new("web", serde_json::from_value(spec).unwrap());
    let (one_vm, other_vm) = (Uuid::from_u128(71), Uuid::from_u128(72));
    let vm = |id, mac: &str| json!({"vm": id, "mac": mac, "phase": "in-service", "since": 0});
    let state = json!({"serving": true, "failures": 0, "retry_at": 0,
        "vms": [vm(one_vm, "52:54:00:00:00:71"), vm(other_vm, "52:54:00:00:00:72")]});
    lb.status.proxy = Some(serde_json::from_value(state).unwrap());
    let obs = SdnObservations {
        term: 1,
        at: NOW,
        ..Default::default()
    };
    // 프록시 하나가 본 것: (끝자리, 멤버 포트, 규칙, 삶)과 답·5xx의 수
    let proxy = |vm, members: &[(u8, u16, Option<u32>, bool)], answers, errors| LbProxyTraffic {
        lb: lb.id,
        vm,
        whole: true,
        answers,
        errors,
        members: (members.iter())
            .map(
                |&(last, member_port, rule, up)| crate::metrics::LbMemberRate {
                    protocol: crate::load_balancer::LbProtocol::Tcp,
                    port: 80,
                    rule,
                    ip: [10, 10, 0, last].into(),
                    member_port,
                    up: Some(up),
                    new: 0.0,
                    open: 0.0,
                    bytes_in: 0.0,
                    bytes_out: 0.0,
                },
            )
            .collect(),
    };
    let run_with = |obs: &SdnObservations, condition, seen: Option<&[LbProxyTraffic]>| {
        let lbs = [lb.clone()];
        let mut i = inputs(Some(&s), &[]);
        i.load_balancers = &lbs;
        i.lb_proxies = seen;
        i.observed = Some(obs);
        let mut r = rule("sdn_lb_member_down");
        r.condition = condition;
        let f = evaluate(&r, &i).remove(0);
        (f.holds, f.detail.unwrap_or_default())
    };
    let quiet = obs.clone();
    let run = |condition, seen: Option<&[LbProxyTraffic]>| run_with(&quiet, condition, seen);
    let empty = [proxy(one_vm, &[], 0, 0), proxy(other_vm, &[], 0, 0)];
    for condition in [AlertCondition::SdnLbMemberDown, AlertCondition::SdnLbNoMembers] {
        let unseen = run(condition.clone(), None).0;
        let missing = run(condition, Some(&empty)).0;
        assert_eq!((unseen, missing), (None, Some(false)));
        eprintln!("Q-1978 no reply={unseen:?} empty stats={missing:?}");
    }
}
''')
b=newer/'crates/orbivisor-api/tests'
(b/'review_latest.rs').write_text((b/'alerts.rs').read_text()+r'''
#[tokio::test]
async fn incremental_rule_feature_checks() {
    use orbivisor_types::node::{FEATURES, LB_PROXY, LB_TLS, ROUTER_BGP, WIRE_ENCRYPTION, PORT_MIRROR, EVPN_ZONE};
    for (absent, name, peer) in [
        (LB_PROXY,"sdn_lb_server_errors","sdn_lb_member_down"),
        (LB_TLS,"sdn_lb_certificate_expiring","sdn_lb_member_down"),
        (WIRE_ENCRYPTION,"wire_encryption_failed","node_offline"),
        (PORT_MIRROR,"port_mirror_failed","node_offline"),
        (ROUTER_BGP,"router_bgp_down","node_offline"),
        (EVPN_ZONE,"evpn_down","node_offline"),
    ] {
        let rig = Rig::start().await;
        let admin = rig.env.admin().await;
        rig.target("ops", "json").await;
        add_node(&rig.env, "old", NodeStatus {
             online: true,
             features: FEATURES.iter().filter(|f| **f != absent).map(|f| f.to_string()).collect(),
             ..NodeStatus::default()
        }).await;
        let leaf = json!({"kind": name});
        let any = json!({"kind": "any", "of": [leaf.clone(), {"kind":peer}]});
        for (i,cond) in [leaf,any].iter().enumerate() {
            let (status,body) = admin.post("/alert-rules", json!({"name":format!("review{i}"),"spec":{"condition":cond,"severity":"warning","targets":["ops"]}})).await;
            println!("{absent} at {i}: {status:?}, code={}",body["code"]);
            assert_eq!(status,StatusCode::CONFLICT,"{absent} {i}: {body}");
            assert_eq!(body["code"],"cluster_upgrading");
        }
    }
}
''')
web = old/'web/src'
append_file(web/'dashboard/VmUsageWidget.tsx','export { UsageCell, VmCard, HostDisk };')
append_file(web/'vms/detail/HardwareTab.tsx','export { ActualUse };')
(web/'delta.test.tsx').write_text(r'''import { screen, render } from "@testing-library/react";
import { clusterLive } from "@/dashboard/usage";
import { alertRuleTitle, groupAlerts } from "@/dashboard/attentionItems";
import { SDN_DEFAULTS } from "@/alerts/rules";
import { recentRows } from "@/dashboard/recent";
import { subjectName, subjectText } from "@/alerts/alerts";
import { UsageCell, VmCard, HostDisk } from "@/dashboard/VmUsageWidget";
import { ActualUse } from "@/vms/detail/HardwareTab";
import { haCaution } from "@/vms/haList";
import { replicationWarning } from "@/vms/replication";
import { containerReason } from "@/vms/container";
import i18n from "@/i18n";
import { pool, volume, vm } from "@/test/fixtures";
import { renderPage } from "@/test/render";

const t = i18n.getFixedT("ko");
const G = 1024 ** 3;
const disk = { count: 1, provisioned: 2*G, used: 3*G, known: true };
const props = {
  vm: { name: "app", usage: "ok", alloc: {disk_bytes: 2*G, vcpus: 2, memory_mib: 1024}, samples: [{t: 1000,cpu:20,disk_read_bps:1024}] },
  range: "hour", peaks: { io: 1024,net: 0 }, disk
};
it("Q-1961 comparison: table v card v node v hardware", async () => {
  renderPage(<>
    <div data-testid="table"><UsageCell {...props} item="io" now={{io:1024}} /></div>
    <div data-testid="card"><VmCard {...props} /></div>
    <div data-testid="node"><HostDisk host={{ disk: {provisioned:2*G, vmUsed:3*G, total:8*G,used:6*G} }} io={1024}/></div>
    <div data-testid="hardware"><ActualUse volume={{spec:{size_bytes:2*G},status:{allocated_bytes:3*G}}}/></div>
  </>);
  const table = await screen.findByTestId("table");
  expect(table).toHaveTextContent("3 GiB/ 2 GiB");
  expect(table).not.toHaveTextContent("150 %");
  for (const place of ["card","node","hardware"]) expect(screen.getByTestId(place)).toHaveTextContent("150 %");
});
it("Q-1969 SDN title ignores supplied node_metric condition",()=>{
  expect(alertRuleTitle(t,"sdn-lb-no-members","node_metric")).toBe("로드 밸런서에 정상 대상 없음");
  expect(alertRuleTitle(t,"cpu-high","node_metric")).toBe("cpu-high");
});
it("all SDN names have Korean titles, including records",()=>{
  expect(SDN_DEFAULTS).toHaveLength(12);
  for (const {name,kind} of SDN_DEFAULTS) {
    const label=alertRuleTitle(t,name);
    expect(label).toMatch(/[가-힣]/); expect(label).toBe(alertRuleTitle(t,name,kind));
  }
});
import { fillText } from "@/dashboard/ResourcesWidget";
it("Q-1960",()=>{
 expect(t("disk.vmUsedHint",{pct:fillText(t,3*G,2*G)})).toContain("할당의 할당 초과");
});
''')
(newer/'web/src/latest.test.tsx').write_text(r'''import { screen,waitFor } from "@testing-library/react";
import i18n from "@/i18n";
import { NODE, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { VmListPage } from "@/vms/VmListPage";
import { guestMemory } from "@/vms/facts";
import { sampleGraph } from "@/test/topology";
import { filterGraph,impactOf } from "@/topology/model";
import { vipText,healthText,vmText } from "@/topology/parts";
import { SDN_DEFAULTS, takenDefaults } from "@/alerts/rules";
import { parseRule,printRule } from "@/rules/expr";
it("filtered impact",()=>{
 const g=sampleGraph();
 Object.assign(g.vms[1],{node:"node-a",power:"running"});
 g.load_balancers[0].members.push({vm:g.vms[1].id,ip:"10.10.0.3",health:"online"});
 const a=impactOf(g,"node-a"), b=impactOf(filterGraph(g,{query:"10.10.0.2"}),"node-a");
 expect(a.lbs[0]).toMatchObject({before:2,after:0});
 expect(b.lbs[0]).toMatchObject({before:2,after:1});
});
it("legacy response",()=>{
 const lb:any={...sampleGraph().load_balancers[0]}; delete lb.ports;
 expect(()=>vipText(lb)).toThrow(TypeError);
});
it("unassigned IP, unchecked and addresses",()=>{
 const g=sampleGraph(),t:any=(k:string)=>k;
 delete g.floating_ips[0].vm;
 expect(filterGraph(g,{query:"203.0.113.120"}).networks).toHaveLength(0);
 const lb=g.load_balancers[0];lb.members[0].health="unchecked";
 expect(healthText(t,lb)).toBe("topology.path.targets");
 const v=g.vms[0];v.nics.push({network:v.nics[0].network,ips:["10.10.0.4"]});
 expect(vmText(t,v,v.nics[0].network)).toMatch(/10.10.0.2.*10.10.0.4/);
});
it("direct FT list",async()=>{
 for(const lang of ["en","ko"]) delete i18n.getResourceBundle(lang,"translation").ft;
 const base=vm("early","running");mockLists({vm:[vm("early","running",{spec:{...base.spec,ft:{}}})],node:[NODE]});
 renderPage(<VmListPage/>);
 const row=(await screen.findByRole("link",{name:"early"})).closest("tr");
 await waitFor(()=>expect(row).toHaveTextContent("PrimaryNot started"));
 expect(screen.queryByText("Secondary")).toBeNull();
});
it("guest memory guard",()=>{
 const guest:any={state:"answered",info:{metrics:{mem_total:1048576,mem_available:2097152}}};
 expect(guestMemory(vm("up","running"),guest)).toEqual({used:0,total:1});
 expect(guestMemory(vm("off","stopped"),guest)).toBeNull();
 guest.info.metrics.mem_total=0;
 expect(guestMemory(vm("up","running"),guest)).toBeNull();
});
it("sdn defaults",()=>{
 expect(SDN_DEFAULTS).toHaveLength(12);
 expect(takenDefaults(SDN_DEFAULTS,["default-sdn-quorum-lost","sdn-sync-failed"])).toEqual(["default-sdn-quorum-lost","sdn-sync-failed","sdn-quorum-lost"]);
});
it.each([{kind:"wire_encryption_failed"},{kind:"port_mirror_failed"},{kind:"router_bgp_down"},{kind:"sdn_lb_certificate_expiring",days:14},{kind:"sdn_lb_server_errors",percent:5},{kind:"evpn_down"},{kind:"pool_path_down"}])("rule $kind",(c:any)=>{
 const printed=printRule(c,0);
 console.log(c.kind,printed);
 if (!c.kind.startsWith("sdn_lb_")) {expect(()=>parseRule(printed)).toThrow(/unknown condition/);return;}
 expect(parseRule(printed)).toEqual({condition:c,forSecs:0});
});

import { bundleUse } from "@/settings/UpdateBundles";
it("older rollback",()=>{
 const versions=["3.0.0","2.0.0","1.0.0","0.1.0"].map(version=>({id:version,version})) as any;
 const uses=bundleUse(versions,[{version:"3.0.0"}],"1.0.0");
 expect(versions.map((b:any)=>uses.get(b.id))).toEqual(["current","rollback","older",undefined]);
});
''')
```

```bash
(
  cd "$REVIEW_DIR/a4cb899c"
  cargo test --locked -p orbivisor-api --test review_alerts --test review_history -- review_ --nocapture --test-threads=1
  cargo test --locked -p orbivisord --bin orbivisord reverse_lb_q -- --nocapture
  cargo test --locked -p orbivisor-types --lib reverse_lb_q -- --nocapture
  cd web && pnpm install --frozen-lockfile && pnpm exec vitest run --maxWorkers=1 src/delta.test.tsx
)
(
  cd "$REVIEW_DIR/93aabc94"
  cargo test --locked -p orbivisor-api --test review_latest -- incremental_rule_feature_checks --nocapture
  cd web && pnpm install --frozen-lockfile && pnpm exec vitest run --maxWorkers=1 src/latest.test.tsx
)
```
