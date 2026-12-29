import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Principal } from "@/api/types";
import {
  balanceErrors,
  balanceForm,
  balancePatch,
  type StorageBalanceStatus,
} from "@/storage/balance/balance";
import { PoolsPage } from "@/storage/PoolsPage";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { pool, task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const GIB = 1024 ** 3;
const VIEWER: Principal = { ...ADMIN, name: "view", role: "viewer" };
const GROUPS = [{ name: "ssd", pools: ["a", "b"] }];
const STATUS: StorageBalanceStatus = {
  settings: { mode: "recommend", threshold: 80, days: 14, groups: GROUPS },
  last_run: 1_798_600_000,
  next_run: 1_798_600_900,
  forecast: true,
  groups: [
    {
      name: "ssd",
      places: [
        {
          pool: "p-a",
          pool_name: "a",
          node: "n1",
          ready: true,
          total_bytes: 100 * GIB,
          used_bytes: 90 * GIB,
          after_bytes: 78 * GIB,
          growth_per_day: GIB,
          full_in_days: 10,
          reason: "high",
          short_bytes: 3 * GIB,
          no_room: false,
          blocked: [{ reason: "snapshots", count: 2, bytes: 20 * GIB }],
        },
        {
          pool: "p-b",
          pool_name: "b",
          node: "n1",
          ready: true,
          total_bytes: 100 * GIB,
          used_bytes: 10 * GIB,
          after_bytes: 22 * GIB,
          short_bytes: 0,
          no_room: false,
          blocked: [],
        },
      ],
    },
  ],
  moves: [
    {
      disks: [
        { volume: "v-os", name: "web-os", bytes: 4 * GIB },
        { volume: "v-data", name: "web-data", bytes: 8 * GIB },
      ],
      vm_name: "web",
      from_pool: "a",
      to_pool: "b",
      node: "n1",
      live: true,
      splits_vm: false,
      declared: false,
      from_before: 900,
      from_after: 780,
      to_before: 100,
      to_after: 220,
    },
  ],
  hidden_moves: 0,
};

const SETTINGS = (balance?: object) => ({
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 3,
  labels: {},
  spec: balance ? { storage_balance: balance } : {},
  status: {},
});

function open(status: StorageBalanceStatus, principal = ADMIN) {
  mockLists({ "storage-pool": [pool("a"), pool("b"), pool("c"), pool("bk", { backups: true })] });
  server.use(
    http.get(apiUrl("/storage-balance"), () => HttpResponse.json(status)),
    http.get(apiUrl("/settings"), () => HttpResponse.json(SETTINGS({ groups: GROUPS }))),
  );
  return renderPage(<PoolsPage />, { url: "/?tab=balance", as: principal });
}

it("shows the pools of a group and moves the disks of a VM one after another", async () => {
  const moved: unknown[] = [];
  const { container } = open(STATUS);
  server.use(
    http.post(apiUrl("/volumes/:key/move"), async ({ params, request }) => {
      moved.push([params.key, await request.json()]);
      return HttpResponse.json(task(`t-${params.key}`, "volume-move", String(params.key)), {
        status: 202,
      });
    }),
  );
  const group = await screen.findByRole("table", { name: "Group ssd" });
  const a = within(group).getByText("a").closest("tr")!;
  expect(a).toHaveTextContent("High usage");
  expect(a).toHaveTextContent("78 %");
  expect(a).toHaveTextContent("10 days");
  expect(a).toHaveTextContent("3 GiB short even after all moves");
  expect(a).toHaveTextContent("2 disks cannot move (20 GiB): has snapshots 2");
  expect(within(group).getByText("b").closest("tr")!).toHaveTextContent("OK");
  const moves = screen.getByRole("table", { name: "Recommended moves" });
  expect(moves).toHaveTextContent("web-os, web-data");
  expect(moves).toHaveTextContent("90.0% → 78.0%");
  await expectNoAxeViolations(container);
  await userEvent.click(
    within(moves).getByRole("button", { name: "Move web-os, web-data to pool b" }),
  );
  await waitFor(() =>
    expect(moved).toEqual([
      ["v-os", { pool: "b" }],
      ["v-data", { pool: "b" }],
    ]),
  );
});

it("says how to start without a group and hides the actions a viewer cannot use", async () => {
  open({ ...STATUS, settings: {} as StorageBalanceStatus["settings"], groups: [], moves: [] });
  expect(await screen.findByText("No pool groups")).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Settings" })).toBeInTheDocument();
});

it("shows moves without actions to a viewer", async () => {
  open(
    {
      ...STATUS,
      paused: { code: "maintenance", node: "n2" },
      hidden_moves: 1,
    },
    VIEWER,
  );
  const moves = await screen.findByRole("table", { name: "Recommended moves" });
  expect(within(moves).queryByRole("button", { name: /^Move web/ })).toBeNull();
  expect(screen.queryByRole("button", { name: "Settings" })).toBeNull();
  expect(screen.getByText("Node n2 is in maintenance")).toBeInTheDocument();
  expect(screen.getByText("1 moves of disks you cannot see are not listed.")).toBeInTheDocument();
});

it("marks declared disks and names the upgrade that pauses automatic moves", async () => {
  open({
    ...STATUS,
    paused: { code: "upgrading" },
    moves: STATUS.moves.map((m) => ({ ...m, declared: true })),
  });
  const moves = await screen.findByRole("table", { name: "Recommended moves" });
  expect(within(moves).getByText("Declarative")).toBeInTheDocument();
  expect(screen.getByText("A cluster upgrade is not finished")).toBeInTheDocument();
});

it("saves only what changed and keeps a pool in one group", async () => {
  const patches: unknown[] = [];
  open(STATUS);
  server.use(
    http.patch(apiUrl("/settings"), async ({ request }) => {
      patches.push(await request.json());
      return HttpResponse.json(SETTINGS());
    }),
  );
  await screen.findByRole("table", { name: "Group ssd" });
  await userEvent.click(screen.getByRole("button", { name: "Settings" }));
  const sheet = await screen.findByRole("dialog", { name: "Storage balancing settings" });
  await userEvent.selectOptions(within(sheet).getByLabelText("Mode"), "auto");
  await userEvent.click(within(sheet).getByRole("button", { name: "Add group" }));
  const second = within(sheet).getByRole("list", { name: "Pools of group" });
  expect(within(second).getByRole("checkbox", { name: /^a/ })).toBeDisabled();
  expect(within(second).queryByRole("checkbox", { name: /^bk/ })).toBeNull();
  await userEvent.click(within(sheet).getByRole("button", { name: "Save" }));
  expect(await within(sheet).findByRole("alert")).toHaveTextContent("Group names use");
  expect(patches).toEqual([]);
  await userEvent.click(within(sheet).getByRole("button", { name: "Delete group" }));
  await userEvent.click(within(sheet).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(patches).toEqual([{ storage_balance: { mode: "auto" } }]));
});

it("checks the settings like the server", () => {
  const form = balanceForm(undefined);
  expect(form).toEqual({ mode: "recommend", threshold: "80", days: "14", groups: [] });
  expect(balanceErrors(form)).toEqual({});
  expect(balanceErrors({ ...form, threshold: "49", days: "91" })).toEqual({
    threshold: "threshold",
    days: "days",
  });
  const group = (name: string, pools: string[]) => ({ name, pools });
  expect(balanceErrors({ ...form, groups: [group("x", ["a"])] }).groups).toBe("groupPools");
  expect(
    balanceErrors({ ...form, groups: [group("x", ["a", "b"]), group("x", ["c", "d"])] }).groups,
  ).toBe("groupName");
  expect(balancePatch({ ...form, days: "0" }, form)).toEqual({ days: 0 });
});
