import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { InventoryPage } from "@/inventory/InventoryPage";
import { nearestWorkspace, sameSpaceFirst } from "@/inventory/model";
import { expectNoAxeViolations } from "@/test/axe";
import { folder } from "@/test/fixtures";
import { INFRA, PROD, TEAM_A, teamWorld, useFakeInventory } from "@/test/inventory";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => toast.dismiss());

it("adds resources of several kinds to a workspace after a preview", async () => {
  const world = teamWorld();
  world.loses = { "db-02": [{ type: "group", id: "g1", name: "infra-ops", lost_privileges: [] }] };
  useFakeInventory(world);
  const moves: unknown[] = [];
  server.use(
    http.post(apiUrl("/folders/:id/members"), async ({ request, params }) => {
      if (new URL(request.url).searchParams.get("dry_run")) {
        return undefined;
      }
      moves.push({ to: params.id, body: await request.json() });
      return HttpResponse.json({
        items: [
          { kind: "vm", key: "db-02", ok: true },
          { kind: "network", key: "a-backend", ok: true },
        ],
      });
    }),
  );
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${TEAM_A}` });
  await user.click(await screen.findByRole("button", { name: "Add resources" }));
  const dialog = await screen.findByRole("dialog", { name: "Add resources to team-a" });
  const results = within(dialog).getByRole("table", { name: "Resources to add" });
  // 서버가 줄마다 판정한다: 이미 여기 · 권한 없음 · 가능
  await waitFor(() =>
    expect(within(results).getByRole("checkbox", { name: "Choose a-gateway" })).toBeDisabled(),
  );
  expect(within(results).getByRole("checkbox", { name: "Choose locked-vm" })).toBeDisabled();
  expect(within(results).getAllByText("Already here").length).toBeGreaterThan(0);
  expect(within(results).getByText("No permission")).toBeInTheDocument();
  await user.click(within(results).getByRole("checkbox", { name: "Choose db-02" }));
  await user.type(within(dialog).getByRole("searchbox", { name: "Name" }), "backend");
  await user.click(await within(results).findByRole("checkbox", { name: "Choose a-backend" }));
  // 미리 보기: 고른 수(종류별), 할당량 전·후, 권한을 잃는 그룹
  expect(await within(dialog).findByText(/2 chosen — 1 VM · 1 network/)).toBeInTheDocument();
  expect(await within(dialog).findByText(/\/team-a vCPUs: 6 → 10 of 16/)).toBeInTheDocument();
  expect(
    within(dialog).getByText(/group infra-ops will no longer reach db-02/),
  ).toBeInTheDocument();
  await expectNoAxeViolations(dialog);
  await user.click(within(dialog).getByRole("button", { name: "Move 2" }));
  await waitFor(() =>
    expect(moves).toEqual([
      {
        to: TEAM_A,
        body: {
          items: [
            { kind: "vm", key: "db-02" },
            { kind: "network", key: "a-backend" },
          ],
        },
      },
    ]),
  );
});

it("offers only the kinds a single-kind folder takes and creating things in it", async () => {
  useFakeInventory(teamWorld());
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${INFRA}` });
  await user.click(await screen.findByRole("button", { name: "Add resources" }));
  const dialog = await screen.findByRole("dialog", { name: "Add resources to infra" });
  const kinds = within(dialog).getByRole("group", { name: "Show resources of" });
  expect(
    within(kinds)
      .getAllByRole("button")
      .map((b) => b.textContent),
  ).toEqual(["All", "VMs", "Templates"]);
  await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await user.click(screen.getByRole("button", { name: "More actions" }));
  expect(await screen.findByRole("menuitem", { name: "Create a VM here" })).toHaveAttribute(
    "href",
    `/vms/-new?folder=${INFRA}`,
  );
  expect(screen.queryByRole("menuitem", { name: "Create a network here" })).not.toBeInTheDocument();
});

it("puts networks and pools of the same workspace first", () => {
  const folders = [
    folder("team-a", "workspace"),
    folder("prod", "workspace", "team-a"),
    folder("legacy", "vm", "team-a"),
    folder("infra", "vm"),
  ];
  const at = (name: string, where?: string) => ({ name, spec: { folder: where } });
  const nets = [at("ext"), at("b-lan", INFRA), at("a-lan", TEAM_A), at("p-lan", PROD)];
  // legacy(VM 폴더)의 가장 가까운 공간은 team-a — 그 안(하위 공간 포함)의 것이 먼저
  expect(nearestWorkspace(folders, folders[2]!.id)).toBe(TEAM_A);
  expect(sameSpaceFirst(nets, folders, folders[2]!.id).map((n) => n.name)).toEqual([
    "a-lan",
    "p-lan",
    "ext",
    "b-lan",
  ]);
  expect(sameSpaceFirst(nets, folders, INFRA).map((n) => n.name)).toEqual(nets.map((n) => n.name));
});

it("offers to create a pool here only to cluster administrators", async () => {
  const ALICE = {
    user: "00000000-0000-0000-0000-0000000000a1",
    name: "alice",
    role: "none" as const,
  };
  // 공간 위임(풀 설정 권한 포함)이 있어도 풀 만들기는 서버가 클러스터 관리자에게만 허락한다.
  const delegated = [
    "system.read",
    "vm.create",
    "network.config",
    "storage.config",
    "inventory.move",
  ];
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: [],
        root_contents: [],
        folders: { [TEAM_A]: delegated },
        contents: { [TEAM_A]: delegated },
        objects: [],
      }),
    ),
  );
  useFakeInventory(teamWorld());
  const user = userEvent.setup();
  renderPage(<InventoryPage />, {
    path: "/inventory",
    url: `/inventory?folder=${TEAM_A}`,
    as: ALICE,
  });
  await user.click(await screen.findByRole("button", { name: "More actions" }));
  expect(await screen.findByRole("menuitem", { name: "Create a VM here" })).toBeInTheDocument();
  expect(screen.getByRole("menuitem", { name: "Create a network here" })).toBeInTheDocument();
  expect(
    screen.queryByRole("menuitem", { name: "Create a storage pool here" }),
  ).not.toBeInTheDocument();
});

it("offers to create a pool in a workspace to an administrator", async () => {
  useFakeInventory(teamWorld());
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${TEAM_A}` });
  await user.click(await screen.findByRole("button", { name: "More actions" }));
  expect(
    await screen.findByRole("menuitem", { name: "Create a storage pool here" }),
  ).toHaveAttribute("href", `/storage-pools?create=1&folder=${TEAM_A}`);
});

it("asks the server for top-level resources only", async () => {
  useFakeInventory(teamWorld());
  const asked: (string | null)[] = [];
  server.events.on("request:start", ({ request }) => {
    const url = new URL(request.url);
    if (url.pathname.endsWith("/inventory/search")) {
      asked.push(url.searchParams.get("folder"));
    }
  });
  const user = userEvent.setup();
  renderPage(<InventoryPage />, { path: "/inventory", url: `/inventory?folder=${TEAM_A}` });
  await user.click(await screen.findByRole("button", { name: "Add resources" }));
  const dialog = await screen.findByRole("dialog", { name: "Add resources to team-a" });
  const results = within(dialog).getByRole("table", { name: "Resources to add" });
  expect(await within(results).findByText("db-02")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Top level only" }));
  // 서버가 거른다(받은 50줄 안이 아니라) — 폴더 infra에 든 db-02는 빠지고 맨 위의 db-01은 남는다.
  await waitFor(() => expect(within(results).queryByText("db-02")).not.toBeInTheDocument());
  expect(within(results).getByText("db-01")).toBeInTheDocument();
  expect(asked).toContain("root");
  server.events.removeAllListeners();
});
