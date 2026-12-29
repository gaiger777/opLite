# 격리한 모의 시험 재현

기준은 main `dd3d6195`다. 제품 소스와 테스트 환경은 그대로 두고 Git 보관본에만 아래 코드를 적용했다. 기존 시험 수와 별도로 Rust 2건과 Vitest 17건을 집계했다.
시험 통과는 예상한 관찰이 나왔다는 뜻이다. 예상에 결함 증상이 포함된 시험도 있다.

| 대상 | 입력과 대조 | 관찰 및 한계 |
|---|---|---|
| Q-1964 | 통신량을 비롯한 모든 이력 조회에 I/O 오류를 돌려주고 미지원 응답과 비교 | 상세는 400 `lb_member_unreachable`, 목록은 빈 200. 미지원만 있을 때 상세는 409다. |
| Q-1965 | 자동 확장 범위만 실패시키고 정상 통신 열 유지. 웹에는 같은 모양의 응답 주입 | 빈 `autoscale`과 빈 장애 목록. 화면에는 이 기간에 확장·축소가 없었다는 안내가 나온다. API와 화면은 따로 확인했다. |
| Q-1966 | CPU 20% 두 점, 줄임 기준 30%, 멤버 한 대, 메모리 값 없음 | 화면은 10분 뒤 한 대를 줄인다고 표시한다. 서버의 줄임 전제는 코드 대조다. |
| Q-1967 | 기능 목록에서 항목 하나만 뺀 노드를 추가해 단일 조건·`any` 비교 | `lb-metrics`만 빼면 둘 다 409, `sdn-services`만 빼면 409와 201. 후자의 실제 배포 조합은 미확인이다. |
| Q-1968 | 빈 이름 목록에서 웹 후보 수와 미지원 노드를 둔 API의 생성 수를 별도로 확인 | 10개와 8개다. 실제로 생성한 클러스터에서 대화상자를 다시 열지 않았다. |
| Q-1969·1970·1856 | 규칙 이름과 조건 불일치, 서로 다른 두 노드의 같은 로컬 풀 이름과 포트 표기 | 제목·묶음·최근 내역 함수를 따로 호출했다. 실제 알림을 보내지 않았다. |
| Q-1971·1975 | FT 사전이 있는 경우와 사전의 FT 항목을 제거한 첫 화면 비교 | 시작 전 상태와 사본 안내가 함께 나온다. 번역을 불러오기 전에는 영어·한국어의 키가 노출된다. 실제 브라우저의 새 세션에서 확인한 결과는 아니다. |
| Q-1961·LAB-03 | 사용 3 GiB, 할당 2 GiB | 홈 VM 표만 비율을 숨긴다. 좁은 카드·노드 머리 줄·VM 하드웨어 상세는 150%다. |
| Q-1506·D-1414·컨테이너 | 웹 경보 식 왕복, 메모리 표본 간격, KVM·crun 오류 | 두 새 조건은 왕복하고 `pool_path_down`은 실패한다. 대시보드는 중간 빈칸 11개까지 연결한다. 미등록 오류 문구는 원문이 유지된다. |

## 실행 방법

루트에서 다음 명령으로 격리한 보관본을 만든다. 아래 Python 블록은 이 문서에서 직접 읽어 실행한다. Rust와 웹 의존성이 필요하다. 현재 프로젝트의 로컬 설정과 사용자 데이터는 복사하지 않는다.

```bash
review_doc="$PWD/openspec/reviews/dd3d6195/reproduction.md"
work=$(mktemp -d)
git archive dd3d6195 | tar -x -C "$work"
(
  cd "$work" || exit 1
  sed -n '/^```python$/,/^```$/p' "$review_doc" | sed '1d;$d' | python3 - || exit 1
  cargo test --locked -p orbivisor-api --test review_history --test review_alerts -- review_ --test-threads=1 || exit 1
  cd web || exit 1
  pnpm install --frozen-lockfile && pnpm exec vitest run --maxWorkers=1 src/lb/monitor/Review.test.tsx src/dashboard/delta.test.tsx src/dashboard/ft-direct.test.tsx
)
```

## 시험 코드

기존 통합 시험의 초기화 코드를 재사용한다. 화면 요소 네 개에 대해서는 시험용 복사본에서만 내보내기를 추가한다.

```python
from pathlib import Path

api = Path("crates/orbivisor-api/tests")
web = Path("web/src")
assert (api / "lb_autoscale.rs").is_file() and (web / "lb/monitor").is_dir()
assert not Path(".git").exists(), "Use a disposable git archive"

def create(path, body):
    with path.open("x") as f:
        f.write(body)

needle = "        let column = match &q.scope {"
src = (api / "lb_autoscale.rs").read_text()
assert src.count(needle) == 1
src = src.replace(needle, """        if let Some(why) = failure_scope(q) {
            return Err(why);
        }
""" + needle)
create(api / "review_history.rs", src + r'''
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
''')
create(api / "review_alerts.rs", (api / "alerts.rs").read_text() + r'''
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
            assert_eq!(body["created"].as_array().unwrap().len(), 8);
            assert_eq!(body["existing"], json!([]));
        }
    }
}
''')
with (web / "dashboard/VmUsageWidget.tsx").open("a") as f:
    f.write("\nexport { UsageCell, VmCard, HostDisk };\n")
with (web / "vms/detail/HardwareTab.tsx").open("a") as f:
    f.write("\nexport { ActualUse };\n")
create(web / "lb/monitor/Review.test.tsx", r'''import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { LoadBalancersPage } from "@/lb/LoadBalancersPage";
import type { LbMetrics } from "@/lb/monitor/monitor";
import { expectNoAxeViolations } from "@/test/axe";
import { lbView } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const LB = lbView("web-lb", {
  network: "t1",
  vip: "10.10.0.50",
  listeners: [{ protocol: "tcp", port: 80 }],
  autoscale: {
    enabled: true,
    source: "s",
    max_clones: 3,
    scale_out: { cpu_percent: 80, minutes: 5 },
    scale_in: { percent: 30, minutes: 10 },
  },
});
const cf = (...avg: number[]) => ({ avg, max: avg });
const METRICS: LbMetrics = {
  tier: "min1",
  step_ms: 60_000,
  start: 0,
  columns: { lb_new: { avg: [1, 3] }, lb_open: { avg: [2, 2] }, lb_in: { avg: [0, 0] } },
  autoscale: { lb_members: cf(1, 2), lb_cpu: cf(90, 95), lb_scale_out: cf(0, 1) },
  members: [
    {
      listener: "tcp/80",
      vm: "v",
      vm_name: "web",
      ip: "10.10.0.2",
      port: 8080,
      new: 3,
      open: 2,
      bytes_in: 1024,
      bytes_out: 2048,
    },
    { listener: "tcp/80", port: 8080, new: 1, open: 0, bytes_in: 0, bytes_out: 0 },
  ],
  unreachable: ["n2"],
  unsupported: [],
};

import { SDN_DEFAULTS,takenDefaults } from "@/alerts/rules";
import { parse, printRule } from "@/rules/expr";
it("Q-1965", async () => {
  const user = userEvent.setup();
  mockLists({});
  server.use(
    http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 1, items: [LB] })),
    http.get(apiUrl("/load-balancers/:key/metrics"), () => HttpResponse.json({...METRICS,unreachable:[],autoscale:{}})),
    http.get(apiUrl("/metrics/load-balancers"), () =>
      HttpResponse.json({ start: 0, step_ms: 60_000, items: { [LB.id]: [1, 3] } }),
    ),
  );
  const { container } = renderPage(<LoadBalancersPage />);
  await screen.findByRole("img", { name: /New connections per second of web-lb/ });
  await user.click(screen.getByRole("button", { name: "Open load balancer web-lb" }));
  await user.click(await screen.findByRole("tab", { name: "Monitor" }));


  expect(await screen.findByText(/Nothing was scaled out or in/)).toBeInTheDocument();
  expect(screen.queryByText(/did not answer is missing/)).toBeNull();
});
it("Q-1966", async () => {
  const user = userEvent.setup();
  mockLists({});
  server.use(
    http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 1, items: [LB] })),
    http.get(apiUrl("/load-balancers/:key/metrics"), () => HttpResponse.json({...METRICS,unreachable:[],autoscale:{lb_members:cf(1,1),lb_cpu:cf(20,20)}})),
    http.get(apiUrl("/metrics/load-balancers"), () =>
      HttpResponse.json({ start: 0, step_ms: 60_000, items: { [LB.id]: [1, 3] } }),
    ),
  );
  const { container } = renderPage(<LoadBalancersPage />);
  await screen.findByRole("img", { name: /New connections per second of web-lb/ });
  await user.click(screen.getByRole("button", { name: "Open load balancer web-lb" }));
  await user.click(await screen.findByRole("tab", { name: "Monitor" }));


  expect(await screen.findByText(/Idle for 2 min. After 10 min, one VM is removed./)).toBeInTheDocument();
  expect(screen.queryByText(/did not answer is missing/)).toBeNull();
});
it("Q-1968", () => {
 const taken = takenDefaults(SDN_DEFAULTS,[]);
 expect(SDN_DEFAULTS.filter(r=>!taken.includes(r.name))).toHaveLength(10);
});
it("Q-1506", () => {
 for(const kind of ["sdn_lb_no_members","sdn_lb_autoscale_max"]) {
  expect(parse(printRule({kind} as any,0))).toEqual({kind});
 }
 expect(()=>parse(printRule({kind:"pool_path_down"} as any,0))).toThrow(/unknown condition/);
});
''')
create(web / "dashboard/delta.test.tsx", r'''import { screen, render } from "@testing-library/react";
import { clusterLive } from "@/dashboard/usage";
import { alertRuleTitle, groupAlerts } from "@/dashboard/attentionItems";
import { SDN_DEFAULTS } from "@/alerts/rules";
import { recentRows } from "@/dashboard/recent";
import { subjectName, subjectText } from "@/alerts/alerts";
import { UsageCell, VmCard, HostDisk } from "@/dashboard/VmUsageWidget";
import { ActualUse } from "@/vms/detail/HardwareTab";
import { FtNode } from "@/vms/ft/FtNode";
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
const sample = (at,x)=>({t:5000*at, mem_total_mib:100, mem_used_mib:x, cpu:x,disk_read_bps:x,net_tx_bps:x});
const live = (b)=>clusterLive({a:Array.from({length:21},(_,i)=>sample(i,10)),b},["a","b"], {a:1,b:1});
it("12 steps joins 11 missing samples and uses all values",()=>{
  const raw=live([sample(0,20),sample(12,30),sample(20,30)]);
  for(const i of [1,5,11]) expect([raw.memTotal[i],raw.memUsed[i],raw.cpu[i],raw.read[i],raw.tx[i]]).toEqual([200,30,15,30,30]);
  expect(raw.memUsed[12]).toBe(40);
});
it("13 steps leaves 12 missing samples except one-step fallback",()=>{
  const raw=live([sample(0,20),sample(13,30),sample(20,30)]);
  expect([1,2,12,13].map(i=>raw.memTotal[i])).toEqual([200,100,100,200]);
});
it("a node that hasn't returned is not bridged",()=>{
  const raw=live([sample(0,20)]);
  expect(raw.memTotal.slice(0,4)).toEqual([200,200,100,100]);
  expect(raw.lagging).toEqual(["b"]);
});
it("Q-1969 SDN title ignores supplied node_metric condition",()=>{
  expect(alertRuleTitle(t,"sdn-lb-no-members","node_metric")).toBe("부하 분산기에 살아 있는 대상 없음");
  expect(alertRuleTitle(t,"cpu-high","node_metric")).toBe("cpu-high");
});
it("all SDN names have Korean titles, including records",()=>{
  expect(SDN_DEFAULTS).toHaveLength(10);
  for (const {name,kind} of SDN_DEFAULTS) {
    const label=alertRuleTitle(t,name);
    expect(label).toMatch(/[가-힣]/); expect(label).toBe(alertRuleTitle(t,name,kind));
  }
});
const subjects=["n1","n2"].map(node=>({id:"p",kind:"pool",name:"local",node}));
const active=subjects.map((subject,i)=>({rule:"r",rule_name:"pool-full",condition:"pool_usage",since:100+i,state:"firing",subject,severity:"critical"}));
it("Q-1970 pool names in same alert group lose node",()=>{
  expect(groupAlerts(active)[0].map(a=>subjectName(a.subject))).toEqual(["local","local"]);
  expect(subjects.map(subjectText)).toEqual(["pool/local@n1","pool/local@n2"]);
  expect(subjectName({kind:"node",name:"n1",port:"eth0"})).toBe("n1/eth0");
});
it("Q-1856 same-name pool records merge while one remains active",()=>{
  const records=[100,101].map(at=>({at,subject:"local",rule:"pool-full",state:"firing"}));
  records.push({at:102,subject:"local",rule:"pool-full",state:"resolved"});
  const result=recentRows({tasks:[],records,active:[active[1]],now:200});
  expect(result.map(r=>[r.at,r.recovered])).toEqual([[101,false],[100,true]]);
  const both=recentRows({tasks:[],records:records.slice(0,2),active,now:200});
  expect(both.map(r=>[r.at,r.recovered])).toEqual([[100,false]]);
});
const base=vm("app","running");
const pair={...base, spec:{...base.spec,ha:true,ft:{},disks:[{volume:"root",bus:"virtio-blk"}]},status:{...base.status,ft:undefined}};
it("Q-1971 no FT status but tooltip promises a copy",()=>{
  const {container}=render(<FtNode vm={pair} nodeName={v=>v}/>);
  expect(container).toHaveTextContent("Not started");
  expect(container.querySelector("[title]").title).toMatch(/with a copy on a second node/);
  const vols=[volume("root","local")], pools=[pool("local")];
  expect(haCaution(pair,vols,pools)).toBeNull();
  expect(replicationWarning(pair,vols,pools)).toBeNull();
});
it("container reason localizes KVM and leaves crun timeout alone",()=>{
  expect(containerReason(t,"this node has no hardware virtualization (KVM)")).toMatch(/중첩 가상화/);
  expect(containerReason(t,"crun did not answer in time")).toBe("crun did not answer in time");
});
it("Q-1856 a port yields two rows with distinct tones",()=>{
  const a={...active[0],subject:{kind:"node",name:"n1",port:"eth0"},rule_name:"link-down",condition:"node_link_down"};
  const records=[{at:110,subject:"n1/eth0",rule:"link-down",state:"firing"}];
  const result=recentRows({tasks:[],records,active:[a],now:200});
  expect(result.map(r=>[r.at,r.tone])).toEqual([[110,"warning"],[100,"danger"]]);
});
''')
create(web / "dashboard/ft-direct.test.tsx", r'''import { screen, waitFor } from "@testing-library/react";
import i18n from "@/i18n";
import { NODE, vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { VmListPage } from "@/vms/VmListPage";
import { loadFtStrings } from "@/vms/ft/strings";

it.each(["en","ko"])("Q-1975 list before and after FT language load: %s", async lang => {
  await i18n.changeLanguage(lang);
  for(const id of ["ko","en"]) delete i18n.getResourceBundle(id,"translation").ft;
  expect(i18n.exists("ft.title")).toBe(false);
  const member=(name,state)=>{
    const b=vm(name,"running");
    return {...b,spec:{...b.spec,ft:{}},status:{...b.status,ft:state && {epoch:1,primary:NODE.id,secondary:"n-b",state:{kind:state}}}};
  };
  const show=()=>{
    mockLists({vm:[member("pair","protected"),member("paused","paused"),member("unstarted",undefined)],node:[NODE,{...NODE,id:"n-b",name:"node-b"}]});
    return renderPage(<VmListPage />);
  };
  let view=show();
  await screen.findByRole("link",{name:"pair"});
  await waitFor(()=>expect(screen.getByText("ft.listSecondary")).toHaveAttribute("title","ft.listTitle"));
  expect(screen.getByText("ft.state.paused")).toHaveAttribute("title","ft.listTitle");
  expect(screen.getByText("ft.state.none")).toHaveAttribute("title","ft.listTitle");
  view.unmount();
  await loadFtStrings();
  expect(i18n.exists("ft.title")).toBe(true);
  view=show();
  await waitFor(()=>expect(screen.getByText(lang==="en" ? "Copy on node-b" : "보조 node-b")).toBeInTheDocument());
  expect(screen.getByText(lang==="en" ? "Not started" : "시작 전")).toHaveAttribute("title",expect.stringMatching(/with a copy|사본이 있습니다/));
  view.unmount();
});
''')
```
