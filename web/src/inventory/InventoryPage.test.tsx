import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { createMemoryRouter, RouterProvider } from "react-router";
import { toast } from "sonner";

import { InventoryPage } from "@/inventory/InventoryPage";
import { LEGACY_REDIRECTS } from "@/layout/nav";
import { FolderRedirect, Redirect } from "@/layout/Redirect";
import { expectNoAxeViolations } from "@/test/axe";
import { folder, NODE, vm } from "@/test/fixtures";
import { DMZ, INFRA, PROD, TEAM_A, teamWorld, useFakeInventory } from "@/test/inventory";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => toast.dismiss());

const ALICE = {
  user: "00000000-0000-0000-0000-0000000000a1",
  name: "alice",
  role: "none" as const,
};

function open(url = "/inventory") {
  return renderPage(<InventoryPage />, { path: "/inventory", url });
}

const tree = () => screen.findByRole("tree", { name: "Folder tree" });
const names = (el: HTMLElement) =>
  within(el)
    .getAllByRole("treeitem")
    .map((i) => i.firstChild && i.textContent);

it("shows shared and workspaces in one tree with counts, and a workspace's mixed contents", async () => {
  useFakeInventory(teamWorld());
  const user = userEvent.setup();
  const { container } = open();
  const t = await tree();
  // 맨 위 공용(폴더 없는 자원 3), 공간, 그리고 아직 바뀌지 않은 종류 폴더의 묶음(판이 섞인 클러스터 — 계획 102-4)
  await waitFor(() =>
    expect(names(t)).toEqual([
      "Shared3",
      "team-a8",
      "VMs and templates",
      "infra1",
      "Networks",
      "dmz1",
      "Storage pools",
      "ceph",
    ]),
  );
  // 고르면 하위 폴더가 먼저, 그다음 섞인 자원(이 폴더에 바로 든 것)
  await user.click(within(t).getByRole("treeitem", { name: /^team-a/ }));
  expect(await screen.findByRole("heading", { name: "team-a" })).toBeInTheDocument();
  const table = await screen.findByRole("table", { name: "team-a" });
  await waitFor(() =>
    expect(
      within(table)
        .getAllByRole("row")
        .slice(1)
        .map((r) => r.querySelector("td:nth-child(2)")?.textContent),
    ).toEqual([
      "legacy",
      "prod",
      "a-bastion",
      "a-ceph-ssd",
      "a-gateway",
      "a-lan",
      "a-rocky10-base",
      "a-router",
    ]),
  );
  // 이제 트리가 펼쳐져 하위가 보인다.
  expect(names(t)).toContain("prod1");
  expect(within(table).getByRole("link", { name: "a-gateway" })).toHaveAttribute(
    "href",
    "/vms/a-gateway",
  );
  // 종류 칩: 이 폴더에 바로 든 수
  const chips = screen.getByRole("group", { name: "Show resources of" });
  expect(within(chips).getByRole("button", { name: "All 6" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await user.click(within(chips).getByRole("button", { name: "VMs 2" }));
  await waitFor(() =>
    expect(within(table).queryByRole("link", { name: "a-lan" })).not.toBeInTheDocument(),
  );
  // 하위 포함이면 prod의 web과 legacy의 old-app도, 폴더 열과 함께
  await user.click(within(chips).getByRole("button", { name: "Include subfolders" }));
  expect(await within(table).findByRole("link", { name: "web" })).toBeInTheDocument();
  expect(within(table).getByRole("link", { name: "old-app" })).toBeInTheDocument();
  expect(within(table).getByRole("columnheader", { name: "Folder" })).toBeInTheDocument();
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("moves around the tree with the keyboard and finds folders by name", async () => {
  useFakeInventory(teamWorld());
  const user = userEvent.setup();
  open();
  const t = await tree();
  await waitFor(() => expect(names(t)).toContain("infra1"));
  // 거르기 칩은 없다(공간만 있으므로 — 계획 102-4)
  expect(screen.queryByRole("group", { name: "Show folders of" })).not.toBeInTheDocument();
  const items = () => within(t).getAllByRole("treeitem");
  items()[0]!.focus();
  await user.keyboard("{ArrowDown}");
  expect(items()[1]).toHaveFocus();
  await user.keyboard("{ArrowRight}");
  expect(items()[1]).toHaveAttribute("aria-expanded", "true");
  expect(names(t)).toContain("prod1");
  await user.keyboard("{End}");
  expect(items().at(-1)).toHaveFocus();
  await user.keyboard("{Home}{Enter}");
  expect(items()[0]).toHaveAttribute("aria-selected", "true");

  // 이름 찾기: 맞는 폴더와 조상만(공용은 늘 맨 위)
  await user.type(screen.getByRole("searchbox", { name: "Find folders and resources" }), "leg");
  await waitFor(() => expect(names(t)).toEqual(["Shared3", "team-a8", "legacy1"]));
});

it("finds a resource by name from the tree search and opens its folder", async () => {
  useFakeInventory(teamWorld());
  const user = userEvent.setup();
  const { router } = open();
  await tree();
  await user.type(screen.getByRole("searchbox", { name: "Find folders and resources" }), "db-0");
  const hits = await screen.findByRole("list", { name: "Resources found" });
  await user.click(within(hits).getByRole("button", { name: /db-02/ }));
  await waitFor(() => expect(router.state.location.search).toContain(`folder=${INFRA}`));
  expect(router.state.location.search).toContain("hl=");
  expect(await screen.findByRole("heading", { name: "infra" })).toBeInTheDocument();
});

it("lists only what a folder user can see and hides admin actions", async () => {
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: { [PROD]: ["system.read"] },
        contents: { [PROD]: ["system.read", "vm.power"] },
        objects: [],
      }),
    ),
  );
  // 서버는 alice가 볼 수 있는 것만 준다.
  const world = teamWorld();
  useFakeInventory({
    ...world,
    folders: world.folders.filter((f) => f.id === PROD),
    items: world.items.filter((i) => i.folder === PROD),
  });
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: "/inventory", as: ALICE });
  const t = await tree();
  // 부모(team-a)를 볼 수 없으니 prod는 맨 위 공간이다.
  await waitFor(() => expect(names(t)).toEqual(["Shared", "prod1"]));
  expect(screen.queryByRole("button", { name: "New workspace" })).not.toBeInTheDocument();
  await user.click(within(t).getByRole("treeitem", { name: /^prod/ }));
  expect(await screen.findByRole("link", { name: "web" })).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Add resources" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "New folder" })).not.toBeInTheDocument();
  // 권한을 줄 수 없으니 옆 칸은 요약부터, 기록 탭은 없다.
  const tabs = screen.getByRole("tablist", { name: "Folder details" });
  expect(within(tabs).getByRole("tab", { name: "Summary" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  expect(within(tabs).queryByRole("tab", { name: "History" })).not.toBeInTheDocument();
});

it("creates a workspace and a workspace inside it", async () => {
  const world = useFakeInventory(teamWorld());
  const created: unknown[] = [];
  server.use(
    http.post(apiUrl("/folders"), async ({ request }) => {
      const body = (await request.json()) as { name: string; kind: "vm"; parent?: string };
      created.push(body);
      const f = folder(body.name, body.kind, undefined);
      world.folders.push({
        ...f,
        spec: { ...f.spec, ...(body.parent && { parent: body.parent }) },
      });
      return HttpResponse.json(f, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  open(`/inventory?folder=${TEAM_A}`);
  await user.click(await screen.findByRole("button", { name: "New folder" }));
  // 단추에 붙은 빠른 카드: 부모는 지금 자리(자동 칩), 종류는 칩 뒤에
  const card = await screen.findByRole("form", { name: "Create a folder" });
  expect(
    within(card).getByRole("button", { name: /^In: .* \(auto: Where you are now\)$/ }),
  ).toBeInTheDocument();
  // 공간 안에는 공간만(계획 102-4) — 종류 고르기가 없다
  expect(within(card).queryByRole("button", { name: /^Type/ })).not.toBeInTheDocument();
  await user.type(within(card).getByLabelText("Name"), "dev{Enter}");
  await waitFor(() =>
    expect(created).toEqual([{ name: "dev", kind: "workspace", parent: TEAM_A }]),
  );
  // 하나 더: 카드는 열린 채 비워진다
  expect(within(card).getByLabelText("Name")).toHaveValue("");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("form", { name: "Create a folder" })).toBeNull());
  await user.click(screen.getByRole("button", { name: "New workspace" }));
  const space = await screen.findByRole("form", { name: "Create a workspace" });
  expect(within(space).queryByRole("button", { name: /^Type/ })).not.toBeInTheDocument();
  await user.type(within(space).getByLabelText("Name"), "team-b{Enter}");
  await waitFor(() => expect(created).toContainEqual({ name: "team-b", kind: "workspace" }));
});

it("converts a top-level kind folder into a workspace", async () => {
  useFakeInventory(teamWorld());
  const patched: unknown[] = [];
  server.use(
    http.patch(apiUrl("/folders/:id"), async ({ request, params }) => {
      patched.push({ id: params.id, body: await request.json() });
      return HttpResponse.json(folder("infra", "workspace"));
    }),
  );
  const user = userEvent.setup();
  open(`/inventory?folder=${INFRA}`);
  await user.click(await screen.findByRole("button", { name: "More actions" }));
  await user.click(await screen.findByRole("menuitem", { name: "Convert to workspace" }));
  const dialog = await screen.findByRole("dialog", { name: "Convert infra to a workspace?" });
  await user.click(within(dialog).getByRole("button", { name: "Convert to workspace" }));
  await waitFor(() => expect(patched).toEqual([{ id: INFRA, body: { kind: "workspace" } }]));
});

// 계획 205: 켜기 전에 옮겨질 VM을 보이고, 공간 밖으로 옮기면 요구가 없어짐을 알린다
it("requires trusted hosts for a workspace and shows the VMs that will move", async () => {
  const node = { ...NODE, status: { ...NODE.status, features: ["trust-placement"] } };
  const running = (name: string, on: string, where: string) => {
    const v = vm(name, "running");
    return { ...v, spec: { ...v.spec, node: on, folder: where } };
  };
  mockLists({
    node: [node],
    vm: [running("web", "bad", PROD), running("ok", "good", PROD), running("db", "bad", INFRA)],
  });
  const world = teamWorld();
  useFakeInventory(world);
  const patched: unknown[] = [];
  const view = (id: string, verdict: string) => ({
    id,
    node: `node-${id}`,
    mode: "audit",
    verdict,
  });
  server.use(
    http.get(apiUrl("/node-trust"), () =>
      HttpResponse.json({
        mode: "audit",
        items: [view("bad", "unapproved"), view("good", "trusted")],
      }),
    ),
    http.patch(apiUrl("/folders/:id"), async ({ request, params }) => {
      patched.push({ id: params.id, body: await request.json() });
      return HttpResponse.json(folder("team-a", "workspace"));
    }),
  );
  const user = userEvent.setup();
  open(`/inventory?folder=${TEAM_A}`);
  await user.click(await screen.findByRole("button", { name: "More actions" }));
  await user.click(await screen.findByRole("menuitem", { name: "Use trusted hosts only" }));
  const dialog = await screen.findByRole("dialog", {
    name: "Run the VMs of team-a on trusted hosts only?",
  });
  expect(await within(dialog).findByText("web (node-bad)")).toBeInTheDocument();
  expect(within(dialog).getAllByRole("listitem")).toHaveLength(1);
  await user.click(within(dialog).getByRole("button", { name: "Use trusted hosts only" }));
  await waitFor(() => expect(patched).toEqual([{ id: TEAM_A, body: { trusted_hosts: true } }]));
});

it("says when a move leaves a workspace that requires trusted hosts", async () => {
  const world = teamWorld();
  world.folders[0] = folder("team-a", "workspace", undefined, { trusted_hosts: true });
  useFakeInventory(world);
  const user = userEvent.setup();
  open(`/inventory?folder=${TEAM_A}`);
  await user.click(await screen.findByRole("checkbox", { name: "Select a-gateway" }));
  await user.click(
    within(screen.getByRole("region", { name: "Bulk actions" })).getByRole("button", {
      name: /Move to folder/,
    }),
  );
  const dialog = await screen.findByRole("dialog", { name: "Move 1 item to a folder" });
  const to = within(dialog).getByLabelText("Destination folder");
  await user.selectOptions(to, PROD);
  await waitFor(() => expect(within(dialog).queryByRole("note")).not.toBeInTheDocument());
  await user.selectOptions(to, INFRA);
  expect(await within(dialog).findByRole("note")).toHaveTextContent(
    "1 VM leaves a folder that requires trusted hosts",
  );
});

it("says when moving a folder leaves a workspace that requires trusted hosts", async () => {
  const world = teamWorld();
  world.folders[0] = folder("team-a", "workspace", undefined, { trusted_hosts: true });
  useFakeInventory(world);
  const user = userEvent.setup();
  open(`/inventory?folder=${PROD}`);
  await user.click(await screen.findByRole("button", { name: "More actions" }));
  await user.click(await screen.findByRole("menuitem", { name: /Move/ }));
  const dialog = await screen.findByRole("dialog");
  expect(await within(dialog).findByRole("note")).toHaveTextContent(
    "The folder leaves a parent that requires trusted hosts",
  );
});

it("asks with a preview before moving rows dropped on a tree folder", async () => {
  const world = teamWorld();
  world.loses = {
    "db-01": [
      { type: "group", id: "g1", name: "infra-ops", lost_privileges: ["system.read", "vm.power"] },
    ],
  };
  useFakeInventory(world);
  const moved: unknown[] = [];
  server.use(
    http.post(apiUrl("/folders/:id/members"), async ({ request, params }) => {
      if (new URL(request.url).searchParams.get("dry_run")) {
        return undefined;
      }
      moved.push({ to: params.id, body: await request.json() });
      return HttpResponse.json({ items: [{ kind: "vm", key: "db-01", ok: true }] });
    }),
  );
  const user = userEvent.setup();
  open(`/inventory?folder=root-vm`);
  const row = (await screen.findByRole("link", { name: "db-01" })).closest("tr")!;
  const t = await tree();
  const target = within(t).getByRole("treeitem", { name: /^team-a/ });
  const data = new Map<string, string>();
  const dataTransfer = {
    setData: (k: string, v: string) => data.set(k, v),
    getData: (k: string) => data.get(k),
    get types() {
      return [...data.keys()];
    },
    effectAllowed: "",
    dropEffect: "",
  };
  fireEvent.dragStart(row, { dataTransfer });
  fireEvent.dragOver(target, { dataTransfer });
  fireEvent.drop(target, { dataTransfer });
  const dialog = await screen.findByRole("dialog", { name: "Move 1 item to a folder" });
  expect(within(dialog).getByLabelText("Destination folder")).toHaveValue(TEAM_A);
  // 미리 보기: team-a 할당량 vCPU 6 → 10 / 16, 권한을 잃는 그룹
  expect(await within(dialog).findByText(/\/team-a vCPUs: 6 → 10 of 16/)).toBeInTheDocument();
  expect(
    // 잃는 권한도 사람 말로(서버 `lost_privileges`)
    within(dialog).getByText(
      /group infra-ops \(View, Start and stop VMs\) will no longer reach db-01/,
    ),
  ).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Move 1" }));
  await waitFor(() =>
    expect(moved).toEqual([{ to: TEAM_A, body: { items: [{ kind: "vm", key: "db-01" }] } }]),
  );
});

it("refuses a move that would exceed a quota", async () => {
  const world = teamWorld();
  world.folders[0] = folder("team-a", "workspace", undefined, { quota: { vcpus: 4 } });
  useFakeInventory(world);
  const user = userEvent.setup();
  open(`/inventory?folder=root-vm`);
  await user.click(await screen.findByRole("checkbox", { name: "Select db-01" }));
  await user.click(
    within(screen.getByRole("region", { name: "Bulk actions" })).getByRole("button", {
      name: /Move to folder/,
    }),
  );
  const dialog = await screen.findByRole("dialog", { name: "Move 1 item to a folder" });
  await user.selectOptions(within(dialog).getByLabelText("Destination folder"), TEAM_A);
  expect(await within(dialog).findByText(/over the limit/)).toBeInTheDocument();
  expect(within(dialog).getByRole("alert")).toHaveTextContent("A quota would be exceeded");
  expect(within(dialog).getByRole("button", { name: "Move 1" })).toBeDisabled();
});

it("draws only the visible rows of a very large tree and still reaches the end by keyboard", async () => {
  const many = Array.from({ length: 2000 }, (_, i) => folder(`f${String(i).padStart(4, "0")}`));
  useFakeInventory({ folders: many, items: [] });
  const user = userEvent.setup();
  open();
  const t = await tree();
  await waitFor(() => expect(within(t).getAllByRole("treeitem").length).toBeGreaterThan(10));
  expect(within(t).getAllByRole("treeitem").length).toBeLessThan(200);
  within(t).getAllByRole("treeitem")[0]!.focus();
  await user.keyboard("{End}");
  await waitFor(() => expect(document.activeElement).toHaveTextContent("f1999"));
  const last = document.activeElement as HTMLElement;
  // 형제 기준 자리(가상화로 일부만 그려도)
  expect(last).toHaveAttribute("aria-posinset", "2000");
  expect(last).toHaveAttribute("aria-setsize", "2000");

  // 마우스로 맨 위로 스크롤해도 초점 줄은 그려 둔다(지우면 초점이 body로 빠진다).
  const scroller = t.parentElement!;
  scroller.scrollTop = 0;
  fireEvent.scroll(scroller);
  await waitFor(() =>
    expect(within(t).getByRole("treeitem", { name: /^f0000/ })).toBeInTheDocument(),
  );
  expect(last).toBeInTheDocument();
  expect(document.activeElement).toBe(last);
  // 그 사이 빈 줄 자리는 32px씩 그대로
  const items = within(t).getAllByRole("treeitem");
  expect(items.at(-1)).toBe(last);
  // 줄 차례: 클러스터 0, 묶음 1, fNNNN은 NNNN + 2 — 창의 끝 줄과 f1999(2001) 사이에 빠진 줄 수만큼
  const before = Number(/f(\d{4})/.exec(items.at(-2)!.textContent ?? "")![1]) + 2;
  expect(last.style.marginTop).toBe(`${(2001 - before - 1) * 32}px`);
});

it("keeps section labels exactly one row tall so the virtual rows line up", async () => {
  useFakeInventory(teamWorld());
  open();
  const t = await tree();
  const section = await within(t).findByRole("treeitem", { name: /^VMs and templates/ });
  expect(section.className).toMatch(/\bh-8\b/);
  expect(section.className).not.toMatch(/\b-?m[tby]?-\d/);
  // 맨 위 단계의 형제: 공용 + 공간 team-a + 묶음 셋
  expect(section).toHaveAttribute("aria-posinset", "3");
  expect(section).toHaveAttribute("aria-setsize", "5");
});

it("still shows a folder from an old address", async () => {
  useFakeInventory(teamWorld());
  open(`/inventory?folder=${DMZ}&tab=quota`);
  expect(await screen.findByRole("heading", { name: "dmz" })).toBeInTheDocument();
  // 할당량 탭이 있는 종류(네트워크 폴더)
  expect(screen.getByRole("tab", { name: "Quota" })).toHaveAttribute("aria-selected", "true");
});

it.each([
  ["/vm-folders/f1?tab=permissions", "?folder=f1&tab=permissions"],
  ["/network-folders/f2?tab=contents", "?folder=f2"],
  ["/storage-folders/f3", "?folder=f3"],
  ["/vm-folders/root", "?folder=root-vm"],
  ["/network-folders/root?tab=permissions", "?folder=root-network&tab=permissions"],
])("sends the old folder page %s to the folders screen", async (url, search) => {
  const router = createMemoryRouter(
    [
      { path: "/:kind/:id", element: <FolderRedirect /> },
      { path: "/inventory", element: <p>folders</p> },
    ],
    { initialEntries: [url] },
  );
  render(<RouterProvider router={router} />);
  expect(await screen.findByText("folders")).toBeInTheDocument();
  expect(router.state.location.search).toBe(search);
});

it("opens shared for a resource in a folder you cannot see", async () => {
  // db-02는 infra에 들었지만 이 사람은 infra를 볼 수 없다(목록에 없음).
  const world = teamWorld();
  useFakeInventory({ ...world, folders: world.folders.filter((f) => f.id !== INFRA) });
  const user = userEvent.setup();
  const { router } = open();
  await tree();
  await user.type(screen.getByRole("searchbox", { name: "Find folders and resources" }), "db-02");
  const hits = await screen.findByRole("list", { name: "Resources found" });
  await user.click(within(hits).getByRole("button", { name: /db-02/ }));
  await waitFor(() => expect(router.state.location.search).toContain("hl="));
  expect(router.state.location.search).not.toContain("folder=");
  expect(await screen.findByRole("heading", { name: "Shared", level: 2 })).toBeInTheDocument();
  const table = await screen.findByRole("table", { name: "Shared" });
  expect(await within(table).findByRole("link", { name: "db-02" })).toBeInTheDocument();
});

// 계획 102-4: 공용 — 어느 공간에도 들지 않은 모든 종류의 자원, 보안 그룹 칩
it("lists every kind of resource outside workspaces under shared", async () => {
  const world = teamWorld();
  world.items.push({
    kind: "security-group",
    id: "019a0f3c-0000-7000-800c-0000000000f1",
    name: "sg-web",
    summary: {},
  });
  // 사용량이 0인 버킷과 아직 재지 않은 공유 폴더도 상한을 보인다.
  world.items.push(
    {
      kind: "s3-bucket",
      id: "019a0f3c-0000-7000-800c-0000000000f2",
      name: "zz-bucket",
      summary: { used_bytes: 0, capacity_bytes: 1024 ** 3 },
    },
    {
      kind: "shared-folder",
      id: "019a0f3c-0000-7000-800c-0000000000f3",
      name: "zz-files",
      summary: { capacity_bytes: 2 * 1024 ** 3 },
    },
  );
  useFakeInventory(world);
  const user = userEvent.setup();
  open();
  expect(await screen.findByRole("heading", { name: "Shared", level: 2 })).toBeInTheDocument();
  expect(
    screen.getByText(/Every workspace member can see and use shared networks/),
  ).toBeInTheDocument();
  const table = await screen.findByRole("table", { name: "Shared" });
  await waitFor(() =>
    expect(
      within(table)
        .getAllByRole("row")
        .slice(1)
        .map((r) => r.querySelector("td:nth-child(2)")?.textContent),
    ).toEqual(["ceph-hdd", "db-01", "locked-vm", "sg-web", "zz-bucket", "zz-files"]),
  );
  expect(within(table).getByRole("row", { name: /zz-bucket/ })).toHaveTextContent("0 B / 1 GiB");
  expect(within(table).getByRole("row", { name: /zz-files/ })).toHaveTextContent("— / 2 GiB");
  const chips = screen.getByRole("group", { name: "Show resources of" });
  await user.click(within(chips).getByRole("button", { name: "Security groups 1" }));
  await waitFor(() =>
    expect(within(table).queryByRole("link", { name: "db-01" })).not.toBeInTheDocument(),
  );
  expect(within(table).getByText("sg-web")).toBeInTheDocument();
});

it.each([
  ["/vm-folders?folder=root", "?kind=vm&folder=root-vm"],
  ["/network-folders?folder=root", "?kind=network&folder=root-network"],
])("sends the old folder list root %s to the top of its kind", async (url, search) => {
  const redirect = LEGACY_REDIRECTS.find((r) => r.from === url.split("?")[0])!;
  const { router } = renderPage(<Redirect redirect={redirect} />, { path: redirect.from, url });
  expect(await screen.findByText("moved")).toBeInTheDocument();
  expect(router.state.location.pathname).toBe("/inventory");
  expect(router.state.location.search).toBe(search);
});

// 계획 101: 호스트 폴더 — 트리의 "호스트" 묶음, 노드(상태·CPU·메모리)와 노드 그룹(멤버 수) 줄
it("shows host folders with their nodes and node groups", async () => {
  const world = teamWorld();
  world.folders.push(folder("rack-a", "host"));
  const RACK = world.folders.at(-1)!.id;
  world.items.push(
    {
      kind: "node",
      id: "019a0f3c-0000-7000-800c-0000000000e1",
      name: "svc01",
      folder: RACK,
      summary: { state: "maintenance", vcpus: 4, memory_mib: 8192 },
    },
    {
      kind: "node-group",
      id: "019a0f3c-0000-7000-800c-0000000000e2",
      name: "gpu-nodes",
      folder: RACK,
      summary: { members: 2 },
    },
  );
  useFakeInventory(world);
  open(`/inventory?folder=${RACK}`);
  const t = await tree();
  await waitFor(() => expect(names(t)).toContain("Hosts"));
  expect(names(t)).toContain("rack-a");
  expect(await screen.findByRole("heading", { name: "rack-a" })).toBeInTheDocument();
  expect(screen.getByText("Host folder")).toBeInTheDocument();
  const table = await screen.findByRole("table", { name: "rack-a" });
  const node = (await within(table).findByRole("link", { name: "svc01" })).closest("tr")!;
  expect(within(table).getByRole("link", { name: "svc01" })).toHaveAttribute(
    "href",
    "/nodes/svc01",
  );
  expect(node).toHaveTextContent("Maintenance");
  expect(node).toHaveTextContent("4 CPUs · 8 GiB");
  const group = within(table).getByText("gpu-nodes").closest("tr")!;
  expect(group).toHaveTextContent("Node group");
  expect(group).toHaveTextContent("2 members");
});
