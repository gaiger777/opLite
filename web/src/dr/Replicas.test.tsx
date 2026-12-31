import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { RecoveryPlanSpec, VmReplica } from "@/dr/api";
import { forgetPlanEdits } from "@/dr/edits";
import { NewPlanPage, PlanPage } from "@/dr/PlanPage";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, create, openPanel } from "@/test/composer";
import { DR_NODE, plan, PLAN_ID, replica, report } from "@/test/dr";
import { pool, remote, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const REPLICATION = {
  interval_secs: 300,
  keep: { last: 6, hourly: 24, daily: 0 },
  quiesce: true,
} as const;

beforeEach(() => forgetPlanEdits());

function setup(replicas: VmReplica[], spec: Partial<RecoveryPlanSpec> = {}) {
  mockLists({
    node: [DR_NODE],
    "storage-pool": [pool("local")],
    vm: [vm("db1", "stopped"), vm("web1", "running")],
  });
  const view = plan("web-tier", { spec: { replication: REPLICATION, ...spec } });
  server.use(
    http.get(apiUrl("/dr-plans/web-tier"), () => HttpResponse.json(view)),
    http.get(apiUrl(`/dr-plans/${PLAN_ID}`), () => HttpResponse.json(view)),
    http.get(apiUrl("/dr-plans/web-tier/report"), () => HttpResponse.json(report())),
    http.get(apiUrl(`/dr-plans/${PLAN_ID}/runs`), () =>
      HttpResponse.json({ revision: 1, items: [] }),
    ),
    http.get(apiUrl("/dr-replicas"), () => HttpResponse.json({ revision: 1, items: replicas })),
    http.get(apiUrl("/remotes"), () => HttpResponse.json({ revision: 1, items: [remote("prod")] })),
    http.get(apiUrl("/remotes/prod/api/vms"), () =>
      HttpResponse.json({ revision: 1, items: [vm("db1", "running"), vm("app1", "running")] }),
    ),
  );
}

/** 복제에 보낸 동작을 `POST <복제 id>/<동작><질의>`로 모은다. */
function actions(): string[] {
  const sent: string[] = [];
  server.use(
    http.post(apiUrl("/dr-replicas/:key/actions/:action"), ({ request, params }) => {
      sent.push(`${String(params.action)}${new URL(request.url).search}`);
      return HttpResponse.json(replica("db1"));
    }),
  );
  return sent;
}

const page = (tab = "") =>
  renderPage(<PlanPage />, { path: "/dr-plans/:name", url: `/dr-plans/web-tier${tab}` });

it("shows each replica's state, why it is not healthy, and its points", async () => {
  const user = userEvent.setup();
  setup([
    replica("db1"),
    replica("web1", { status: { failures: 2, error: "connection refused" } }),
    replica("web2", { spec: { paused: true }, status: { points: [] } }),
  ]);
  const { container } = page();
  const table = await screen.findByRole("table", { name: /Continuous replication/ });
  const row = (name: string) => within(table).getByRole("row", { name: new RegExp(`^${name}`) });
  expect(row("db1")).toHaveTextContent("Healthy");
  expect(row("db1")).toHaveTextContent("4s · 12");
  expect(row("web1")).toHaveTextContent("Retrying");
  expect(row("web1")).toHaveTextContent("connection refused");
  expect(row("web2")).toHaveTextContent("Paused");
  await user.hover(within(row("web2")).getByText("Paused"));
  expect(await screen.findByRole("tooltip")).toHaveTextContent(/no new recovery points/);
  await expectNoAxeViolations(container);

  await user.click(within(row("db1")).getByRole("button", { name: "2 points" }));
  const points = await screen.findByRole("dialog", { name: "Recovery points of db1" });
  const rows = within(points).getAllByRole("row");
  // 최신이 먼저다
  expect(rows[1]).toHaveTextContent("Crash-consistent");
  expect(rows[2]).toHaveTextContent("File-system-consistent");
  expect(rows[2]).toHaveTextContent("Unusual change");
});

it("syncs now, pauses and resumes", async () => {
  const user = userEvent.setup();
  setup([replica("db1"), replica("web1", { spec: { paused: true } })]);
  const sent = actions();
  page();
  await user.click(await screen.findByRole("button", { name: "Actions for db1" }));
  await user.click(await screen.findByRole("menuitem", { name: "Sync now" }));
  await waitFor(() => expect(sent).toEqual(["sync"]));
  await user.click(await screen.findByRole("button", { name: "Actions for web1" }));
  expect(screen.queryByRole("menuitem", { name: "Pause" })).not.toBeInTheDocument();
  await user.click(await screen.findByRole("menuitem", { name: "Resume replication" }));
  await waitFor(() => expect(sent).toEqual(["sync", "resume"]));
});

it("asks for the VM name before replicating over a recovered VM", async () => {
  const user = userEvent.setup();
  const old = vm("db1", "stopped");
  setup([
    replica("db1", {
      spec: { paused: true },
      status: {
        phase: "recovered",
        failover: { vm: old.id, point: "019a0f3c-0000-7000-8197-000000000002" },
      },
    }),
  ]);
  const sent = actions();
  page();
  await user.click(await screen.findByRole("button", { name: "Actions for db1" }));
  await user.click(await screen.findByRole("menuitem", { name: "Resume replication" }));
  const ask = await screen.findByRole("alertdialog");
  expect(ask).toHaveTextContent("VM deleted on this cluster, with its disks overwritten: db1");
  const go = within(ask).getByRole("button", { name: "Delete VM and resume" });
  expect(go).toBeDisabled();
  await user.type(within(ask).getByRole("textbox"), "db1");
  await user.click(go);
  await waitFor(() => expect(sent).toEqual(["resume?overwrite=true"]));
});

it("offers no actions to viewers", async () => {
  setup([replica("db1")]);
  renderPage(<PlanPage />, {
    path: "/dr-plans/:name",
    url: "/dr-plans/web-tier",
    as: { ...ADMIN, role: "viewer" as const },
  });
  await screen.findByRole("table", { name: /Continuous replication/ });
  expect(screen.queryByRole("button", { name: "Actions for db1" })).not.toBeInTheDocument();
});

it("keeps the replication settings when saving, and asks before losing recovery points", async () => {
  const user = userEvent.setup();
  setup([replica("db1")]);
  const sent: { query: string; spec: RecoveryPlanSpec }[] = [];
  server.use(
    http.put(apiUrl(`/dr-plans/${PLAN_ID}`), async ({ request }) => {
      const body = (await request.json()) as { spec: RecoveryPlanSpec };
      const query = new URL(request.url).search;
      sent.push({ query, spec: body.spec });
      return query
        ? HttpResponse.json(plan("web-tier", { revision: 5, spec: body.spec }))
        : HttpResponse.json(
            { code: "dr_replicas_remain", message: "db1", details: { vms: ["db1"] } },
            { status: 409 },
          );
    }),
  );
  page("?tab=plan");
  await screen.findByRole("button", { name: "Move web up" });
  const minutes = screen.getByLabelText("Interval (minutes)");
  expect(minutes).toHaveValue("5");
  await user.clear(minutes);
  await user.type(minutes, "0");
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(screen.getByText("1-1440 minutes.")).toBeInTheDocument();
  expect(sent).toHaveLength(0);
  await user.clear(minutes);
  await user.type(minutes, "1");
  await user.click(screen.getByRole("button", { name: "Save" }));
  const ask = await screen.findByRole("alertdialog");
  expect(ask).toHaveTextContent("lose their recovery points and replica disks: db1");
  await user.click(within(ask).getByRole("button", { name: "Delete points and save" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]!.query).toBe("?delete_replicas=true");
  expect(sent[1]!.spec.replication).toEqual({ ...REPLICATION, interval_secs: 60 });
});

it("creates a reverse plan that takes over the disks of the old VM", async () => {
  const user = userEvent.setup();
  setup([]);
  const sent: { query: string; body: { spec: RecoveryPlanSpec } }[] = [];
  server.use(
    http.get(apiUrl("/dr-plans"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.post(apiUrl("/dr-plans"), async ({ request }) => {
      sent.push({
        query: new URL(request.url).search,
        body: (await request.json()) as { spec: RecoveryPlanSpec },
      });
      return HttpResponse.json(plan("prod-dr"), { status: 201 });
    }),
  );
  renderPage(<NewPlanPage />, { path: "/dr-plans/-new" });
  await screen.findByRole("button", { name: "Source cluster: prod" });
  const group = await openPanel(user, "Group 1");
  await choose(user, group, "db1");
  await user.click(within(group).getByRole("button", { name: "Add 1 VM" }));
  await user.keyboard("{Escape}");
  // 복제를 켜기 전에는 디스크를 쓸 일이 없다
  expect(screen.queryByRole("button", { name: /^Reuse existing VM disks/ })).toBeNull();
  const rep = await openPanel(user, "Continuous replication");
  await user.click(within(rep).getByRole("checkbox", { name: /Continuously replicate/ }));
  await user.click(within(rep).getByRole("button", { name: "Apply" }));
  expect(
    screen.getByRole("button", { name: "Continuous replication: Every 5 min" }),
  ).toBeInTheDocument();
  const reuse = await openPanel(user, "Reuse existing VM disks");
  await choose(user, reuse, "db1");
  expect(within(reuse).getByRole("alert")).toHaveTextContent(/disks overwritten: db1/);
  await user.click(within(reuse).getByRole("button", { name: /^Delete VMs and use/ }));
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.query).toBe("?overwrite_vms=db1");
  expect(sent[0]!.body).not.toHaveProperty("overwrite_vms");
  expect(sent[0]!.body.spec.replication).toEqual(REPLICATION);
});
