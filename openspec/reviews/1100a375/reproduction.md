# 1100a375 재현 기록

[검토 보고서](../../revision-1100a375.md) · [후보별 상태](issues.tsv) · [실행 결과](tests.tsv)

시험의 단언은 관찰한 현상이 발생하는지 확인한다. 단언이 통과해도 결함이 해결됐다는 의미는 아니다. 제품 파일은 `1100a375`를 별도 디렉터리에 풀어 사용했다. 실제 사용자·브라우저 프로필·운영 클러스터는 사용하지 않았다.

| 항목 | 입력과 대조군 | 결과 및 경계 |
|---|---|---|
| Q-2042 | 운영자 설정 편집 중 조회 캐시의 7을 8로 교체 | 새 리비전과 예전 초안이 함께 전송됐다. 캐시 변경을 직접 모의했고 실제 두 관리자의 저장은 시험하지 않았다. |
| Q-2043 | 조회자에 `future-tab`과 `network`를 설정하고 운영자만 수정 | 웹이 모르는 id가 요청에서 빠졌다. 실제 저장 전까지 확인했다. |
| Q-2040 | 조회자에게 네트워크 메뉴만 숨김 | 사이드바에서 사라지지만 접근 가능한 매뉴얼의 단원과 경로는 남았다. 옛 읽음 순번은 폐지됐다. |
| Q-2044 | `Storage.setItem`이 예외를 던지는 동안 두 차례 전환 | CSS는 꺼짐이고 훅의 표시 값은 켜짐이었다. 두 번째 전환으로 복구되지 않았다. |
| Q-2045 | `/a/web`만 유지하고 `/b/web` 또는 `/b/api`를 생략 | 같은 이름에서만 가지치기 선택이 사라졌다. 실제 삭제 요청은 없다. |
| Q-2046 | VM과 네트워크에 각각 `/prod`를 둔 문서 배열 | 선택 키와 저장 함수 모두 확인했다. Download 1에서 두 문서가 전달됐다. 두 번째 이름을 other로 바꾸면 한 문서만 전달됐다. 종류별 폴더가 이미 있는 경우이고 실제 디스크에는 쓰지 않았다. |
| Q-2049~2051 | 빈 참조, 점이 있는 헤더, 안전한 정수 범위를 넘긴 문자열 | 웹 읽개와 CLI의 입력 처리 차이를 대조했다. CLI는 로컬 HTTP 수신기에서 계획 본문만 검사했다. |
| Q-1692 | 사용자 레이블 `note_bytes: example` | CLI가 크기로 읽고 요청 전에 중단했다. |
| Q-2052 | 5초 간격 세 시점에 a만 두 차례, a와 b가 함께 한 차례 응답 | 메모리 4,000÷3과 2,000 MiB, CPU 15%와 25%가 각각 계산됐다. 표의 합산식을 함수 결과에 적용했고 화면 픽셀은 측정하지 않았다. |
| Q-2053 | 마지막 칸의 시작 시각에서 60초 뒤 | 머리의 현재 값은 —로 바뀌지만 표에는 8 GiB와 16 GiB가 남았다. |
| Q-2054 | 휴대폰 미디어 쿼리를 켜고 끈 뒤 같은 VM에서 m 입력 | 두 경우 모두 설명 문구에 m이 있고 넓은 화면에서만 이동 상태가 됐다. 실제 마이그레이션은 하지 않았다. |
| 릴리스 노트 | 같은 판의 파일·내장 글 중복과 0.1.60에서 0.1.58로 되돌리기 | 파일의 글을 우선하고 0.1.60과 0.1.59가 표시 대상이었다. |

## 재실행 준비

저장소 루트에서 별도 사본을 만든다. 아래 시험 코드는 그 사본의 지정한 위치에만 추가한다. Rust와 웹 패키지의 잠금 파일은 그대로 사용한다. 오프라인 실행에는 의존성 캐시가 필요하다.

```sh
D=$(mktemp -d)
export D CARGO_TARGET_DIR="$D/target" CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0
mkdir "$D/src"
git archive 1100a375 | tar -xf - -C "$D/src"
cd "$D/src"
(cd web && pnpm install --offline --frozen-lockfile)
cargo build --locked --offline -p orbivisorctl --bin orbivisorctl
```

## 웹 모의 시험

다음 9개 파일을 준비하고 `web` 디렉터리에서 실행한다. 키·판 비교와 내보내기 대화상자 시험은 새 파일에 넣고 나머지는 기존에 정의된 시험 도우미를 사용한다.

```sh
node node_modules/vitest/vitest.mjs run --maxWorkers=1 --testTimeout=45000 \
  src/roleMenus/RoleMenusPage.test.tsx src/lib/guides.test.tsx \
  src/declarative/ApplyYamlDialog.test.tsx src/declarative/keys.test.ts \
  src/declarative/readYaml.test.ts src/dashboard/usage.test.ts src/dashboard/ClusterDashboard.test.tsx src/clusterMap/ClusterMapDrag.test.tsx src/declarative/ExportDelta.test.tsx -t 'delta '
```

### `web/src/roleMenus/RoleMenusPage.test.tsx` 끝에 추가

```tsx
// Characterization probes appended to RoleMenusPage.test.tsx in an isolated copy.
// These assert the current requests and visible content, including possible defects.
import { act } from "react";
import { SETTINGS_KEY, useSettings } from "@/api/live";
import { closeManual, ManualButton, ManualHost } from "@/guide/manualEntry";

it("delta drops an unknown but well-formed menu id on a change to another role", async () => {
  const sent = mockSettings({ viewer: ["future-tab", "network"] });
  const user = userEvent.setup();
  const { queryClient } = renderPage(<RoleMenusPage />, { path: "/settings/menus" });
  const box = await screen.findByRole("checkbox", { name: "Show Networking to Viewer" });
  await waitFor(() => expect(box).toBeEnabled());
  expect(box).not.toBeChecked();
  expect(queryClient.getQueryData(SETTINGS_KEY)).toMatchObject({
    revision: 7, spec: { hidden_menus: { viewer: ["future-tab", "network"] } },
  });
  expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();
  await user.click(screen.getByRole("checkbox", { name: "Show Settings to Operator" }));
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toEqual([
    { hidden_menus: { admin: [], operator: ["settings"], viewer: ["network"], auditor: [] } },
  ]));
  await waitFor(() => expect(queryClient.getQueryData(SETTINGS_KEY)).toMatchObject({
    revision: 8, spec: { hidden_menus: { viewer: ["network"] } },
  }));
});

it("delta sends a stale full draft with the newer settings revision after a cache update", async () => {
  mockSettings({ viewer: ["network"] });
  const user = userEvent.setup();
  const writes: unknown[] = [];
  const updated = {
    id: "s1", name: "cluster", revision: 8, labels: {}, status: {},
    spec: { updates: { channel: "stable" }, hidden_menus: { viewer: ["alerts", "network"] } },
  };
  server.use(http.patch(apiUrl("/settings"), async ({ request }) => {
    const ifMatch = request.headers.get("If-Match");
    const body = (await request.json()) as { hidden_menus: object };
    writes.push({ ifMatch, body });
    if (ifMatch !== "8") return HttpResponse.json({ code: "revision_mismatch", message: "stale" }, { status: 412 });
    return HttpResponse.json({ ...updated, revision: 9, spec: { ...updated.spec, ...body } });
  }));
  function RevisionProbe() {
    return <span>cache revision {useSettings().data?.revision}</span>;
  }
  const { queryClient } = renderPage(<><RoleMenusPage /><RevisionProbe /></>, { path: "/settings/menus" });
  await screen.findByText("cache revision 7");
  const operator = screen.getByRole("checkbox", { name: "Show Settings to Operator" });
  await user.click(operator);
  expect(operator).not.toBeChecked();
  expect(screen.getByRole("button", { name: "Save" })).toBeEnabled();
  // Emulate LiveProvider's newer settings put, without a real watch or a second browser.
  act(() => { queryClient.setQueryData(SETTINGS_KEY, updated); });
  await screen.findByText("cache revision 8");
  expect(queryClient.getQueryData(SETTINGS_KEY)).toMatchObject({
    spec: { hidden_menus: { viewer: ["alerts", "network"] } },
  });
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(writes).toEqual([{
    ifMatch: "8",
    body: { hidden_menus: { admin: [], operator: ["settings"], viewer: ["network"], auditor: [] } },
  }]));
  await waitFor(() => expect(queryClient.getQueryData(SETTINGS_KEY)).toMatchObject({
    revision: 9, spec: { hidden_menus: { viewer: ["network"] } },
  }));
});

it("delta Q-2040 omits Networking in the viewer sidebar but keeps its manual unit", async () => {
  mockSettings({ viewer: ["network"] });
  const user = userEvent.setup();
  try {
    const { queryClient } = renderPage(<><NavTree /><ManualButton /><ManualHost /></>, {
      path: "/networks", as: { ...ADMIN, role: "viewer" },
    });
    expect(await screen.findByRole("link", { name: "Storage" })).toBeVisible();
    await waitFor(() => {
      expect(queryClient.getQueryData(SETTINGS_KEY)).toMatchObject({
        spec: { hidden_menus: { viewer: ["network"] } },
      });
      expect(screen.queryByRole("link", { name: "Networking" })).toBeNull();
    });
    await user.click(screen.getByRole("button", { name: "Help" }));
    const dialog = await screen.findByRole("dialog", { name: "Help" });
    const lesson = await within(dialog).findByRole("article", { name: "Networks" });
    const toc = within(dialog).getByRole("navigation", { name: "Contents" });
    expect(within(toc).getByRole("button", { name: "Networks" })).toHaveAttribute("aria-current", "true");
    expect(within(toc).queryByRole("button", { name: "AI assistant" })).toBeNull();
    expect(within(lesson).getByRole("link", { name: "Open this page" })).toHaveAttribute("href", "/networks");
  } finally {
    act(closeManual);
  }
});
```

### `web/src/declarative/ExportDelta.test.tsx` 새 파일

```tsx
import {screen, within, waitFor} from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {http, HttpResponse} from "msw";
import {vi} from "vitest";
import * as api from "@/declarative/api";
import {ExportLiveDialog} from "@/declarative/ExportLiveDialog";
import {toYaml} from "@/declarative/toYaml";
import {mockLists, renderPage} from "@/test/render";
import {apiUrl, server} from "@/test/server";

it.each(["prod","other"])("delta export two trees with second name %s", async (other)=>{
  const docs = ["vm","network"].map((kind,i)=>({kind:"Folder", metadata:{name:i ? other:"prod"},spec:{kind}}));
  mockLists({});
  server.use(http.get(apiUrl("/manifests"),()=>HttpResponse.json({revision:9,documents:docs})));
  const saved = vi.spyOn(api,"saveText").mockImplementation(()=>{});
  const user = userEvent.setup();
  try {
    renderPage(<ExportLiveDialog onClose={()=>{}}/>,{path:"/apply-sets"});
    const items=await screen.findAllByRole("listitem");
    const first=items.find(i=>i.textContent?.includes("prod"))!;
    await user.click(within(first).getByRole("checkbox"));
    await user.click(await screen.findByRole("button",{name:"Download 1"}));
    const expected=other==="prod"?docs:docs.slice(0,1);
    await waitFor(()=>expect(saved).toHaveBeenCalledWith("orbivisor.yaml",toYaml(expected)));
    expect(saved.mock.calls[0]![1].match(/prod/g)).toHaveLength(expected.length);
  } finally {saved.mockRestore();}
});
```

### `web/src/clusterMap/ClusterMapDrag.test.tsx` 끝에 추가

```tsx
it.each([true,false])("delta dashboard keyboard migration phone=%s",async(phone)=>{
  const real=window.matchMedia;
  window.matchMedia=(q:string)=>({...real(q),matches:phone && q.includes("max-width: 767px")}) as MediaQueryList;
  try{
    world({home:true});
    const map=await picture();
    const n1=within(map).getByRole("button",{name:/^Node n1,/});
    expect(document.body.textContent).toContain("m on a VM: migrate it.");
    n1.focus();
    fireEvent.keyDown(n1,{key:"]"});
    fireEvent.keyDown(n1,{key:"ArrowRight"});
    await screen.findByText(/^VM web, /);
    fireEvent.keyDown(n1,{key:"m"});
    expect(document.documentElement.hasAttribute("data-dnd-held")).toBe(!phone);
    if(!phone) {
      expect(live()).toHaveTextContent("Moving web.");
      fireEvent.keyDown(n1,{key:"Escape"});
    }
  } finally {window.matchMedia=real;}
});
```

### `web/src/dashboard/ClusterDashboard.test.tsx` 끝에 추가

```tsx
it("delta expired chart readings and node table",async()=>{
  const clock=vi.spyOn(Date,"now").mockReturnValue(1_800_000_075_000);
  try {
    mockLists({node:[NODE],vm:[vm("web","running")]});
    server.use(cluster(),http.get(apiUrl("/capacity"),()=>HttpResponse.json(CAPACITY)),liveNodes());
    renderPage(<DashboardPage/>);
    const opener=await screen.findByRole("button",{name:"Memory, open the large chart"},{timeout:7000});
    await userEvent.click(opener);
    const dialog=await screen.findByRole("dialog",{name:"Cluster Memory"},{timeout:5000});
    const parts=await within(dialog).findByRole("table",{name:"Now by node"},{timeout:5000});
    expect(within(parts).getByRole("row",{name:/^Cluster/})).toHaveTextContent("Cluster8 GiB16 GiB");
    const stats=within(dialog).getAllByText(i18n.t("metrics.now"));
    expect(stats.length).toBeGreaterThan(0);
    for(const stat of stats) expect(stat).toHaveTextContent("—");
  } finally {clock.mockRestore();}
});
```

### `web/src/lib/guides.test.tsx` 끝에 추가

```tsx
it("delta guides switch when browser storage rejects writes", () => {
  const failWrite = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("blocked"); });
  try {
    render(<Probe />);
    fireEvent.click(screen.getByRole("button",{ name: "on" }));
    expect(document.documentElement.dataset.guides).toBe("off");
    expect(screen.queryByRole("button", {name: "off"})).toBeNull();
    fireEvent.click(screen.getByRole("button", {name: "on"}));
    expect(document.documentElement.dataset.guides).toBe("off");
  } finally { failWrite.mockRestore(); }
});
```

### `web/src/declarative/ApplyYamlDialog.test.tsx` 끝에 추가

```tsx
it.each([
  { omittedName: "web", pruneVisible: false },
  { omittedName: "api", pruneVisible: true },
])("delta omitting /b/$omittedName while keeping /a/web shows prune=$pruneVisible", async ({ omittedName, pruneVisible }) => {
  const { planned, applied } = mockApply(plan({
    summary: { create: 0, update: 0, delete: 0, unchanged: 1, blocked: 0 },
    steps: [{ n: 1, kind: "Folder", name: "web", action: "unchanged" }],
  }));
  const set = applySet("folders", {
    objects: [
      {
        id: "019a0f3c-0000-7000-8073-000000000031", kind: "folder", name: "web", revision: 70,
        declared: { metadata: { folder: "/a" }, spec: { kind: "workspace" } },
      },
      {
        id: "019a0f3c-0000-7000-8073-000000000032", kind: "folder", name: omittedName, revision: 71,
        declared: { metadata: { folder: "/b" }, spec: { kind: "workspace" } },
      },
    ],
  });
  const user = userEvent.setup();
  renderPage(<ApplyYamlDialog set={set} onClose={() => {}} />, { path: "/apply-sets" });
  const dialog = await screen.findByRole("dialog", { name: "folders: edit YAML" });
  const yaml = (editor(dialog) as HTMLTextAreaElement).value;
  expect(yaml).toContain("folder: /a");
  expect(yaml).toContain("folder: /b");
  const first = yaml.slice(0, yaml.indexOf("---", 4));
  fireEvent.change(editor(dialog), { target: { value: first } });
  await user.click(button(dialog, "Next: review changes"));
  await waitFor(() => expect(button(dialog, "Apply")).toBeEnabled());
  expect(planned).toHaveLength(1);
  expect(planned[0]).toMatchObject({
    apply_set: "folders",
    documents: [{ kind: "Folder", metadata: { folder: "/a", name: "web" } }],
  });
  expect(planned[0]!.documents).toHaveLength(1);
  expect(planned[0]).not.toHaveProperty("prune");
  const prune = within(dialog).queryByRole("checkbox", { name: /Delete 1 resource that is not in the YAML/ });
  expect(Boolean(prune)).toBe(pruneVisible);
  expect(applied).toEqual([]);
});
```

### `web/src/declarative/keys.test.ts` 새 파일

```ts
import { expect, it } from 'vitest'
import { docKey } from '@/declarative/documents'
import { parseNotes, mergeNotes, between } from '@/releases/notes'
it('delta folder key cross tree',()=>{
  const docs = ['vm','network'].map(kind => ({kind:'Folder',metadata:{name:'prod'},spec:{kind}}))
  const chosen = new Set([docKey(docs[0])])
  expect(chosen.size).toBe(1)
  expect(docs.filter(d=>chosen.has(docKey(d)))).toHaveLength(2)
})
it('delta notes priority and rollback span',()=>{
 const notes=(n:number,src:string)=>parseNotes('# Orbivisor 0.1.'+n+' — 2026-12-31\n'+src+'\n## 추가\n- **예시**: 본문','ko')
 const all=mergeNotes(notes(60,'파일'), notes(60,'내장'),notes(59,'중간'),notes(58,'이전'))
 expect(all[0].summary).toBe('파일')
 expect(between(all,'0.1.60','0.1.58').map(n=>n.version)).toEqual(['0.1.60','0.1.59'])
})
```

### `web/src/declarative/readYaml.test.ts` 끝에 추가

```ts
it("delta an empty secretFrom asks for manual input without a source name", () => {
  const yaml = "kind: Vm\nmetadata: {name: app}\nspec: {cloud_init: {password: {secretFrom: {}}}}\n";
  expect(readYaml(yaml).asks).toMatchObject([{ kind: "Vm", name: "app", path: "spec.cloud_init.password", from: "" }]);
});
it("delta a dotted header and a single-word header use different path matching", () => {
  const yaml = (header: string) =>
    `kind: NotificationTarget\nmetadata: {name: hook}\nspec: {target: {kind: webhook, headers: {${header}: {secretFrom: {env: EXAMPLE}}}}}\n`;
  expect(readYaml(yaml("X-Key")).asks).toHaveLength(1);
  expect(problem(yaml("X.Dot")).code).toBe("secretPlace");
});
it("delta size strings stop at the browser safe integer limit", () => {
  const yaml = (size: string) =>
    `kind: Volume\nmetadata: {name: data}\nspec: {size_bytes: "${size}"}\n`;
  expect(readYaml(yaml("9007199254740991")).documents[0]).toMatchObject({ spec: { size_bytes: 9007199254740991 } });
  expect(problem(yaml("9007199254740992")).code).toBe("size");
});
```

### `web/src/dashboard/usage.test.ts` 336행 뒤의 같은 describe 안에 추가

```ts
  it("delta joining node changes the last bucket's chart and per-node totals differently", () => {
    const data = {
      series: { a: [s(0, 0, 10), s(1, 0, 10), s(2, 0, 10)], b: [s(2, 0, 30)] },
      answered: ["a", "b"],
    };
    const chart = liveSeries(smoothLive(clusterLive(data.series, data.answered, cpus))).columns;
    const pa = livePart(data, cpus, "a");
    const pb = livePart(data, cpus, "b");
    const tableMemory = pa.mem_used!.avg.at(-1)! + pb.mem_used!.avg.at(-1)!;
    const tableCpu = (pa.cpu!.avg.at(-1)! * cpus.a + pb.cpu!.avg.at(-1)! * cpus.b) / (cpus.a + cpus.b);
    expect(chart.mem_used!.avg.at(-1)).toBeCloseTo(4000 / 3);
    expect(chart.cpu!.avg.at(-1)).toBeCloseTo(15);
    expect(tableMemory).toBeCloseTo(2000);
    expect(tableCpu).toBeCloseTo(25);
  });
```

## CLI 입력 대조

다음을 `$D/compare.py`로 저장하고 `python3 "$D/compare.py"`를 실행한다. 수신기는 임의의 로컬 포트만 열고 본문을 받은 두 요청에 의도적으로 400을 반환한다. 빈 참조와 레이블 오류는 요청 전 중단된다. 외부 주소로 계획을 보내지 않는다.

```python
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path
import json,os,subprocess,threading
d=Path(os.environ['D']); data=[]
class Handler(BaseHTTPRequestHandler):
 def do_POST(self):
  assert self.path.endswith('/apply?dry_run=true')
  data.append(json.loads(self.rfile.read(int(self.headers['content-length'])))['documents'][0])
  self.send_response(400)
  self.end_headers()
  self.wfile.write(b'{"code":"stop","message":"mock-end"}')
server=HTTPServer(('127.0.0.1',0),Handler)
threading.Thread(target=server.serve_forever,daemon=True).start()
c=d/'cfg.json';c.write_text(json.dumps({'server':'http://127.0.0.1:'+str(server.server_port),'token':'opl_mock_example'}));c.chmod(0o600)
for name,doc in [
('empty','kind: Vm\nmetadata: {name: app}\nspec: {cloud_init: {password: {secretFrom: {}}}}'),
('header','kind: NotificationTarget\nmetadata: {name: hook}\nspec: {target: {kind: webhook, headers: {X.Dot: {secretFrom: {env: EXAMPLE}}}}}'),
('size','kind: Volume\nmetadata: {name: data}\nspec: {size_bytes: "9007199254740992"}'),
('label','kind: Vm\nmetadata: {name: app, labels: {note_bytes: "example"}}\nspec: {}')]:
 data.clear()
 q=subprocess.run([d/'target/debug/orbivisorctl','--config',c,'plan','-f','-'],input=doc+'\n',text=True,capture_output=True,env={'HOME':str(d),'PATH':os.getenv('PATH'),'EXAMPLE':'sample'})
 print(name,data,q.stderr[:166])
 if name=='empty':assert not data and 'needs env or file' in q.stderr
 if name=='header':assert data[0]['spec']['target']['headers']['X.Dot']=='sample'
 if name=='size':assert data[0]['spec']['size_bytes']==9007199254740992
 if name=='label':assert not data and 'example' in q.stderr
server.shutdown()
```

## Q-2047과 Q-2048의 API 시험

`crates/orbivisor-api/tests/declarative.rs`를 같은 폴더의 `delta1100.rs`로 복사한 뒤 다음을 끝에 붙인다. `cargo test --locked --offline -p orbivisor-api -p orbivisor-types -p orbivisorctl --test delta1100 -- delta_ --nocapture --test-threads=1`로 실행한다.

- Q-2047은 임시 디렉터리 풀 두 개에서 관리 레이블이 저장된 사실과 최소 내보내기에서 빠진 사실을 함께 확인한다. 웹에서 선택 제한이 실제로 풀리는 전 과정은 실행하지 않았다.
- Q-2048은 시험 환경의 기능 목록에서 `role-menus`를 제외한다. 변경 1건을 계획한 뒤 적용 작업은 실패하고 실패의 원인은 `cluster_upgrading`이다. 같은 설정을 직접 쓰면 409 `cluster_upgrading`이다. 서로 다른 배포판을 설치한 실제 장비를 사용하지 않았다.

```rust
#[tokio::test]
async fn delta_menu_plan() {
    let (env,admin) = start().await;
    let (code, _)=admin.patch("/settings",json!({"hidden_menus":{"operator":["storage"]}}),None).await;
    assert_eq!(code,StatusCode::OK);
    env.without_feature("role-menus").await;
    let body=json!({"documents":[doc("Settings","cluster",json!({"hidden_menus":{"viewer":["network"]}}))]});
    let plan=dry_run(&admin,body.clone()).await;
    println!("plan summary={}",plan["summary"]);
    assert_eq!(summary(&plan),[0,1,0,0,0],"{plan}");
    let task=apply(&admin,body).await;
    println!("outcome={}",task["status"]);
    assert_eq!(task["status"]["state"],"failed","{task}");
    let (sc,why)=admin.patch("/settings",json!({"hidden_menus":{"viewer":["network"]}}),None).await;
    assert_eq!(sc,StatusCode::CONFLICT);
    assert_eq!(why["code"],"cluster_upgrading");
}
#[tokio::test]
async fn delta_owner_export() {
    use orbivisor_types::storage::StoragePoolSpec;
    use orbivisor_types::manifest::{APPLY_SET_LABEL,MANAGED_BY_LABEL};
    let (env,admin)=start().await;
    for (name,marker,label,value) in [("infra","apply_set",APPLY_SET_LABEL,"team"),("fast","manager",MANAGED_BY_LABEL,"terraform")] {
        let dir=env.dir.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let body=json!({"documents":[doc("StoragePool",name,json!({"backend":{"kind":"dir","path":dir},"nodes":["node1"],"backups":false}))],(marker):value});
        let task=apply(&admin,body).await;
        assert_eq!(task["status"]["state"],"succeeded","{task}");
        let pool=env.cluster.get_by_name::<StoragePoolSpec>(name).unwrap().unwrap();
        assert_eq!(pool.labels.get(label).map(String::as_str),Some(value));
        let (sc,list)=admin.get("/manifests?minimal=true").await;
        assert_eq!(sc,StatusCode::OK);
        let item=list["documents"].as_array().unwrap().iter().find(|d|d["kind"]=="StoragePool" && d["metadata"]["name"]==name).unwrap();
        println!("stored={label}, exported={}",item["metadata"]);
        assert!(item["metadata"]["labels"].get(label).is_none());
    }
}
```
