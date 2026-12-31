import { matchRoutes } from "react-router";

import { appRoutes } from "@/App";
import type { Role } from "@/api/types";
import { Permissions } from "@/auth/permissions";
import en from "@/i18n/en.json";
import {
  crumbsOf,
  GROUPS,
  hitVisible,
  isCurrentItem,
  isFullWidth,
  isLegacyPath,
  itemHome,
  itemVisible,
  LEGACY_FOLDER_PATHS,
  LEGACY_REDIRECTS,
  legacyTarget,
  navOf,
  pageVisible,
  visibleGroups,
  visibleItems,
  visiblePages,
} from "@/layout/nav";

const gate = (role: Role) => Permissions.fromRole(role);
const FOLDER_ONLY = new Permissions({
  all: false,
  root: [],
  root_contents: [],
  folders: {},
  contents: { "00000000-0000-0000-0000-0000000000f1": ["system.read", "vm.create"] },
  objects: [],
});

/** `nav.group.vms` 같은 키를 영어 글로 바꾼다(i18n을 띄우지 않는 순수 시험). */
function t(key: string): string {
  return key.split(".").reduce<unknown>((v, k) => (v as Record<string, unknown>)[k], en) as string;
}

/** 경로 표에서 맞는 마지막 경로(`*`이면 NotFound) */
function routeOf(pathname: string) {
  return matchRoutes(appRoutes, pathname)?.at(-1)?.route.path;
}

const allItems = GROUPS.flatMap((g) => g.items);

it("has four task groups plus administration last, and the account group outside the sidebar", () => {
  expect(GROUPS.map((g) => g.id)).toEqual([
    "overview",
    "vms",
    "infra",
    "protect",
    "admin",
    "account",
  ]);
  // 1440×900에서 위 메뉴가 스크롤 없이 다 보이게 항목은 18개까지(리뷰 1 심각 1 — 기록은 개요의 항목, 내보내기는 이전의
  // 탭, 계획 83의 폴더·계획 87의 사용량·계획 88의 쿠버네티스(레이블 단 VM이 있을 때만), 계획 199의 보안 패치가 하나씩 더 — 1440×900 스크린샷으로 확인)
  expect(
    GROUPS.filter((g) => g.id !== "admin" && !g.hidden)
      .flatMap((g) => g.items)
      .filter((i) => !i.hidden),
  ).toHaveLength(18);
  // 관리 영역은 항목 3개(라이선스는 설정 안의 장 — 아래 고정 — 스크롤 없음, 계획 80 §1, 계획 90의 전체 클러스터 — 1440×900 스크린샷으로 확인)
  expect(GROUPS.find((g) => g.id === "admin")!.items.map((i) => i.id)).toEqual([
    "fleet",
    "settings",
    "users",
  ]);
  // 메뉴에 VMware 전용 항목이 없다(계획 80 §5 — VMware는 이전·가져오기의 원본 하나).
  for (const group of GROUPS) {
    for (const item of group.items) {
      expect(item.id).not.toMatch(/vmware/i);
    }
  }
  expect(visibleGroups(gate("admin")).map((g) => g.id)).not.toContain("account");
  expect(new Set(allItems.map((i) => i.id)).size).toBe(allItems.length);
});

it("has a route, an English label and its own item for every page and folder view", () => {
  for (const group of GROUPS) {
    expect(t(group.key)).toEqual(expect.any(String));
    for (const item of group.items) {
      expect(t(item.key)).toEqual(expect.any(String));
      for (const page of item.pages) {
        expect(t(page.key)).toEqual(expect.any(String));
        expect([page.to, routeOf(page.to)]).not.toEqual([page.to, "*"]);
        expect(navOf(page.to)?.item).toBe(item);
        if (page.keywords) {
          expect(t(page.keywords)).toEqual(expect.any(String));
        }
      }
      if (item.folder) {
        // 폴더 모양은 통합 폴더 화면을 그 종류로 거른 것이다(계획 83).
        expect(t(item.folder.key)).toEqual(expect.any(String));
        expect(item.folder.to).toMatch(/^\/inventory\?kind=(vm|network|storage)$/);
      }
    }
  }
});

// 계획 80 §1 옛 → 새 항목 표 전부: 지금 경로 → 새 묶음 › 항목
it.each([
  ["/", "overview", "dashboard"],
  ["/alerts", "overview", "alerts"],
  ["/activity", "overview", "activity"],
  ["/tasks", "overview", "activity"],
  ["/vms", "vms", "vms"],
  ["/vms/web", "vms", "vms"],
  ["/vms/web/edit", "vms", "vms"],
  ["/vms/web/console", "vms", "vms"],
  ["/inventory", "vms", "folders"],
  ["/templates", "vms", "templates"],
  ["/vms/-new", "vms", "create"],
  ["/vms/-new/builder", "vms", "create"],
  ["/images", "vms", "media"],
  ["/nodes", "infra", "hosts"],
  ["/nodes/node-a", "infra", "hosts"],
  ["/capacity-planning", "infra", "hosts"],
  ["/storage-pools", "infra", "storage"],
  ["/volumes", "infra", "storage"],
  ["/ceph", "infra", "storage"],
  ["/networks", "infra", "network"],
  ["/routers", "infra", "network"],
  ["/floating-ips", "infra", "network"],
  ["/load-balancers", "infra", "network"],
  ["/sdn", "infra", "network"],
  ["/networks/topology", "infra", "network"],
  ["/security-groups", "infra", "securityGroups"],
  ["/security-groups/web", "infra", "securityGroups"],
  ["/ha-groups", "infra", "availability"],
  ["/ha-checks", "infra", "availability"],
  ["/placement-rules", "infra", "availability"],
  ["/placement", "infra", "availability"],
  ["/ha-preview", "infra", "availability"],
  ["/backups", "protect", "backups"],
  ["/backups/b1/files", "protect", "backups"],
  ["/backup-jobs", "protect", "backups"],
  ["/backup-stores", "protect", "backups"],
  ["/remotes", "protect", "replication"],
  ["/remotes/dr", "protect", "replication"],
  ["/remotes/-manage", "protect", "replication"],
  ["/dr-plans", "protect", "replication"],
  ["/dr-plans/site-b", "protect", "replication"],
  ["/dr-runs/r1", "protect", "replication"],
  ["/migrations", "vms", "migrate"],
  ["/migrations/-new", "vms", "migrate"],
  ["/migrations/sources", "vms", "migrate"],
  ["/imports", "vms", "migrate"],
  ["/imports/esxi-1", "vms", "migrate"],
  ["/vmware-migrations", "vms", "migrate"],
  ["/vmware-migrations/-new", "vms", "migrate"],
  ["/vmware-migrations/wave1", "vms", "migrate"],
  ["/vm-exports", "vms", "migrate"],
  ["/history", "overview", "activity"],
  ["/apply-sets", "overview", "activity"],
  ["/apply-sets/web-prod", "overview", "activity"],
  ["/audit", "overview", "activity"],
  ["/settings", "admin", "settings"],
  ["/settings/notifications/", "admin", "settings"],
  ["/settings/security", "admin", "settings"],
  ["/settings/certificates", "admin", "settings"],
  ["/settings/users", "admin", "users"],
  ["/settings/groups", "admin", "users"],
  ["/settings/roles", "admin", "users"],
  ["/settings/menus", "admin", "users"],
  ["/settings/permissions", "admin", "users"],
  ["/settings/realms", "admin", "users"],
  ["/settings/license", "admin", "settings"],
  ["/settings/tokens", "account", "tokens"],
  ["/settings/account", "account", "account"],
])("puts %s in %s › %s", (pathname, groupId, itemId) => {
  const hit = navOf(pathname)!;
  expect(hit.group.id).toBe(groupId);
  expect(hit.item.id).toBe(itemId);
});

it("knows nothing of unknown pages", () => {
  expect(navOf("/somewhere")).toBeNull();
  expect(navOf("/vmsx")).toBeNull();
  expect(crumbsOf("/somewhere", gate("admin"), t)).toEqual([]);
});

it("shows the console full width", () => {
  expect(isFullWidth("/vms/web/console")).toBe(true);
  // 원격 들어가기의 콘솔(계획 90-4)
  expect(isFullWidth("/fleet/c/b/vms/web/console")).toBe(true);
  expect(isFullWidth("/fleet/c/b/vms/web")).toBe(false);
  expect(isFullWidth("/vms/web")).toBe(false);
  expect(isFullWidth("/vms/console")).toBe(false);
});

it("redirects every old address that no longer has a page to a page that exists", () => {
  for (const { from, to: target } of LEGACY_REDIRECTS) {
    // 쿼리는 경로가 아니다(`/migrations?source=vmware`).
    const to = target.split("?")[0]!;
    expect(routeOf(to)).not.toBe("*");
    expect(navOf(to)).not.toBeNull();
    // 옛 주소는 넘기기 경로다(화면이 아니다).
    expect(routeOf(from)).toBe(from.slice(1));
  }
  // 원격 클러스터 관리(예전 설정 › 원격 클러스터, 그 뒤 복제·재해 복구의 탭)는 전체 클러스터의 연결 탭이 되었다(계획 90).
  expect(LEGACY_REDIRECTS).toContainEqual({ from: "/settings/remotes", to: "/fleet/connections" });
  expect(LEGACY_REDIRECTS).toContainEqual({ from: "/remotes/-manage", to: "/fleet/connections" });
  expect(LEGACY_REDIRECTS.map((r) => r.from)).toEqual(
    expect.arrayContaining(["/infra", "/protect"]),
  );
  // 종류별 폴더 보기(계획 62)는 통합 폴더 화면을 그 종류로 거른 것이 되었다(계획 83). 상세 `/:id`는 `FolderRedirect`다.
  expect(LEGACY_REDIRECTS).toEqual(
    expect.arrayContaining([
      { from: "/vm-folders", to: "/inventory?kind=vm" },
      { from: "/network-folders", to: "/inventory?kind=network" },
      { from: "/storage-folders", to: "/inventory?kind=storage" },
    ]),
  );
  for (const path of LEGACY_FOLDER_PATHS) {
    expect(routeOf(`${path}/f1`)).toBe(`${path.slice(1)}/:id`);
  }
});

it("shows every item but the hidden create page to admins", () => {
  for (const group of GROUPS) {
    expect(visibleItems(group, gate("admin"))).toEqual(group.items.filter((i) => !i.hidden));
  }
  // VM 만들기는 메뉴 항목이 아니다(계획 80 — "+ 만들기"·VM 목록·⌘K). 그 화면에서는 "가상 머신"이 지금 항목이다.
  const create = allItems.find((i) => i.id === "create")!;
  expect(create).toMatchObject({ hidden: true, parent: "vms" });
  expect(
    isCurrentItem(
      navOf("/vms/-new"),
      allItems.find((i) => i.id === "vms")!,
    ),
  ).toBe(true);
  expect(
    isCurrentItem(
      navOf("/vms/-new"),
      allItems.find((i) => i.id === "templates")!,
    ),
  ).toBe(false);
});

it.each(["operator", "viewer"] as const)("hides admin-only items from %s", (role) => {
  const items = Object.fromEntries(
    visibleGroups(gate(role)).map((g) => [g.id, visibleItems(g, gate(role)).map((i) => i.id)]),
  );
  expect(items.admin).toEqual(["fleet", "settings"]);
  // 원격 클러스터 상태·전체 클러스터는 누구나 읽고, 연결(관리) 탭은 admin만이다.
  const remotes = allItems.find((i) => i.id === "replication")!;
  expect(itemHome(remotes, gate(role))).toBe("/remotes");
  const fleet = allItems.find((i) => i.id === "fleet")!;
  expect(itemHome(fleet, gate(role))).toBe("/fleet");
  expect(
    pageVisible(
      fleet.pages.find((p) => p.to === "/fleet/connections")!,
      gate(role),
    ),
  ).toBe(false);
  // 설정의 알림·보안 탭은 admin만이다.
  const settings = allItems.find((i) => i.id === "settings")!;
  expect(settings.pages.filter((p) => pageVisible(p, gate(role))).map((p) => p.to)).toEqual([
    "/settings",
    // 설정의 장(계획 110-9 — 업데이트는 계획 118)은 일반처럼 설정을 읽는 누구나
    "/settings/updates",
    "/settings/ha",
    "/settings/resources",
    // 라이선스는 설정을 읽는 누구나(바꾸기만 admin)
    "/settings/license",
    "/settings/hardening",
    "/settings/certificates",
    // 키 공급자(계획 103)는 `cluster.read`로 읽는다(바꾸기만 admin)
    "/settings/key-providers",
    // 보안 점검(계획 104)은 설정을 읽는 누구나(VM 항목은 볼 수 있는 VM만)
    "/security",
  ]);
});

it("lets only users who may create a VM somewhere open the create page", () => {
  const create = allItems.find((i) => i.id === "create")!;
  expect(hitVisible(navOf("/vms/-new/builder")!, gate("viewer"))).toBe(false);
  expect(hitVisible(navOf("/vms/-new")!, FOLDER_ONLY)).toBe(true);
  expect(create.pages[0]!.anywhere).toBe("vm.create");
});

it("hides root-only pages from folder users", () => {
  const items = Object.fromEntries(
    visibleGroups(FOLDER_ONLY).map((g) => [g.id, visibleItems(g, FOLDER_ONLY).map((i) => i.id)]),
  );
  // 선언 묶음(루트 system.read)·SDN·VMware 원본은 없다.
  // 활동(계획 110-8)에는 시간줄·작업·설정 기록만 — 선언 묶음과 감사(admin)는 없다
  expect(items.overview).toContain("activity");
  const activity = allItems.find((i) => i.id === "activity")!;
  expect(activity.pages.filter((p) => pageVisible(p, FOLDER_ONLY)).map((p) => p.to)).toEqual([
    "/activity",
    "/tasks",
    "/history",
  ]);
  const network = allItems.find((i) => i.id === "network")!;
  expect(network.pages.find((p) => p.to === "/sdn")!).toSatisfy(
    (p: (typeof network.pages)[number]) => !pageVisible(p, FOLDER_ONLY),
  );
  const migrate = allItems.find((i) => i.id === "migrate")!;
  expect(
    pageVisible(
      migrate.pages.find((p) => p.to === "/migrations/sources")!,
      FOLDER_ONLY,
    ),
  ).toBe(false);
  expect(items.admin).toBeUndefined();
});

it.each([
  ["/", [{ label: "Overview" }, { label: "Dashboard" }]],
  [
    "/storage-pools",
    [
      { label: "Infrastructure" },
      { label: "Storage", to: "/storage-pools" },
      { label: "Storage pools" },
    ],
  ],
  ["/inventory", [{ label: "Virtual machines" }, { label: "Workspaces" }]],
  [
    "/capacity-planning",
    [
      { label: "Infrastructure" },
      { label: "Nodes & cluster", to: "/nodes" },
      { label: "Capacity planning" },
    ],
  ],
  // 이웃한 칸의 이름이 같으면 한 번만(계획 85 §3.12): "Virtual machines › Virtual machines › web db"가 아니다
  ["/vms/web%20db/edit", [{ label: "Virtual machines", to: "/vms" }, { label: "web db" }]],
  ["/vms", [{ label: "Virtual machines" }]],
  // "Protection › Backups › Backups"가 아니다(항목과 첫 탭의 이름이 같다)
  ["/backups", [{ label: "Protection" }, { label: "Backups" }]],
  [
    "/backup-jobs",
    [{ label: "Protection" }, { label: "Backups", to: "/backups" }, { label: "Backup schedules" }],
  ],
  // 목차 항목(설정)의 첫 화면은 항목 이름, 다른 화면은 목차 이름
  ["/settings", [{ label: "Administration" }, { label: "Settings" }]],
  [
    "/settings/notifications",
    [
      { label: "Administration" },
      { label: "Settings", to: "/settings" },
      { label: "Notification targets" },
    ],
  ],
  ["/tasks", [{ label: "Overview" }, { label: "Activity", to: "/activity" }, { label: "Tasks" }]],
  ["/vms/-new", [{ label: "Virtual machines" }, { label: "Create VM" }]],
  ["/vms/-new/builder", [{ label: "Virtual machines" }, { label: "Create VM" }]],
  [
    "/placement",
    [
      { label: "Infrastructure" },
      { label: "Availability & placement", to: "/ha-groups" },
      { label: "Optimal placement" },
    ],
  ],
  [
    "/vmware-migrations/wave1",
    [
      { label: "Virtual machines" },
      { label: "Migrate & import", to: "/vmware-migrations" },
      { label: "wave1" },
    ],
  ],
  ["/migrations", [{ label: "Virtual machines" }, { label: "Migrate & import" }]],
  [
    "/migrations/-new",
    [
      { label: "Virtual machines" },
      { label: "Migrate & import", to: "/migrations" },
      { label: "New" },
    ],
  ],
  [
    "/migrations/sources",
    [
      { label: "Virtual machines" },
      { label: "Migrate & import", to: "/migrations" },
      { label: "Source connections" },
    ],
  ],
  ["/settings/tokens", [{ label: "My account" }, { label: "My API tokens" }]],
  // 상세는 목록의 경로 그대로 + 이름(계획 85-4 리뷰 1)
  [
    "/nodes",
    [{ label: "Infrastructure" }, { label: "Nodes & cluster", to: "/nodes" }, { label: "Nodes" }],
  ],
  [
    "/nodes/svc01",
    [
      { label: "Infrastructure" },
      { label: "Nodes & cluster", to: "/nodes" },
      { label: "Nodes", to: "/nodes" },
      { label: "svc01" },
    ],
  ],
  // 원격 들어가기(계획 90-4): 전체 클러스터 › 원격 › 그 화면(링크는 범위 주소)
  [
    "/fleet/c/site%20b/nodes/svc01",
    [
      { label: "Administration" },
      { label: "Fleet", to: "/fleet" },
      { label: "site b", to: "/fleet/c/site%20b" },
      { label: "Nodes & cluster", to: "/fleet/c/site%20b/nodes" },
      { label: "Nodes", to: "/fleet/c/site%20b/nodes" },
      { label: "svc01" },
    ],
  ],
  [
    "/fleet/c/b",
    [
      { label: "Administration" },
      { label: "Fleet", to: "/fleet" },
      { label: "b", to: "/fleet/c/b" },
      { label: "Dashboard" },
    ],
  ],
  [
    "/fleet/search",
    [{ label: "Administration" }, { label: "Fleet", to: "/fleet" }, { label: "Search" }],
  ],
])("builds the breadcrumb of %s", (pathname, crumbs) => {
  expect(crumbsOf(pathname, gate("admin"), t)).toEqual(crumbs);
});

it("finds VMware, OVA, drift and ACME words for the palette", () => {
  const words = (to: string) =>
    t(allItems.flatMap((x) => x.pages).find((p) => p.to === to)!.keywords!);
  // 옛 메뉴 이름(VMware 이전·가져오기(OVA·ESXi))으로도 이전·가져오기를 찾는다(계획 80 §2).
  expect(words("/migrations")).toContain("vcenter");
  expect(words("/migrations")).toContain("ova");
  expect(words("/migrations")).toContain("vmware migration (live)");
  expect(words("/migrations")).toContain("imports (OVA, ESXi)");
  expect(words("/migrations/sources")).toContain("esxi");
  expect(words("/vm-exports")).toContain("ova");
  expect(words("/history")).toContain("drift");
  expect(words("/apply-sets")).toContain("yaml");
  expect(words("/settings/certificates")).toContain("ACME");
});

it("sends the old infrastructure area to the first item the user can see (77-3 review)", () => {
  const infra = LEGACY_REDIRECTS.find((r) => r.from === "/infra")!;
  expect(legacyTarget(infra, gate("admin"))).toBe("/nodes");
  // 노드를 못 읽는 폴더 사용자는 "권한 없음" 대신 스토리지의 첫 화면으로 간다.
  expect(legacyTarget(infra, FOLDER_ONLY)).toBe("/storage-pools");
  const tokens = LEGACY_REDIRECTS.find((r) => r.from === "/tokens")!;
  expect(legacyTarget(tokens, FOLDER_ONLY)).toBe("/settings/tokens");
});

it("knows the old addresses so the shell does not deny them before redirecting", () => {
  // `/settings/remotes`는 `/settings`(설정 읽기) 아래지만 넘기기 경로다.
  expect(navOf("/settings/remotes")?.item.id).toBe("settings");
  expect(isLegacyPath("/settings/remotes")).toBe(true);
  expect(isLegacyPath("/settings/remotes/")).toBe(true);
  expect(isLegacyPath("/settings")).toBe(false);
  expect(isLegacyPath("/remotes/-manage")).toBe(true);
  expect(isLegacyPath("/fleet/connections")).toBe(false);
});

it("shows Folders only to people who can see a folder or read the root", () => {
  const folders = allItems.find((i) => i.id === "folders")!;
  // 폴더 안 VM에만 권한이 있으면 볼 폴더가 없다(빈 트리뿐)
  expect(itemVisible(folders, FOLDER_ONLY)).toBe(false);
  const seesFolder = new Permissions({
    all: false,
    root: [],
    root_contents: [],
    folders: { "00000000-0000-0000-0000-0000000000f1": ["system.read"] },
    contents: {},
    objects: [],
  });
  expect(itemVisible(folders, seesFolder)).toBe(true);
  expect(itemVisible(folders, gate("viewer"))).toBe(true);
});

// 계획 101: 노드 화면은 루트 `cluster.read`이거나 위임받은 노드가 보일 때(메뉴는 `seesNodes`, 주소는 볼 수 있는 폴더)
it("shows the nodes pages to people with delegated nodes", () => {
  const hosts = new Permissions({
    all: false,
    root: [],
    root_contents: [],
    folders: { "00000000-0000-0000-0000-0000000000f2": ["system.read"] },
    contents: { "00000000-0000-0000-0000-0000000000f2": ["system.read", "node.maintain"] },
    objects: [],
  });
  const nodes = navOf("/nodes")!;
  const groups = navOf("/node-groups")!;
  expect(hitVisible(nodes, gate("viewer"))).toBe(true);
  // 주소는 볼 수 있는 폴더가 있으면 연다(서버가 거른 목록)
  expect(hitVisible(nodes, hosts)).toBe(true);
  expect(hitVisible(groups, hosts)).toBe(true);
  expect(hitVisible(nodes, FOLDER_ONLY)).toBe(false);
  // 메뉴는 보일 노드가 있을 때만
  const menu = (sees: boolean) =>
    Object.assign(Object.create(hosts) as Permissions, { seesNodes: () => sees });
  expect(visiblePages(nodes.item, menu(true)).map((p) => p.to)).toEqual(["/nodes", "/node-groups"]);
  expect(itemVisible(nodes.item, menu(false))).toBe(false);
  // 용량 계획·GPU는 루트 `cluster.read` 그대로
  expect(visiblePages(nodes.item, gate("viewer")).map((p) => p.to)).toEqual([
    "/nodes",
    "/capacity-planning",
    "/gpu",
    "/node-groups",
  ]);
});
