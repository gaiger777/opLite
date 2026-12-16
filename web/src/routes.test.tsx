import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse, ws } from "msw";
import { createMemoryRouter, RouterProvider } from "react-router";

import { appRoutes } from "@/App";
import { createQueryClient } from "@/api/queryClient";
import type { Principal } from "@/api/types";
import { AuthProvider } from "@/auth/AuthProvider";
import { TooltipProvider } from "@/components/ui/tooltip";
import { LEGACY_REDIRECTS } from "@/layout/nav";
import { DensityProvider } from "@/lib/density";
import { ThemeProvider } from "@/lib/theme";
import { NODE } from "@/test/fixtures";
import { ADMIN, mockLists } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { LAZY_PAGE_MS } from "@/test/timing";

// 새로 배포해 옛 조각이 없어진 것처럼: 구독 탭 화면을 받지 못한다(다른 시험은 이 화면을 열지 않는다).
vi.mock("@/settings/SubscriptionPage", () => ({
  get SubscriptionPage() {
    throw new TypeError(
      "Failed to fetch dynamically imported module: http://localhost/assets/SubscriptionPage-x1.js",
    );
  },
}));

// 감사 화면은 시험이 열어 줄 때까지 받지 못한다(받는 동안의 막대를 보려고).
const auditGate = vi.hoisted(() => {
  let open = () => {};
  const ready = new Promise<void>((resolve) => (open = resolve));
  return { ready, open: () => open() };
});
vi.mock("@/audit/AuditPage", async (importOriginal) => {
  await auditGate.ready;
  return importOriginal();
});

/** 계획 61 전 사이드바(`NAV`)의 26개 주소. 북마크가 깨지지 않아야 한다(설계 §10). */
const OLD_NAV_PATHS = [
  "/",
  "/vms",
  "/templates",
  "/images",
  "/imports",
  "/volumes",
  "/isos",
  "/storage-pools",
  "/ceph",
  "/backups",
  "/backup-jobs",
  "/networks",
  "/security-groups",
  "/nodes",
  "/ha-groups",
  "/ha-checks",
  "/placement-rules",
  "/placement",
  "/tasks",
  "/audit",
  "/users",
  "/realms",
  "/tokens",
  "/cluster",
  "/remotes",
  "/settings",
];

const SETTINGS = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 1,
  labels: {},
  spec: { updates: { channel: "stable" } },
  status: {},
};

/** 화면들이 읽는 API를 빈 값으로 정한다. */
function mockApi(as: Principal) {
  mockLists({});
  const empty = () => HttpResponse.json({ revision: 1, items: [] });
  server.use(
    http.get(apiUrl("/auth/whoami"), () => HttpResponse.json(as)),
    ws.link(`ws://${window.location.host}/api/v1/watch`).addEventListener("connection", () => {}),
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "n1", members: [] }),
    ),
    http.get(apiUrl("/settings"), () => HttpResponse.json(SETTINGS)),
    ...[
      "/users",
      "/realms",
      "/tokens",
      "/remotes",
      "/ha-checks",
      "/templates",
      "/alert-rules",
      "/vmware-migrations",
      "/vmware-sources",
    ].map((path) => http.get(apiUrl(path), empty)),
    http.get(apiUrl("/notification-targets"), empty),
    http.get(apiUrl("/audit"), () => HttpResponse.json({ items: [], next: null })),
    http.get(apiUrl("/placement"), () => HttpResponse.json({ moves: [], nodes: [] })),
    http.get(apiUrl("/join-tokens"), empty),
  );
}

function renderApp(url: string, as: Principal = ADMIN) {
  mockApi(as);
  const router = createMemoryRouter(appRoutes, { initialEntries: [url] });
  render(
    <ThemeProvider>
      <DensityProvider>
        <TooltipProvider>
          <QueryClientProvider client={createQueryClient()}>
            <AuthProvider>
              <RouterProvider router={router} />
            </AuthProvider>
          </QueryClientProvider>
        </TooltipProvider>
      </DensityProvider>
    </ThemeProvider>,
  );
  return router;
}

const where = (router: ReturnType<typeof renderApp>) => {
  const { pathname, search, hash } = router.state.location;
  return `${pathname}${search}${hash}`;
};

afterEach(() => localStorage.clear());

it("shows a thin progress bar while a lazy page loads", async () => {
  const router = renderApp("/");
  await screen.findByRole("heading", { level: 1, name: /( cluster|^Dashboard)$/ });
  void router.navigate("/audit");
  expect(await screen.findByRole("progressbar", { name: "Loading page" })).toBeInTheDocument();
  auditGate.open();
  expect(
    await screen.findByRole("heading", { level: 1, name: "Audit log" }, { timeout: LAZY_PAGE_MS }),
  ).toBeInTheDocument();
  expect(screen.queryByRole("progressbar", { name: "Loading page" })).not.toBeInTheDocument();
});

it("offers a reload inside the shell when a page chunk is gone after a deploy", async () => {
  const user = userEvent.setup();
  renderApp("/settings");
  // 접은 레일 아래 고정 관리 아이콘(설정 목차에도 같은 이름의 항목이 있다 — 계획 85-7)
  await user.click(
    within(await screen.findByRole("navigation", { name: "Main" })).getByRole("link", {
      name: "Subscription",
    }),
  );
  expect(
    await screen.findByRole("heading", { level: 1, name: "A new version is available" }),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Reload" })).toBeInTheDocument();
  // 셸(사이드바)은 그대로다.
  expect(screen.getByRole("navigation", { name: "Main" })).toBeInTheDocument();
  expect(screen.queryByText(/Unexpected Application Error/)).not.toBeInTheDocument();
});

it.each(LEGACY_REDIRECTS)("moves $from to $to with its query and hash", async ({ from, to }) => {
  const router = renderApp(`${from}?x=1#h`);
  // 갈 곳에 쿼리가 있으면 그 뒤에 잇는다(`/imports?x=1` → `/migrations?source=import&x=1`).
  // VM 만들기는 넘어온 뒤 용도 없는 주소에 `purpose=linux`를 덧붙인다(a3a9109f) — 그것만 빼고 본다.
  const landed = () => where(router).replace("&purpose=linux", "");
  await vi.waitFor(() => expect(landed()).toBe(`${to}${to.includes("?") ? "&" : "?"}x=1#h`));
  // 넘기기는 기록을 바꾼다(뒤로 가기가 옛 주소로 돌아가 다시 넘기지 않게).
  expect(router.state.historyAction).toBe("REPLACE");
  expect(await screen.findByRole("heading", { level: 1 })).not.toHaveTextContent("Page not found");
});

it.each(OLD_NAV_PATHS)("still opens %s", async (path) => {
  renderApp(path);
  const heading = await screen.findByRole("heading", { level: 1 }, { timeout: LAZY_PAGE_MS });
  expect(heading).not.toHaveTextContent("Page not found");
});

// 이전·가져오기(계획 80-7 — 합친 목록·새 이전 마법사·원본 연결)와 내보내기(계획 72): 늦게 받는 화면과 문구로 열린다. 목록·
// 원본 연결·내보내기는 이전·가져오기 항목의 화면 안 탭이다(VMware 전용 메뉴 없음, 내보내기는 리뷰 1에서 탭으로).
it.each([
  ["/migrations", "Migrate & import"],
  ["/migrations/-new", "New migration"],
  ["/migrations/sources", "Source connections"],
  ["/vm-exports", "Exports"],
])("opens %s lazily", async (path, title) => {
  server.use(
    ...["/vmware-migrations", "/vmware-sources", "/vm-exports", "/dr-plans"].map((p) =>
      http.get(apiUrl(p), () => HttpResponse.json({ revision: 1, items: [] })),
    ),
  );
  renderApp(path);
  expect(
    await screen.findByRole("heading", { level: 1, name: title }, { timeout: LAZY_PAGE_MS }),
  ).toBeInTheDocument();
  // 상세(새 계획)에는 화면 안 탭이 없다
  const tabs = screen.queryByRole("navigation", { name: "Migrate & import pages" });
  if (path.endsWith("-new")) {
    expect(tabs).not.toBeInTheDocument();
    return;
  }
  expect(
    within(tabs!)
      .getAllByRole("link")
      .map((l) => l.textContent),
  ).toEqual(["Migrate & import", "Source connections", "Exports"]);
});

// 설정 기록·선언 묶음(계획 73)은 개요 › 변경 기록 항목의 탭(리뷰 1), 인증서는 관리 › 설정의 왼쪽 목차(계획 80-8)로 늦게 받는
// 화면과 문구로 열린다.
it.each([
  ["/history", "Change history", null],
  ["/apply-sets", "Managed as code (YAML)", null],
  [
    "/settings/certificates",
    "Certificates",
    [
      "General",
      "Updates",
      "High availability",
      "Resources & CPU",
      "Subscription",
      "Notification targets",
      "AI assistant",
      "Sign-in & two-factor",
      "Lockdown & host trust",
      "Certificates",
      "Key providers",
      "Security check",
    ],
  ],
] as const)("opens %s lazily", async (path, title, tabs) => {
  server.use(
    http.get(apiUrl("/history"), () => HttpResponse.json({ items: [] })),
    ...["/apply-sets", "/acme-accounts", "/acme-dns", "/certificates"].map((p) =>
      http.get(apiUrl(p), () => HttpResponse.json({ revision: 1, items: [] })),
    ),
  );
  renderApp(path);
  expect(
    await screen.findByRole("heading", { level: 1, name: title }, { timeout: LAZY_PAGE_MS }),
  ).toBeInTheDocument();
  const nav = screen.queryByRole("navigation", { name: "Settings contents" });
  if (!tabs) {
    expect(nav).not.toBeInTheDocument();
    expect(
      within(screen.getByRole("navigation", { name: "Activity pages" }))
        .getAllByRole("link")
        .map((l) => l.textContent),
    ).toEqual(["Timeline", "Tasks", "Change history", "Managed as code (YAML)", "Audit log"]);
    return;
  }
  expect(screen.queryByRole("navigation", { name: / pages$/ })).not.toBeInTheDocument();
  expect(
    within(nav!)
      .getAllByRole("link")
      .map((l) => l.textContent),
  ).toEqual(tabs);
});

// GPU 개요·노드 그룹(계획 94-8a)은 인프라 › 노드와 클러스터의 화면 안 탭이다(늦게 받는 화면과 문구). GPU 탭은 GPU를 알린 노드가
// 있을 때만 보이고(계획 110-4), 주소로 연 GPU 화면에서는 남는다.
it.each([
  ["/gpu", "GPU", true],
  ["/node-groups", "Node groups", false],
])("opens %s lazily under Nodes & cluster", async (path, title, gpuTab) => {
  server.use(
    http.get(apiUrl("/gpus"), () => HttpResponse.json({ items: [] })),
    ...["/gpu-pools", "/node-groups"].map((p) =>
      http.get(apiUrl(p), () => HttpResponse.json({ revision: 1, items: [] })),
    ),
  );
  renderApp(path);
  expect(
    await screen.findByRole("heading", { level: 1, name: title }, { timeout: LAZY_PAGE_MS }),
  ).toBeInTheDocument();
  expect(
    within(screen.getByRole("navigation", { name: "Nodes & cluster pages" }))
      .getAllByRole("link")
      .map((l) => [l.textContent, l.getAttribute("href")]),
  ).toEqual([
    ["Nodes", "/nodes"],
    ["Capacity planning", "/capacity-planning"],
    ...(gpuTab ? [["GPU", "/gpu"]] : []),
    ["Node groups", "/node-groups"],
  ]);
});

// DR(계획 76)은 보호 › 복제·재해 복구의 화면 안 탭이다(계획 80).
it("opens /dr-plans under Protection", async () => {
  server.use(http.get(apiUrl("/dr-plans"), () => HttpResponse.json({ revision: 1, items: [] })));
  renderApp("/dr-plans");
  expect(
    await screen.findByRole(
      "heading",
      { level: 1, name: "Disaster recovery (DR)" },
      { timeout: LAZY_PAGE_MS },
    ),
  ).toBeInTheDocument();
  const crumbs = screen.getByRole("navigation", { name: "Breadcrumb" });
  expect(within(crumbs).getByText("Protection")).toBeInTheDocument();
  expect(within(crumbs).getByRole("link", { name: "Replication & DR" })).toHaveAttribute(
    "href",
    "/remotes",
  );
  expect(within(crumbs).getByText("Disaster recovery (DR)")).toHaveAttribute(
    "aria-current",
    "page",
  );
  expect(screen.getByRole("button", { name: "Protection menu" })).toHaveAttribute("data-current");
});

it("moves remote cluster management to the fleet item's connections tab for admins", async () => {
  // 옛 주소(계획 90 전 복제·재해 복구의 "원격 클러스터" 탭)는 전체 클러스터 › 연결로 넘어간다.
  const router = renderApp("/remotes/-manage");
  expect(
    await screen.findByRole(
      "heading",
      { level: 1, name: "Connections" },
      { timeout: LAZY_PAGE_MS },
    ),
  ).toBeInTheDocument();
  expect(where(router)).toBe("/fleet/connections");
  const tabs = screen.getByRole("navigation", { name: "Fleet pages" });
  expect(
    within(tabs)
      .getAllByRole("link")
      .map((l) => [l.textContent, l.getAttribute("href")]),
  ).toEqual([
    ["Overview", "/fleet"],
    ["Search", "/fleet/search"],
    ["Moves", "/fleet/moves"],
    ["Connections", "/fleet/connections"],
  ]);
});

it("goes to an item with g and a key, and focuses the new page", async () => {
  const router = renderApp("/");
  await screen.findByRole("heading", { level: 1, name: /( cluster|^Dashboard)$/ });
  fireEvent.keyDown(document.body, { key: "g" });
  fireEvent.keyDown(document.body, { key: "d" });
  await vi.waitFor(() => expect(where(router)).toBe("/storage-pools"));
  await vi.waitFor(() =>
    expect(screen.getByRole("heading", { level: 1, name: "Storage pools" })).toHaveFocus(),
  );
  fireEvent.keyDown(document.body, { key: "g" });
  fireEvent.keyDown(document.body, { key: "a" });
  await vi.waitFor(() => expect(where(router)).toBe("/activity"));
});

it("opens an item from a rail flyout", async () => {
  const user = userEvent.setup();
  const router = renderApp("/storage-pools");
  await user.click(await screen.findByRole("button", { name: "Infrastructure menu" }));
  await user.click(await screen.findByRole("menuitem", { name: "Networking" }));
  await vi.waitFor(() => expect(where(router)).toBe("/networks"));
});

it("opens the one create screen lazily with its strings, also from the old builder address", async () => {
  const router = renderApp("/vms/-new/builder?folder=x");
  // 용도 없는 주소는 리눅스 서버로 바로 연다(a3a9109f) — 폴더는 잇고 용도를 주소에 적는다
  expect(
    await screen.findByText("Use: Linux server", undefined, { timeout: LAZY_PAGE_MS }),
  ).toBeInTheDocument();
  expect(router.state.location.pathname).toBe("/vms/-new");
  expect(new URLSearchParams(router.state.location.search).get("folder")).toBe("x");
  expect(new URLSearchParams(router.state.location.search).get("purpose")).toBe("linux");
});

it("opens the cluster map lazily in a wide drawer on the home, also from the old address, and keeps [ inside the map", async () => {
  // 옛 `/cluster/map`은 홈의 서랍(`?map=1`)으로 넘긴다 — 쿼리는 잇는다
  const router = renderApp("/cluster/map?focus=node:node-a");
  // 노드 하나(레이블 없음) — 그림이 노드 블록을 그린다
  server.use(http.get(apiUrl("/nodes"), () => HttpResponse.json({ revision: 1, items: [NODE] })));
  const drawer = await screen.findByRole(
    "dialog",
    { name: "Infrastructure map" },
    { timeout: LAZY_PAGE_MS },
  );
  expect(where(router)).toBe("/?map=1&focus=node:node-a");
  const block = await within(drawer).findByRole("button", { name: /^Node node-a, online/ });
  // 그림 안의 `[`·`]`는 그림이 받는다(사이드바 그대로). 타일 단계의 Esc는 그림이 받고(노드로 나옴) 서랍은 그대로다.
  const rail = localStorage.getItem(`opl.${ADMIN.user}.nav.rail`);
  block.focus();
  fireEvent.keyDown(block, { key: "]" });
  fireEvent.keyDown(block, { key: "[" });
  expect(localStorage.getItem(`opl.${ADMIN.user}.nav.rail`)).toBe(rail);
  // 노드 단계의 Esc는 서랍을 닫고 주소에서 `map`·`focus`를 지운다
  fireEvent.keyDown(block, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(where(router)).toBe("/");
});
