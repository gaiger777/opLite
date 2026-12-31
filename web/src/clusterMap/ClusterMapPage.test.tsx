import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { useState } from "react";

import type { AlertView } from "@/alerts/alerts";
import { listKey } from "@/api/live";
import type { Task } from "@/api/types";
import { ClusterMapPage } from "@/clusterMap/ClusterMapPage";
import InfraMap, { type MapSelection } from "@/clusterMap/InfraMap";
import { MapDrawer } from "@/clusterMap/MapDrawer";
import { PLACEMENT_KEY } from "@/placement/balance";
import { expectNoAxeViolations } from "@/test/axe";
import {
  layerStatus,
  load,
  mapNode,
  mapPool,
  mapVm,
  physicalTopology,
  placement,
  vmId,
} from "@/test/clusterMap";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const A = mapNode(1, "n1", {
  labels: { zone: "a" },
  spec: { sdn: { gateway: 1 } },
  status: layerStatus(40),
});
const B = mapNode(2, "n2", { labels: { zone: "a" }, spec: { maintenance: true } });
const C = mapNode(3, "n3", { labels: { zone: "b" }, status: { online: false } });
const W = mapNode(4, "w1", { labels: { zone: "b" }, spec: { witness: true } });
const TASK = "019a0f3c-0000-7000-8d00-000000000001";
const REC = "019a0f3c-0000-7000-8e00-000000000001";

const VMS = [
  mapVm(1, "web", A.id, "running", { spec: { ha: true } }),
  mapVm(2, "db", A.id, "failed"),
  mapVm(3, "job", B.id, "stopped"),
  mapVm(4, "mig", A.id, "migrating", {
    spec: { power: "running" },
    status: { node: A.id, migration: { node: B.id, task: TASK } },
  }),
  mapVm(5, "loose", null, "stopped"),
];

const ALERT: AlertView = {
  rule: "r",
  rule_name: "cpu",
  condition: "c",
  severity: "critical",
  since: 0,
  state: "firing",
  subject: { kind: "node", id: A.id, name: "n1" },
};

const MIGRATION: Task = {
  id: TASK,
  name: TASK,
  revision: 1,
  spec: { op: { kind: "vm-migrate" }, target: vmId(4), node: A.id },
  status: {
    state: "running",
    error: null,
    progress: { stage: "copying-disks", done_bytes: 62, total_bytes: 100 },
  },
} as Task;

function placementBody(mode: "recommend" | "off" = "recommend") {
  return placement(
    [
      load(A, { cpu_use_pct: 724, mem_use_pct: 380, vms: 2 }),
      load(B, { cpu_use_pct: 100, mem_use_pct: 100, vms: 1 }),
    ],
    {
      settings: { mode, policy: "balance", threshold: 15 } as never,
      recommendations: [
        {
          id: REC,
          vm: vmId(3),
          vm_name: "job",
          from: B.id,
          from_name: "n2",
          to: A.id,
          to_name: "n1",
          gain_pct: 120,
          cost_mib: 2048,
          reason: "balance",
        },
      ],
    },
  );
}

/** 클러스터·노드를 읽고 VM은 한 폴더 안만 읽는 사용자(옮기기·노드 쓰기 없음) */
const LIMITED = {
  all: false,
  root: ["cluster.read", "alert.read"],
  root_contents: [],
  folders: {},
  contents: { "019a0f3c-0000-7000-8f00-000000000001": ["system.read"] },
  objects: [],
};

function mockCluster({
  placementStatus = 200,
  clusterStatus = 200,
  mode = "recommend",
  stage = "copying-disks",
  vms = VMS,
  limited = false,
  physicalStatus = 200,
}: {
  placementStatus?: number;
  clusterStatus?: number;
  mode?: "recommend" | "off";
  stage?: string;
  vms?: typeof VMS;
  limited?: boolean;
  /** `GET /topology/physical`(계획 75): 200이면 n1의 eno1이 끊긴 자료, 아니면 그 상태(409 `cluster_upgrading`·403) */
  physicalStatus?: number;
} = {}) {
  mockLists({
    node: [A, B, C, W],
    vm: vms,
    "storage-pool": [mapPool(1, "local"), mapPool(2, "nfs", true)],
    task: [
      {
        ...MIGRATION,
        status: { ...MIGRATION.status, progress: { ...MIGRATION.status.progress!, stage } },
      },
    ],
  });
  if (limited) {
    server.use(http.get(apiUrl("/permissions/mine"), () => HttpResponse.json(LIMITED)));
  }
  server.use(
    http.get(apiUrl("/placement"), () =>
      placementStatus === 200
        ? HttpResponse.json(placementBody(mode))
        : HttpResponse.json(
            { code: "placement_unavailable", message: "leader unreachable" },
            { status: placementStatus },
          ),
    ),
    http.get(apiUrl("/cluster"), () =>
      clusterStatus === 200
        ? HttpResponse.json({
            name: "lab",
            ca_fingerprint: "x",
            node: A.id,
            leader: A.id,
            members: [],
          })
        : HttpResponse.json({ code: "forbidden", message: "no" }, { status: clusterStatus }),
    ),
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({ alerts: [ALERT], unreachable: [], unsupported: [] }),
    ),
    http.get(apiUrl("/topology/physical"), () => {
      physicalCalls += 1;
      return physicalStatus === 200
        ? HttpResponse.json(physicalTopology([A, B, C, W], { n1: ["eno1"] }))
        : HttpResponse.json(
            {
              code: physicalStatus === 409 ? "cluster_upgrading" : "forbidden",
              message: "no",
            },
            { status: physicalStatus },
          );
    }),
  );
}

let physicalCalls = 0;
beforeEach(() => {
  physicalCalls = 0;
});

const pref = (key: string) => localStorage.getItem(`opl.${ADMIN.user}.clusterMap.${key}`);

afterEach(() => {
  localStorage.clear();
  document.documentElement.classList.remove("dark");
});

async function picture() {
  return screen.findByRole("group", { name: "Infrastructure map" });
}

it("draws node blocks with their state and the VMs on them", async () => {
  mockCluster();
  const { container } = renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  const n1 = await within(map).findByRole("button", {
    name: /^Node n1, group a, online, leader, CPU 72%, memory 38%, 3 VMs .*, 1 alert$/,
  });
  // 맵은 마우스로만 조작한다 — Tab이 멈추지 않는다(사용자 2026-12-31)
  expect(n1).toHaveAttribute("tabindex", "-1");
  expect(
    within(map).getByRole("button", { name: /^Node n2, group a, online, maintenance/ }),
  ).toHaveAttribute("tabindex", "-1");
  expect(
    within(map).getByRole("button", { name: /^Node n3, group b, offline, load unknown/ }),
  ).toBeVisible();
  expect(
    within(map).getByRole("button", { name: "Vote-only node w1, group b, online" }),
  ).toBeVisible();
  expect(within(map).getByRole("button", { name: "Not placed, 1 VM" })).toBeVisible();
  // 꼬리표는 모양 + 글(색만이 아님)
  expect(within(map).getByText("maintenance")).toBeInTheDocument();
  expect(within(map).getByText("offline")).toBeInTheDocument();
  expect(within(map).getByText("★ leader")).toBeInTheDocument();
  expect(within(map).getByText("⚠ 1")).toBeInTheDocument();
  // 진행 중 마이그레이션 화살표와 진행률
  expect(await within(map).findByText("mig → n2 · 62%")).toBeInTheDocument();
  // 판 이름
  expect(within(map).getByText("a · 2 nodes")).toBeInTheDocument();
  // 범례·조작 안내는 단추로 펼친다(늦게 받음)
  expect(screen.queryByRole("list", { name: "Legend" })).toBeNull();
  const legend = await openLegend();
  expect(legend).toBeVisible();
  // 마우스 조작은 늘 보인다
  const mouse = screen.getByRole("list", { name: "Mouse actions" });
  expect(mouse).toHaveTextContent(/Double-click: open.*Drag a running VM.*Wheel: zoom/);
  // 묶음(VM이 많은 노드)은 늘, 할당률 윗면은 부하 레이어를 끌 때만(화면 고도화 1 3일차)
  expect(legend).toHaveTextContent("Bundle: a busy node zoomed out");
  expect(legend).not.toHaveTextContent("top = memory allocated");
  fireEvent.click(screen.getByRole("checkbox", { name: "Load" }));
  expect(screen.getByRole("list", { name: "Legend" })).toHaveTextContent("top = memory allocated");
  fireEvent.click(screen.getByRole("checkbox", { name: "Load" }));
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("shows unknown load and blocks recommendations when /placement is unavailable", async () => {
  mockCluster({ placementStatus: 503, clusterStatus: 403 });
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  expect(
    await screen.findByText("Load unknown: the leader's placement summary can't be read."),
  ).toBeVisible();
  expect(
    within(map).getByRole("button", { name: /^Node n1, group a, online, load unknown/ }),
  ).toBeVisible();
  // `/cluster` 403 → 리더 꼬리표 없음
  expect(within(map).queryByText("★ leader")).toBeNull();
  const recs = screen.getByRole("checkbox", { name: "Recommendations" });
  expect(recs).toBeDisabled();
  expect(screen.getByText("(placement summary unavailable)")).toBeVisible();
});

it("blocks the recommendations layer when the balancer is off", async () => {
  mockCluster({ mode: "off" });
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  await picture();
  await waitFor(() =>
    expect(screen.getByRole("checkbox", { name: "Recommendations" })).toBeDisabled(),
  );
  expect(screen.getByText("(optimal placement is off)")).toBeVisible();
});

it("opens the node drawer with its VMs and node actions, then a VM drawer with Migrate", async () => {
  mockCluster();
  const user = userEvent.setup();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  const n1 = await within(map).findByRole("button", { name: /^Node n1,/ });
  await user.click(n1);
  const sheet = await screen.findByRole("dialog");
  expect(within(sheet).getByRole("heading", { name: "n1" })).toBeVisible();
  expect(within(sheet).getByRole("button", { name: "Node actions" })).toBeVisible();
  expect(within(sheet).getByRole("link", { name: "View in network topology" })).toHaveAttribute(
    "href",
    "/networks/topology",
  );
  // 실패한 VM이 먼저
  const names = within(sheet)
    .getAllByRole("button")
    .map((b) => b.textContent)
    .filter((n) => ["web", "db", "mig"].includes(n ?? ""));
  expect(names).toEqual(["db", "mig", "web"]);
  await user.click(within(sheet).getByRole("button", { name: "web" }));
  const vmSheet = await screen.findByRole("dialog");
  expect(within(vmSheet).getByRole("heading", { name: "web" })).toBeVisible();
  await user.click(within(vmSheet).getByRole("button", { name: "Migrate…" }));
  expect(await screen.findByRole("dialog", { name: "Migrate web" })).toBeVisible();
});

it("moves to the element named in ?focus= and lights it until an empty area is clicked", async () => {
  mockCluster();
  renderPage(<ClusterMapPage />, { path: "/cluster/map", url: "/cluster/map?focus=vm:web" });
  const map = await picture();
  const n1 = await within(map).findByRole("button", { name: /^Node n1,/ });
  const card = () => map.parentElement!.querySelector("[data-map-card]");
  await waitFor(() => expect(card()).toHaveTextContent("web"));
  // 화면 초점은 옮기지 않고 서랍도 열지 않는다
  expect(document.activeElement).not.toBe(n1);
  expect(screen.queryByRole("dialog")).toBeNull();
  fireEvent.click(map);
  await waitFor(() => expect(card()).toBeNull());
});

it("unfolds a busy node's stopped VMs to show one named in ?focus=", async () => {
  // n1에 VM 130대 더(반은 꺼짐) — 꺼진 VM은 띠 하나로 접혀 있다(리뷰 I11)
  const bulk = Array.from({ length: 130 }, (_, i) =>
    mapVm(100 + i, `bulk${String(i).padStart(3, "0")}`, A.id, i % 2 === 0 ? "stopped" : "running"),
  );
  mockCluster({ vms: [...VMS, ...bulk] });
  renderPage(<ClusterMapPage />, { path: "/cluster/map", url: "/cluster/map?focus=vm:bulk004" });
  const map = await picture();
  expect(await within(map).findByText("65 stopped ▾")).toBeInTheDocument();
  // 밝힌 것은 그 VM 칸이다(카드)
  await waitFor(() =>
    expect(map.parentElement!.querySelector("[data-map-card]")).toHaveTextContent("bulk004"),
  );
});

it("switches to the list view and remembers the view, layers and grouping per user", async () => {
  mockCluster();
  const user = userEvent.setup();
  const { container, unmount } = renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  await picture();
  await user.click(screen.getByRole("radio", { name: "List" }));
  const list = await screen.findByRole("region", { name: "Infrastructure map as a list" });
  expect(within(list).getByRole("heading", { name: "a · 2 nodes" })).toBeVisible();
  expect(within(list).getByRole("button", { name: "web" })).toBeVisible();
  expect(within(list).getByRole("heading", { name: "Not placed" })).toBeVisible();
  expect(within(list).getByRole("button", { name: "loose" })).toBeVisible();
  await expectNoAxeViolations(container, { disable: ["region"] });
  await user.click(within(list).getByRole("button", { name: "n1" }));
  expect(await screen.findByRole("dialog")).toBeVisible();
  await user.keyboard("{Escape}");
  expect(pref("mode")).toBe("list");

  await user.click(screen.getByRole("checkbox", { name: "Storage" }));
  await user.selectOptions(screen.getByLabelText("Group by"), "none");
  expect(pref("layers")).toBe("load,storage");
  expect(pref("group")).toBe("none");
  unmount();

  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  expect(await screen.findByRole("region", { name: "Infrastructure map as a list" })).toBeVisible();
  expect(screen.getByRole("checkbox", { name: "Storage" })).toBeChecked();
  expect(screen.getByLabelText("Group by")).toHaveValue("none");
  await user.click(screen.getByRole("radio", { name: "Diagram" }));
  const map = await picture();
  // 묶지 않으면 판 하나(클러스터 이름), 스토리지 레이어는 공유 풀 띠
  expect(within(map).getByText("lab · 4 nodes")).toBeInTheDocument();
  expect(within(map).getByText("Shared: nfs")).toBeInTheDocument();
});

it("applies a placement recommendation from its arrow after confirming", async () => {
  mockCluster();
  localStorage.setItem(`opl.${ADMIN.user}.clusterMap.layers`, "load,recommendations");
  const applied: string[] = [];
  server.use(
    http.post(apiUrl("/placement/recommendations/:id/apply"), ({ params }) => {
      applied.push(String(params.id));
      return HttpResponse.json({ ...MIGRATION, id: "t2", name: "t2" });
    }),
  );
  const user = userEvent.setup();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  const arrow = await within(map).findByText("Recommended: job n2 → n1");
  await user.click(arrow);
  const sheet = await screen.findByRole("dialog", { name: "Recommended move of job" });
  expect(within(sheet).getByText("2 GiB")).toBeVisible();
  await user.click(within(sheet).getByRole("button", { name: "Apply" }));
  const confirm = await screen.findByRole("alertdialog", { name: "Move job?" });
  await user.click(within(confirm).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(applied).toEqual([REC]));
});

it("stops the migration animation when the user asks for reduced motion", async () => {
  const real = window.matchMedia;
  window.matchMedia = (query: string) =>
    ({ ...real(query), matches: query.includes("reduce") }) as MediaQueryList;
  try {
    mockCluster();
    renderPage(<ClusterMapPage />, { path: "/cluster/map" });
    const map = await picture();
    await within(map).findByText("mig → n2 · 62%");
    const css = [...map.querySelectorAll("style")].map((s) => s.textContent).join("");
    expect(css).toContain("cm-flow");
    expect(css).not.toContain("@keyframes");
  } finally {
    window.matchMedia = real;
  }
});

it("animates the migration arrow otherwise", async () => {
  mockCluster();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  await within(map).findByText("mig → n2 · 62%");
  const css = [...map.querySelectorAll("style")].map((s) => s.textContent).join("");
  expect(css).toContain("@keyframes cm-flow");
  expect(css).toContain("prefers-reduced-motion");
});

it("folds the toolbar into one View settings sheet on a phone", async () => {
  const real = window.matchMedia;
  window.matchMedia = (query: string) =>
    ({ ...real(query), matches: query.includes("max-width: 767px") }) as MediaQueryList;
  try {
    mockCluster();
    const user = userEvent.setup();
    renderPage(<ClusterMapPage />, { path: "/cluster/map" });
    await picture();
    expect(screen.queryByLabelText("Group by")).toBeNull();
    await user.click(screen.getByRole("button", { name: "View settings" }));
    const sheet = await screen.findByRole("dialog", { name: "View settings" });
    expect(within(sheet).getByLabelText("Group by")).toBeVisible();
    expect(within(sheet).getByRole("checkbox", { name: "Network" })).toBeVisible();
  } finally {
    window.matchMedia = real;
  }
});

it.each(["light", "dark"])(
  "has no axe violations in the %s theme with every layer on",
  async (theme) => {
    localStorage.setItem("opl.theme", theme);
    localStorage.setItem(
      `opl.${ADMIN.user}.clusterMap.layers`,
      "load,storage,network,ha,recommendations",
    );
    mockCluster();
    const user = userEvent.setup();
    const { container } = renderPage(<ClusterMapPage />, { path: "/cluster/map" });
    const map = await picture();
    await within(map).findByText("mig → n2 · 62%");
    expect(document.documentElement.classList.contains("dark")).toBe(theme === "dark");
    expect(within(map).getByText("GW")).toBeInTheDocument();
    await expectNoAxeViolations(container, { disable: ["region"] });
    await user.click(within(map).getByRole("button", { name: /^Node n1,/ }));
    const sheet = await screen.findByRole("dialog");
    await expectNoAxeViolations(sheet);
  },
);

it("shows the memory stage, not 100%, once the disks are copied", async () => {
  mockCluster({ stage: "migrating-memory" });
  const user = userEvent.setup();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  // 서버는 메모리 단계에 끝난 디스크 복사의 바이트(62/100)를 그대로 둔다 — 퍼센트가 아니라 번역한 단계
  const arrow = await within(map).findByText("mig → n2 · Migrating memory");
  expect(within(map).queryByText(/mig → n2 · \d+%/)).toBeNull();
  await user.click(arrow);
  const sheet = await screen.findByRole("dialog", { name: "Migration of mig" });
  expect(within(sheet).getByText("Migrating memory")).toBeVisible();
});

it("counts unreadable VMs only for users whose VM read is limited", async () => {
  // 관리자: `/placement`가 n2에 켜 둔 VM 하나를 세지만(꺼진 `job`만 보임) 가짜 "볼 수 없음"이 없다
  mockCluster();
  const { unmount } = renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  let map = await picture();
  const n2 = await within(map).findByRole("button", { name: /^Node n2, .*CPU 10%/ });
  expect(n2.getAttribute("aria-label")).not.toMatch(/can't see/);
  unmount();

  mockCluster({ limited: true });
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  map = await picture();
  expect(
    await within(map).findByRole("button", { name: /^Node n2, .*, 1 you can't see$/ }),
  ).toBeVisible();
});

it("hides Apply and node actions from a user who may not use them", async () => {
  mockCluster({ limited: true });
  localStorage.setItem(`opl.${ADMIN.user}.clusterMap.layers`, "load,recommendations");
  const user = userEvent.setup();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  await user.click(await within(map).findByText("Recommended: job n2 → n1"));
  const sheet = await screen.findByRole("dialog", { name: "Recommended move of job" });
  expect(within(sheet).getByText("2 GiB")).toBeVisible();
  // VM `job`을 옮길 수 없다(`vm.migrate` 없음) — 서버의 403을 보지 않게 숨긴다
  expect(within(sheet).queryByRole("button", { name: "Apply" })).toBeNull();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await user.click(within(map).getByRole("button", { name: /^Node n1,/ }));
  const node = await screen.findByRole("dialog");
  expect(within(node).getByRole("heading", { name: "n1" })).toBeVisible();
  expect(within(node).queryByRole("button", { name: "Node actions" })).toBeNull();
});

it("shows Apply to a folder operator who may migrate the VM in its folder", async () => {
  // 루트에는 `vm.migrate`가 없고 `job`의 폴더 안에만 있다 — 화면은 VM마다(그 폴더로) 묻는다
  const folder = "019a0f3c-0000-7000-8f00-000000000001";
  mockCluster({
    limited: true,
    vms: VMS.map((vm) => (vm.name === "job" ? { ...vm, spec: { ...vm.spec, folder } } : vm)),
  });
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({ ...LIMITED, contents: { [folder]: ["system.read", "vm.migrate"] } }),
    ),
  );
  localStorage.setItem(`opl.${ADMIN.user}.clusterMap.layers`, "load,recommendations");
  const user = userEvent.setup();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  await user.click(await within(map).findByText("Recommended: job n2 → n1"));
  const sheet = await screen.findByRole("dialog", { name: "Recommended move of job" });
  expect(await within(sheet).findByRole("button", { name: "Apply" })).toBeVisible();
});

it("shows the standby of a fault tolerant VM in the list, the node drawer and the VM drawer", async () => {
  const web = VMS.find((vm) => vm.name === "web")!;
  const ft = { epoch: 1, state: { kind: "protected" }, secondary: B.id, replicas: [] } as never;
  mockCluster({
    vms: VMS.map((vm) => (vm === web ? { ...vm, status: { ...vm.status, ft } } : vm)),
  });
  const user = userEvent.setup();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  // 노드 서랍의 VM 목록에 "대기"
  await user.click(await within(map).findByRole("button", { name: /^Node n2,.*1 FT standby/ }));
  const node = await screen.findByRole("dialog");
  expect(within(node).getByTitle(/^The standby/)).toHaveTextContent("Standby");
  // 대기 VM을 누르면 그 VM의 서랍 — 어느 노드가 활성이고 대기인지
  await user.click(within(node).getByRole("button", { name: "web" }));
  const sheet = await screen.findByRole("dialog", { name: "web" });
  expect(within(sheet).getByText("Active n1 · Standby n2")).toBeVisible();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await user.click(screen.getByRole("radio", { name: "List" }));
  expect(await screen.findByText("Standby (FT) · active on n1")).toBeVisible();
});

it("has no keyboard control: nodes are out of the tab order and ignore keys", async () => {
  mockCluster();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  const n1 = await within(map).findByRole("button", { name: /^Node n1,/ });
  expect(map.querySelector('[tabindex="0"]')).toBeNull();
  const view = map.getAttribute("viewBox");
  for (const key of ["ArrowRight", "]", "p", "m", "+", "-", "0", "Enter"]) {
    expect(fireEvent.keyDown(n1, { key })).toBe(true);
  }
  expect(map.getAttribute("viewBox")).toBe(view);
  expect(screen.queryByRole("dialog")).toBeNull();
  await openLegend();
  expect(screen.queryByText(/keyboard/i)).toBeNull();
});

it("lists the moves in the node drawer and the list view, with Apply", async () => {
  mockCluster();
  localStorage.setItem(`opl.${ADMIN.user}.clusterMap.layers`, "load,recommendations");
  const applied: string[] = [];
  server.use(
    http.post(apiUrl("/placement/recommendations/:id/apply"), ({ params }) => {
      applied.push(String(params.id));
      return HttpResponse.json({ ...MIGRATION, id: "t2", name: "t2" });
    }),
  );
  const user = userEvent.setup();
  const { container, queryClient } = renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  // 그림: n2 누르기 → 노드 서랍의 "마이그레이션과 추천" → 추천 서랍 → 적용
  const n2 = await within(map).findByRole("button", { name: /^Node n2,/ });
  fireEvent.click(n2);
  const sheet = await screen.findByRole("dialog");
  expect(
    within(sheet).getByRole("heading", { name: "Migrations and recommendations" }),
  ).toBeVisible();
  expect(within(sheet).getByRole("button", { name: "mig → n2 · 62%" })).toBeVisible();
  await user.click(within(sheet).getByRole("button", { name: "Recommended: job n2 → n1" }));
  const rec = await screen.findByRole("dialog", { name: "Recommended move of job" });
  await user.click(within(rec).getByRole("button", { name: "Apply" }));
  const confirm = await screen.findByRole("alertdialog", { name: "Move job?" });
  await user.click(within(confirm).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(applied).toEqual([REC]));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() => expect(document.activeElement).toBe(n2));

  // 목록 보기: 같은 화살표가 단추, 누르면 같은 서랍
  await user.click(screen.getByRole("radio", { name: "List" }));
  const list = await screen.findByRole("region", { name: "Infrastructure map as a list" });
  expect(
    within(list).getByRole("heading", { name: "Migrations and recommendations" }),
  ).toBeVisible();
  await expectNoAxeViolations(container, { disable: ["region"] });
  const mig = within(list).getByRole("button", { name: "mig → n2 · 62%" });
  await user.click(mig);
  const task = await screen.findByRole("dialog", { name: "Migration of mig" });
  expect(within(task).getByRole("link", { name: "Open tasks" })).toBeVisible();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(document.activeElement).toBe(mig));

  // 목록에서 적용: 서버가 추천에 Task를 달고 `job`이 옮겨 가기 시작한다 → 추천 단추가 사라지고 초점은 `job`의 새
  // 화살표로(사라진 단추나 `<body>`가 아니라)
  const moving = VMS.map((vm) =>
    vm.name === "job"
      ? mapVm(3, "job", B.id, "migrating", {
          spec: { power: "running" },
          status: { node: B.id, migration: { node: A.id, task: "t2" } },
        })
      : vm,
  );
  server.use(
    http.post(apiUrl("/placement/recommendations/:id/apply"), async () => {
      mockCluster({ vms: moving });
      const body = placementBody();
      server.use(
        http.get(apiUrl("/placement"), () =>
          HttpResponse.json({
            ...body,
            recommendations: body.recommendations.map((r) => ({ ...r, task: "t2" })),
          }),
        ),
      );
      await queryClient.refetchQueries({ queryKey: listKey("vm") });
      return HttpResponse.json({ ...MIGRATION, id: "t2", name: "t2" });
    }),
  );
  await user.click(within(list).getByRole("button", { name: "Recommended: job n2 → n1" }));
  const rec2 = await screen.findByRole("dialog", { name: "Recommended move of job" });
  await user.click(within(rec2).getByRole("button", { name: "Apply" }));
  const confirm2 = await screen.findByRole("alertdialog", { name: "Move job?" });
  await user.click(within(confirm2).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(
    () => expect(document.activeElement?.getAttribute("data-key")).toBe(`move:${vmId(3)}`),
    { timeout: 3000 },
  );
  expect(within(list).queryByRole("button", { name: /^Recommended:/ })).toBeNull();

  // 서랍을 연 채 마이그레이션이 끝난다 → 화살표와 서랍이 사라지고 초점은 "마이그레이션과 추천" 머리글로
  await user.click(within(list).getByRole("button", { name: "mig → n2 · 62%" }));
  await screen.findByRole("dialog", { name: "Migration of mig" });
  mockCluster({
    vms: moving.map((vm) => (vm.name === "mig" ? mapVm(4, "mig", B.id, "running") : vm)),
  });
  await queryClient.refetchQueries({ queryKey: listKey("vm") });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull(), { timeout: 3000 });
  await waitFor(() =>
    expect(document.activeElement).toBe(
      within(list).getByRole("heading", { name: "Migrations and recommendations" }),
    ),
  );
});

it("does not list recommendations in the list view while their layer is off", async () => {
  mockCluster();
  const user = userEvent.setup();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  await picture();
  await user.click(screen.getByRole("radio", { name: "List" }));
  const list = await screen.findByRole("region", { name: "Infrastructure map as a list" });
  expect(await within(list).findByRole("button", { name: "mig → n2 · 62%" })).toBeVisible();
  expect(within(list).queryByRole("button", { name: /^Recommended:/ })).toBeNull();
});

it("drops a remembered label grouping or group that no longer exists", async () => {
  mockCluster();
  localStorage.setItem(`opl.${ADMIN.user}.clusterMap.group`, "label:gone");
  localStorage.setItem(
    `opl.${ADMIN.user}.clusterMap.filter`,
    JSON.stringify({ slab: "slab:gone", hideStopped: false, problems: false }),
  );
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  await picture();
  await waitFor(() => expect(screen.getByLabelText("Group by")).toHaveValue("zone"));
  expect(screen.getByLabelText("Show")).toHaveValue("");
  expect(pref("group")).toBe("zone");
  expect(JSON.parse(pref("filter")!)).toMatchObject({ slab: "" });
});

it("lists a VM in the drawer of the node the picture draws it on", async () => {
  // `status.node`가 지운 노드를 가리키면 그림은 `spec.node`(n2)에 그린다 — 서랍도 같게
  const stray = mapVm(6, "stray", B.id, "stopped", { status: { node: "gone" } });
  mockCluster({ vms: [...VMS, stray] });
  const user = userEvent.setup();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  await user.click(await within(map).findByRole("button", { name: /^Node n2,/ }));
  const sheet = await screen.findByRole("dialog");
  expect(within(sheet).getByRole("button", { name: "stray" })).toBeVisible();
  expect(within(sheet).getByRole("button", { name: "job" })).toBeVisible();
});

it("drops stale load when a later /placement read fails", async () => {
  mockCluster();
  const { queryClient } = renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  expect(
    await within(map).findByRole("button", { name: /^Node n1, .*CPU 72%, memory 38%/ }),
  ).toBeVisible();
  server.use(
    http.get(apiUrl("/placement"), () =>
      HttpResponse.json(
        { code: "placement_unavailable", message: "leader unreachable" },
        { status: 503 },
      ),
    ),
  );
  await queryClient.refetchQueries({ queryKey: PLACEMENT_KEY });
  expect(
    await screen.findByText("Load unknown: the leader's placement summary can't be read."),
  ).toBeVisible();
  expect(
    await within(map).findByRole(
      "button",
      { name: /^Node n1, group a, online, leader, load unknown/ },
      { timeout: 3000 },
    ),
  ).toBeVisible();
});

it("reads the physical topology only with the network layer on", async () => {
  mockCluster();
  const { unmount } = renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  await within(map).findByRole("button", { name: /^Node n1,/ });
  expect(physicalCalls).toBe(0);
  expect(within(map).queryByText(/^vmbr0 · /)).toBeNull();
  unmount();

  // 맞춘 표시(계획 161)를 지워야 여기서 둔 값을 "서버에서 지운 것"으로 보지 않는다.
  localStorage.removeItem("opl.sync");
  localStorage.setItem(`opl.${ADMIN.user}.clusterMap.layers`, "load,network");
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const net = await picture();
  // 판마다 레일(브리지 vmbr0의 lan·v100, underlay), 장애 꼬리표, 범례의 포트·레일
  expect(await within(net).findAllByText("vmbr0 · lan, v100 (VLAN 100)")).toHaveLength(2);
  expect(within(net).getAllByText("Underlay (VXLAN) · overlay")).toHaveLength(2);
  expect(within(net).getByText("link ✕ 1")).toBeInTheDocument();
  expect(
    within(net).getByRole("button", { name: /^Node n1, .*, 1 link fault$/ }),
  ).toBeInTheDocument();
  expect(await openLegend()).toHaveTextContent("Rail vmbr0 · lan, v100 (VLAN 100)");
});

it("lights the port named in ?focus=port: with the impact", async () => {
  mockCluster();
  renderPage(<ClusterMapPage />, {
    path: "/cluster/map",
    url: "/cluster/map?focus=port:n1/eno1",
  });
  const map = await picture();
  await within(map).findByRole("button", { name: /^Node n1,/ });
  // 네트워크 레이어를 (기억하지 않고) 켜고 물리 관계가 온 뒤 그 포트로
  const card = await screen.findByText("Port eno1 on n1");
  expect(card.closest("[data-map-card]")).toHaveTextContent(
    "Affected: no redundancy for networks 2, VMs 3",
  );
  expect(pref("layers")).toBeNull();
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("shows the picture for a port even when the list was the saved view", async () => {
  localStorage.setItem(`opl.${ADMIN.user}.clusterMap.mode`, "list");
  mockCluster();
  renderPage(<ClusterMapPage />, {
    path: "/cluster/map",
    url: "/cluster/map?focus=port:n1/eno1",
  });
  expect(await screen.findByText("Port eno1 on n1")).toBeVisible();
  expect(pref("mode")).toBe("list");
});

it.each([409, 403])(
  "keeps the single uplink band when the physical topology answers %i",
  async (status) => {
    localStorage.setItem(`opl.${ADMIN.user}.clusterMap.layers`, "load,network");
    mockCluster({ physicalStatus: status });
    renderPage(<ClusterMapPage />, { path: "/cluster/map" });
    const map = await picture();
    await within(map).findByRole("button", { name: /^Node n1,/ });
    await waitFor(() => expect(physicalCalls).toBe(1));
    expect(within(map).queryByText(/^vmbr0 · /)).toBeNull();
    expect(await openLegend()).toHaveTextContent("Uplinks up");
    expect(screen.getByRole("list", { name: "Legend" })).not.toHaveTextContent("Rail ");
    // 다시 묻지 않는다(403·409)
    await new Promise((r) => setTimeout(r, 50));
    expect(physicalCalls).toBe(1);
  },
);

/** 지도 밑 "범례·조작 안내" 단추를 눌러 범례를 연다 */
async function openLegend() {
  fireEvent.click(screen.getByRole("button", { name: "Legend & controls" }));
  return screen.findByRole("list", { name: "Legend" });
}

describe("home variant", () => {
  it("reports selections instead of opening a sheet, with the legend folded", async () => {
    mockCluster();
    const onSelect = vi.fn();
    renderPage(<InfraMap variant="home" onSelect={onSelect} />, { path: "/" });
    const map = await picture();
    // 홈은 쪽 머리글 없이, 기본 레이어에 네트워크(물리 관계를 읽음)
    expect(screen.queryByRole("heading", { name: "Map" })).toBeNull();
    expect(await within(map).findAllByText("vmbr0 · lan, v100 (VLAN 100)")).toHaveLength(2);
    expect(map.getAttribute("class")).toContain("h-[26rem]");
    expect(screen.getByRole("button", { name: "Legend & controls" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    expect(screen.queryByRole("list", { name: "Legend" })).toBeNull();
    // 짧은 읽는 법은 늘 보인다(블록 = 노드, 타일 = VM, 윗면 색 = 부하, 유지보수·끊김)
    const quick = screen.getByRole("list", { name: "How to read the map" });
    expect(
      within(quick)
        .getAllByRole("listitem")
        .map((li) => li.textContent),
    ).toEqual([
      "Block = node (top: load, left: memory, right: CPU)",
      "Small block on a node = VM",
      "Load under 70%",
      "Load 70–90%",
      "Load 90% or more",
      "Maintenance",
      "Offline",
    ]);
    // 이 화면에서 되는 마우스 조작만 적는다: 휠은 Ctrl(맥은 ⌘)과 함께, 두 번 누르기는 큰 맵에서만
    const mouse = screen.getByRole("list", { name: "Mouse actions" });
    expect(mouse).toHaveTextContent(/Click: details.*(Ctrl|⌘) \+ wheel: zoom/);
    expect(mouse).not.toHaveTextContent("Double-click");
    // 도구 띠는 보기 설정 단추 하나로 접힘
    expect(screen.queryByLabelText("Group by")).toBeNull();
    expect(screen.getByRole("button", { name: "View settings" })).toBeVisible();

    const n1 = within(map).getByRole("button", { name: /^Node n1,/ });
    fireEvent.click(n1);
    expect(onSelect).toHaveBeenLastCalledWith({ kind: "node", id: A.id });
    // 빈 곳을 누르면 고른 것을 푼다
    fireEvent.click(map);
    expect(onSelect).toHaveBeenLastCalledWith(null);
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("lights the selected element and moves to the focus without taking the page's focus", async () => {
    mockCluster();
    function Harness() {
      const [selected, setSelected] = useState<MapSelection | undefined>({
        kind: "node",
        id: B.id,
      });
      const [focus, setFocus] = useState<string | undefined>();
      return (
        <>
          <button onClick={() => setSelected({ kind: "rail", id: "vmbr0" })}>rail</button>
          <button
            onClick={() => {
              setSelected(undefined);
              setFocus("port:n1/eno1");
            }}
          >
            port
          </button>
          <InfraMap variant="home" selected={selected} focus={focus} />
        </>
      );
    }
    renderPage(<Harness />, { path: "/" });
    const map = await picture();
    await within(map).findByRole("button", { name: /^Node n2,/ });
    const css = () => map.querySelector("style")!.textContent!;
    expect(css()).toContain(`g[data-key="node:${B.id}"]`);
    expect(css()).toContain("{opacity:.35}");
    // 레일을 고르면 그 레일을 쓰는 노드(증인 아님)를 밝힌다
    fireEvent.click(screen.getByRole("button", { name: "rail" }));
    await waitFor(() => expect(css()).toContain(`g[data-key="node:${C.id}"]`));
    expect(css()).not.toContain(`g[data-key="node:${W.id}"]`);
    const port = screen.getByRole("button", { name: "port" });
    act(() => port.focus());
    fireEvent.click(port);
    expect(await screen.findByText("Port eno1 on n1")).toBeInTheDocument();
    expect(document.activeElement).toBe(port);
  });

  it("has no axe violations in the home variant", async () => {
    mockCluster();
    const { container } = renderPage(<InfraMap variant="home" onSelect={() => {}} />, {
      path: "/",
    });
    const map = await picture();
    await within(map).findAllByText("vmbr0 · lan, v100 (VLAN 100)");
    await expectNoAxeViolations(container, { disable: ["region"] });
  });
});

it("works inside the home's wide drawer: Esc closes an inner drawer before it closes the map", async () => {
  mockCluster();
  const closed = vi.fn();
  renderPage(<MapDrawer onClose={closed} />, { path: "/" });
  const drawer = await screen.findByRole("dialog", { name: "Infrastructure map" });
  // 서랍 제목이 화면 머리를 대신한다(h1 없음)
  expect(screen.queryByRole("heading", { level: 1 })).toBeNull();
  const map = await picture();
  expect(drawer).toContainElement(map);
  const n1 = await within(map).findByRole("button", { name: /^Node n1,/ });
  // 안쪽 미리 보기 서랍: Esc는 그것만 닫고 초점을 노드에 돌려준다
  fireEvent.click(n1);
  const inner = await screen.findByRole("dialog", { name: "n1" });
  fireEvent.keyDown(inner, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "n1" })).toBeNull());
  await waitFor(() => expect(document.activeElement).toBe(n1));
  expect(closed).not.toHaveBeenCalled();
  // 그다음 Esc는 큰 맵 서랍을 닫는다
  fireEvent.keyDown(n1, { key: "Escape" });
  expect(closed).toHaveBeenCalledTimes(1);
});

it("shows a live HA recovery over the map: node tag, run line and the failed node's drawer (plan 133)", async () => {
  mockCluster({
    vms: [...VMS, mapVm(6, "cache", C.id, "stopped", { spec: { ha: true, power: "running" } })],
  });
  const user = userEvent.setup();
  renderPage(<ClusterMapPage />, { path: "/cluster/map" });
  const map = await picture();
  const strip = await screen.findByRole("region", { name: "Operations in progress" });
  expect(await within(map).findByText("HA recovery 0/1")).toBeInTheDocument();
  expect(within(strip).getByRole("button", { name: "cache → — · waiting" })).toBeVisible();
  await user.click(within(strip).getByRole("button", { name: "HA recovery · n3 · 0/1 done" }));
  const sheet = await screen.findByRole("dialog");
  expect(within(sheet).getByRole("heading", { name: "n3" })).toBeVisible();
});
