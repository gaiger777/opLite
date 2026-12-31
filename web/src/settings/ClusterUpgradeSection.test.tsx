import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { stepMarks } from "@/settings/ClusterUpgradeSection";
import { parseMigration } from "@/settings/MigrationSection";
import { SettingsPage } from "@/settings/SettingsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { FakeXhr } from "@/test/fakeXhr";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const SETTINGS = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 0,
  labels: {},
  spec: { updates: { channel: "stable" } },
  status: {},
};

const PLAN = {
  can_start: true,
  eta_secs: 600,
  from_version: "0.9.0",
  to_version: "0.10.0",
  limits: { send: 2, receive: 2, cluster: 3, pct: 80 },
  checks: [
    {
      code: "unmovable_vms",
      level: "warning",
      message: "some VMs cannot migrate live",
      vms: ["gpu-1"],
    },
  ],
  nodes: [
    {
      node: "w1",
      name: "witness-a",
      role: "witness",
      reboot: false,
      eta_secs: 60,
      vms: [],
    },
    {
      node: "n2",
      name: "node-b",
      role: "node",
      version: "0.9.0",
      candidate: "0.10.0",
      reboot: false,
      eta_secs: 300,
      vms: [
        {
          vm: "v1",
          name: "web-1",
          action: "live",
          choices: ["live", "cold", "stay", "skip"],
          memory_mib: 2048,
          to: "n1",
          to_name: "node-a",
          eta_secs: 30,
        },
        {
          vm: "v2",
          name: "db-1",
          action: "live",
          choices: ["live", "cold", "stay", "skip"],
          memory_mib: 1024,
          reason: "placement rule never",
          reason_code: "placement_rule",
          reason_params: { rules: "never" },
        },
      ],
    },
    { node: "n1", name: "node-a", role: "leader", reboot: true, eta_secs: 240, vms: [] },
  ],
};

function upgrade(state: string, nodes: object[]) {
  return {
    id: "u1",
    name: "upgrade-20261217",
    revision: 3,
    labels: {},
    spec: { packages: "apt", restart: "auto", nodes: [] },
    status: { state, nodes, pause_requested: false, abort_requested: false },
  };
}

beforeEach(() => {
  mockLists({});
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(SETTINGS)),
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
});

it("previews the plan with the leader last, lets a VM be handled differently and starts", async () => {
  const previews: Record<string, unknown>[] = [];
  const created: Record<string, unknown>[] = [];
  server.use(
    http.post(apiUrl("/cluster-upgrades/preview"), async ({ request }) => {
      previews.push((await request.json()) as Record<string, unknown>);
      return HttpResponse.json(PLAN);
    }),
    http.post(apiUrl("/cluster-upgrades"), async ({ request }) => {
      created.push((await request.json()) as Record<string, unknown>);
      return HttpResponse.json(upgrade("running", []), { status: 202 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const card = await screen.findByRole("region", { name: "Cluster upgrade" });
  await user.selectOptions(within(card).getByLabelText("Packages"), "skip");
  await user.click(within(card).getByRole("button", { name: "Show plan" }));
  const plan = await within(card).findByTestId("upgrade-plan");
  expect(plan).toHaveTextContent("0.9.0 → 0.10.0");
  expect(plan).toHaveTextContent(
    "Some VMs cannot migrate live. Choose stop and move, pause in place (with the node) or skip (leave the node as is). (gpu-1)",
  );
  const order = within(plan)
    .getAllByRole("listitem")
    .filter((li) => li.parentElement?.tagName === "OL")
    .map((li) => li.textContent);
  expect(order[0]).toContain("witness-a");
  expect(order[2]).toContain("node-a");
  expect(order[2]).toContain("Leader");
  expect(plan).toHaveTextContent("→ node-a");
  // 갈 곳 없는 까닭도 갈래로 옮긴다(서버의 영어 글이 아니라)
  expect(plan).toHaveTextContent("placement rules never leave it nowhere to go");
  expect(plan).not.toHaveTextContent("placement rule never");
  await user.selectOptions(within(plan).getByLabelText("Action for web-1"), "cold");
  await waitFor(() => expect(previews).toHaveLength(2));
  expect(previews[1]).toMatchObject({ packages: "skip", vm_actions: { v1: "cold" } });
  await user.click(within(card).getByRole("button", { name: "Start upgrade" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Start the cluster upgrade?" });
  await user.click(within(dialog).getByRole("button", { name: "Start upgrade" }));
  await waitFor(() => expect(created).toHaveLength(1));
  expect(created[0]).toMatchObject({
    packages: "skip",
    restart: "auto",
    vm_actions: { v1: "cold" },
  });
  await expectNoAxeViolations(card);
});

it("words the checks by code and falls back to the server text for unknown codes", async () => {
  server.use(
    http.post(apiUrl("/cluster-upgrades/preview"), () =>
      HttpResponse.json({
        ...PLAN,
        checks: [
          { code: "version_skip", level: "warning", message: "0.9.0 -> 0.10.0 skips versions" },
          { code: "offline", level: "blocking", message: "some nodes are offline", nodes: ["n9"] },
          { code: "new_check", level: "warning", message: "a check this page does not know" },
          {
            code: "quorum_margin",
            level: "blocking",
            message: "the cluster has 2 voting node(s)",
            params: { voters: "2" },
          },
          { code: "backups", level: "warning", message: "1 backup(s) are running" },
        ],
      }),
    ),
  );
  const user = userEvent.setup();
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const card = await screen.findByRole("region", { name: "Cluster upgrade" });
  await user.click(within(card).getByRole("button", { name: "Show plan" }));
  const plan = await within(card).findByTestId("upgrade-plan");
  expect(plan).toHaveTextContent(
    "0.9.0 → 0.10.0 skips versions. The tested path is from the previous version.",
  );
  expect(plan).toHaveTextContent(
    "Some nodes are offline. Bring them back or remove them first. (n9)",
  );
  expect(plan).toHaveTextContent("a check this page does not know");
  // 서버가 단 값은 문구에 넣고, 값이 없으면(옛 서버) 값 없는 문구
  expect(plan).toHaveTextContent(
    "The cluster has 2 voting node(s): while one restarts there is no quorum",
  );
  expect(plan).toHaveTextContent("Backups are running. Their VMs move after the backup finishes.");
});

it("shows each node's steps and offers retry and skip when the upgrade stopped", async () => {
  const actions: string[] = [];
  server.use(
    http.get(apiUrl("/cluster-upgrades"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          upgrade("blocked", [
            {
              node: "n2",
              name: "node-b",
              state: "done",
              step: "done",
              rebooted: false,
              skipping: false,
              version_before: "0.9.0",
              version_after: "0.10.0",
              moved: [{ vm: "v1", to: "n1" }],
            },
            {
              node: "n1",
              name: "node-a",
              state: "failed",
              step: "packages",
              rebooted: false,
              skipping: false,
              error: "apt-get failed",
            },
          ]),
        ],
      }),
    ),
    http.post(apiUrl("/cluster-upgrades/:key/actions/:action"), ({ params }) => {
      actions.push(String(params.action));
      return HttpResponse.json(upgrade("running", []));
    }),
  );
  const user = userEvent.setup();
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const progress = await screen.findByTestId("upgrade-progress");
  expect(progress).toHaveTextContent("Stopped (needs you)");
  expect(progress).toHaveTextContent("apt-get failed");
  expect(progress).toHaveTextContent("Moved 1 VMs");
  const failed = within(progress).getAllByRole("list", { name: "Steps" })[1]!;
  expect(within(failed).getByText("Packages").closest("li")).toHaveAttribute(
    "aria-current",
    "step",
  );
  await user.click(within(progress).getByRole("button", { name: "Retry" }));
  await waitFor(() => expect(actions).toEqual(["retry"]));
  await user.click(within(progress).getByRole("button", { name: "Skip this node" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Skip this node?" });
  await user.click(within(dialog).getByRole("button", { name: "Skip this node" }));
  await waitFor(() => expect(actions).toEqual(["retry", "skip"]));
});

it("marks the steps before, at and after the running step", () => {
  expect(stepMarks({ state: "running", step: "restart" })).toEqual([
    "done",
    "done",
    "done",
    "now",
    "todo",
    "todo",
    "todo",
  ]);
  expect(stepMarks({ state: "pending", step: "maintenance" })).toEqual(Array(7).fill("todo"));
  expect(stepMarks({ state: "done", step: "done" })).toEqual(Array(7).fill("done"));
});

it("reads the migration limits and leaves defaults out", () => {
  const v = { send: "2", receive: "4", cluster: "", pct: "80", network: " 10.0.1.0/24 ", link: "" };
  expect(parseMigration(v)).toEqual({ settings: { receive: 4, network: "10.0.1.0/24" }, bad: [] });
  expect(parseMigration({ ...v, send: "0", pct: "5", network: "lan" }).bad).toEqual([
    "send",
    "pct",
    "network",
  ]);
});

it("saves the migration limits from the resources chapter", async () => {
  const sent: unknown[] = [];
  server.use(
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { migration: object };
      sent.push(body);
      return HttpResponse.json({ ...SETTINGS, revision: 1, spec: { ...SETTINGS.spec, ...body } });
    }),
  );
  const user = userEvent.setup();
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  const card = await screen.findByRole("region", { name: "Live migration" });
  expect(await within(card).findByText("send 2 · receive 2 · cluster 1 · 80%")).toBeInTheDocument();
  expect(card).toHaveTextContent("No moves are running.");
  await user.click(within(card).getByRole("button", { name: "Change Concurrency and bandwidth" }));
  const send = within(card).getByLabelText("Sends per node");
  await user.clear(send);
  await user.type(send, "4");
  await user.click(
    within(screen.getByRole("region", { name: "Save changes" })).getByRole("button", {
      name: "Save",
    }),
  );
  await waitFor(() => expect(sent).toEqual([{ migration: { send: 4 } }]));
});

const BUNDLE = {
  id: "b1",
  version: "0.11.0",
  created_at: "2026-12-24T00:00:00Z",
  notes: "Faster moves",
  size: 52428800,
  packages: [],
  uploaded_at: 1766534400,
  nodes: [
    { node: "n1", name: "node-a", state: "ready", files: ["a.rpm"] },
    { node: "n2", name: "node-b", state: "failed", error: "libfoo is needed", files: [] },
  ],
};

it("uploads an update file, shows each node's preparation and upgrades from it", async () => {
  vi.stubGlobal("XMLHttpRequest", FakeXhr);
  let items: object[] = [];
  const previews: unknown[] = [];
  const calls: string[] = [];
  server.use(
    http.get(apiUrl("/update-bundles"), () =>
      HttpResponse.json({ key: true, rollback_floor: "0.1.24", items }),
    ),
    http.post(apiUrl("/update-bundles/:key/actions/prepare"), ({ params }) => {
      calls.push(`prepare ${String(params.key)}`);
      return HttpResponse.json(BUNDLE, { status: 202 });
    }),
    http.delete(apiUrl("/update-bundles/:key"), ({ params }) => {
      calls.push(`delete ${String(params.key)}`);
      items = [];
      return new HttpResponse(null, { status: 204 });
    }),
    http.post(apiUrl("/cluster-upgrades/preview"), async ({ request }) => {
      previews.push(await request.json());
      return HttpResponse.json(PLAN);
    }),
  );
  const user = userEvent.setup();
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const card = await screen.findByRole("region", { name: "Cluster upgrade" });
  const button = within(card).getByRole("button", { name: "Upload update file" });
  await waitFor(() => expect(button).toBeEnabled());
  await user.upload(
    within(card).getByLabelText("Update file (.orbu)"),
    new File(["tar"], "orbivisor-0.11.0.orbu"),
  );
  await waitFor(() => expect(FakeXhr.last?.url).toContain("/api/v1/update-bundles"));
  items = [BUNDLE];
  FakeXhr.last!.respond(201, BUNDLE);
  const list = await within(card).findByRole("list", { name: "Uploaded update files" });
  expect(list).toHaveTextContent("Orbivisor 0.11.0");
  expect(list).toHaveTextContent("Faster moves");
  expect(list).toHaveTextContent("libfoo is needed");
  await user.click(within(list).getByRole("button", { name: "Prepare again" }));
  await waitFor(() => expect(calls).toEqual(["prepare b1"]));

  await user.selectOptions(within(card).getByLabelText("Packages"), "Uploaded file 0.11.0");
  await user.click(within(card).getByRole("button", { name: "Show plan" }));
  await waitFor(() => expect(previews).toHaveLength(1));
  expect(previews[0]).toMatchObject({ packages: "file", bundle: "b1" });
  await expectNoAxeViolations(card);

  await user.click(within(list).getByRole("button", { name: "Delete" }));
  const dialog = await screen.findByRole("alertdialog");
  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(calls).toEqual(["prepare b1", "delete b1"]));
  await waitFor(() => expect(list).not.toBeInTheDocument());
  vi.unstubAllGlobals();
});

it("shows what each version changes, up to an upgrade and back to a rollback", async () => {
  const text = (version: string, title: string) =>
    [
      `# Orbivisor ${version} — 2026-12-30`,
      "",
      "한국어",
      "",
      `# Orbivisor ${version} — 2026-12-30 (English)`,
      "",
      `Summary of ${version}`,
      "",
      "## Added",
      "",
      `- **${title}**: Explained`,
      "",
      "## Removed",
      "",
      "- **Old thing**: Gone",
      "",
    ].join("\n");
  mockLists({ node: [running("node-a", "9.1.0")] as never[] });
  server.use(
    http.get(apiUrl("/update-bundles"), () =>
      HttpResponse.json({
        key: true,
        rollback_floor: "0.1.24",
        items: [
          { ...file("9.3.0"), notes: `${text("9.3.0", "New C")}\n${text("9.2.0", "New B")}` },
          { ...file("9.1.0"), notes: text("9.1.0", "New A") },
          file("9.0.0"),
        ],
      }),
    ),
  );
  const user = userEvent.setup();
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const list = await screen.findByRole("list", { name: "Uploaded update files" });
  await waitFor(() => expect(list).toHaveTextContent("Summary of 9.3.0 (Added 1 · Removed 1)"));
  // 올리면: 지금 버전 뒤의 모든 버전
  await user.click(within(list).getByRole("button", { name: "Release notes for 9.3.0" }));
  const up = await screen.findByRole("dialog", { name: "What changes when you upgrade to 9.3.0" });
  expect(up).toHaveTextContent("after the current version 9.1.0");
  expect(within(up).getByText("New C")).toBeVisible();
  expect(within(up).getByText("New B")).toBeVisible();
  expect(within(up).queryByText("New A")).toBeNull();
  expect(within(up).getAllByRole("heading", { name: "Removed" })).toHaveLength(2);
  await expectNoAxeViolations(up);
  await user.keyboard("{Escape}");
  // 내리면: 떠나는 버전에서 잃는 것
  await user.click(within(list).getByRole("button", { name: "Release notes for 9.0.0" }));
  const down = await screen.findByRole("dialog", {
    name: "What is undone when you roll back to 9.0.0",
  });
  expect(within(down).getByText("New A")).toBeVisible();
  expect(within(down).queryByText("New B")).toBeNull();
  await user.keyboard("{Escape}");
  // 지금 버전: 그 노트를 펼치고, 이전 버전(이 웹에 든 노트)은 접어 둔다.
  await user.click(within(list).getByRole("button", { name: "Release notes for 9.1.0" }));
  const now = await screen.findByRole("dialog", { name: "Orbivisor 9.1.0 release notes" });
  expect(within(now).getByText("New A")).toBeVisible();
  expect(within(now).getByText("Orbivisor 0.1.60").closest("details")).not.toHaveAttribute("open");
});

it("does not offer an upload without a release key", async () => {
  server.use(
    http.get(apiUrl("/update-bundles"), () => HttpResponse.json({ key: false, items: [] })),
  );
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const button = await screen.findByRole("button", { name: "Upload update file" });
  await waitFor(() =>
    expect(button).toHaveAttribute(
      "title",
      "This node has no release public key to check signatures",
    ),
  );
  expect(button).toBeDisabled();
});

function running(name: string, version: string) {
  return { id: name, name, revision: 1, labels: {}, spec: {}, status: { online: true, version } };
}

function file(version: string, nodes: object[] = []) {
  return {
    id: `b-${version}`,
    version,
    created_at: "2026-12-01T00:00:00Z",
    notes: "",
    size: 1,
    packages: [],
    uploaded_at: 1766370600,
    nodes,
  };
}

const PAST = {
  ...upgrade("succeeded", []),
  id: "u0",
  spec: {
    packages: "file",
    restart: "auto",
    nodes: [],
    from_version: "0.1.25",
    to_version: "0.1.24",
    rollback: { features: [] },
  },
  status: { state: "succeeded", nodes: [], started_at: 1766370600000, created_by: "alice" },
};

it("shows running versions, marks the files and names the one to delete when full", async () => {
  mockLists({ node: [running("n1", "0.1.26"), running("n2", "0.1.25")] as never[] });
  const items = [file("0.1.24"), file("0.1.25"), file("0.1.26")];
  server.use(
    http.get(apiUrl("/update-bundles"), () =>
      HttpResponse.json({ key: true, rollback_floor: "0.1.24", items }),
    ),
    http.get(apiUrl("/cluster-upgrades"), () => HttpResponse.json({ items: [PAST] })),
  );
  const user = userEvent.setup();
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const card = await screen.findByRole("region", { name: "Cluster upgrade" });
  await waitFor(() =>
    expect(within(card).getByTestId("running-versions")).toHaveTextContent(
      "0.1.25 (n2) · 0.1.26 (n1)",
    ),
  );
  const list = await within(card).findByRole("list", { name: "Uploaded update files" });
  const row = (v: string) => within(list).getByText(`Orbivisor ${v}`).closest("li")!;
  expect(row("0.1.26")).toHaveTextContent("Running");
  expect(row("0.1.25")).toHaveTextContent("For rollback");
  expect(row("0.1.24")).toHaveTextContent("For rollback");
  expect(row("0.1.26")).not.toHaveTextContent("For rollback");
  const goBack = { name: "Roll back to this version" };
  expect(within(row("0.1.26")).queryByRole("button", goBack)).toBeNull();
  expect(within(row("0.1.24")).getByRole("button", goBack)).toBeEnabled();
  expect(card).toHaveTextContent("Delete 0.1.24 first to upload another.");

  const history = within(card).getByRole("table", { name: "Upgrade history" });
  for (const text of ["Rollback", "0.1.25 → 0.1.24", "Done", "alice"]) {
    expect(history).toHaveTextContent(text);
  }

  await user.click(within(row("0.1.25")).getByRole("button", { name: "Delete" }));
  expect(await screen.findByRole("alertdialog")).toHaveTextContent(
    "You can then no longer roll back to 0.1.25.",
  );
  await user.click(screen.getByRole("button", { name: "Cancel" }));
  await user.click(within(row("0.1.24")).getByRole("button", { name: "Delete" }));
  expect(await screen.findByRole("alertdialog")).toHaveTextContent(
    "You can then no longer roll back to 0.1.24.",
  );
});

it("lists unreadable records, asks to accept lost settings and starts the rollback", async () => {
  mockLists({ node: [running("n1", "0.1.25")] as never[] });
  const problem = { level: "unreadable", what: "vm", name: "web", reason: "unknown field" };
  const lossy = { level: "lossy", what: "network", name: "lan", paths: ["spec.zone"] };
  let problems = [problem, lossy];
  let checking = true;
  let checks = 0;
  const created: unknown[] = [];
  const bundles = () => [
    file("0.1.24", [
      {
        node: "n1",
        name: "n1",
        state: "ready",
        files: [],
        checking,
        rollback: { at: checks, from: "0.1.25", report: { problems, more: 0 } },
      },
    ]),
  ];
  server.use(
    http.get(apiUrl("/update-bundles"), () =>
      HttpResponse.json({ key: true, rollback_floor: "0.1.24", items: bundles() }),
    ),
    http.post(apiUrl("/update-bundles/:key/actions/check-rollback"), () => {
      checks += 1;
      checking = false;
      return HttpResponse.json(bundles()[0], { status: 202 });
    }),
    http.post(apiUrl("/cluster-upgrades/preview"), async ({ request }) => {
      const body = (await request.json()) as { accept_loss: boolean; rollback: boolean };
      expect(body.rollback).toBe(true);
      const found = [
        problems.includes(problem) && { code: "rollback_unreadable", level: "blocking" },
        { code: "rollback_lossy", level: body.accept_loss ? "warning" : "blocking" },
      ].filter((c) => c !== false);
      return HttpResponse.json({
        ...PLAN,
        can_start: found.every((c) => c.level !== "blocking"),
        checks: found.map((c) => ({ ...c, message: c.code, params: { version: "0.1.24" } })),
        nodes: [],
      });
    }),
    http.post(apiUrl("/cluster-upgrades"), async ({ request }) => {
      created.push(await request.json());
      return HttpResponse.json(upgrade("running", []), { status: 202 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  const open = async () => {
    await user.click(await screen.findByRole("button", { name: "Roll back to this version" }));
    return screen.findByRole("dialog");
  };
  let dialog = await open();
  const records = await within(dialog).findByRole("list", {
    name: "Records that stand in the way",
  });
  expect(records).toHaveTextContent("Unreadablevm web unknown field (n1)");
  expect(records).toHaveTextContent("Loses settingsnetwork lan spec.zone (n1)");
  await within(dialog).findByText(/0\.1\.24 cannot read some records/);
  expect(within(dialog).getByRole("button", { name: "Start rollback" })).toBeDisabled();
  await expectNoAxeViolations(dialog);
  await user.click(within(dialog).getByRole("button", { name: "Cancel" }));

  problems = [lossy];
  dialog = await open();
  await waitFor(() => expect(checks).toBe(2));
  const start = within(dialog).getByRole("button", { name: "Start rollback" });
  const accept = await within(dialog).findByLabelText(/these settings are lost/);
  expect(start).toBeDisabled();
  await user.click(accept);
  await waitFor(() => expect(start).toBeEnabled());
  await user.click(start);
  await waitFor(() => expect(created).toHaveLength(1));
  expect(created[0]).toMatchObject({
    packages: "file",
    bundle: "b-0.1.24",
    rollback: true,
    accept_loss: true,
  });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

it("aborts a stopped upgrade and opens the rollback to the version it left", async () => {
  mockLists({ node: [running("n1", "0.1.25"), running("n2", "0.1.24")] as never[] });
  let state = "blocked";
  const stopped = () => ({
    ...upgrade(state, []),
    spec: { packages: "file", restart: "auto", nodes: [], from_version: "0.1.24" },
  });
  server.use(
    http.get(apiUrl("/update-bundles"), () =>
      HttpResponse.json({
        key: true,
        rollback_floor: "0.1.24",
        items: [file("0.1.24"), file("0.1.25")],
      }),
    ),
    http.get(apiUrl("/cluster-upgrades"), () => HttpResponse.json({ items: [stopped()] })),
    http.post(apiUrl("/cluster-upgrades/:key/actions/abort"), () => {
      state = "aborted";
      return HttpResponse.json(stopped());
    }),
    http.post(apiUrl("/update-bundles/:key/actions/check-rollback"), () =>
      HttpResponse.json(file("0.1.24"), { status: 202 }),
    ),
    http.post(apiUrl("/cluster-upgrades/preview"), () => HttpResponse.json(PLAN)),
  );
  const user = userEvent.setup();
  renderPage(<SettingsPage />, { path: "/settings/updates" });
  // 도는 업그레이드가 있는 동안에는 되돌리기를 바로 열지 못한다.
  await user.click(await screen.findByRole("button", { name: "Abort and roll back" }));
  expect(screen.queryByRole("button", { name: "Roll back to this version" })).toBeNull();
  const confirm = await screen.findByRole("alertdialog");
  await user.click(within(confirm).getByRole("button", { name: "Abort and roll back" }));
  expect(await screen.findByRole("dialog")).toHaveTextContent("Roll back to Orbivisor 0.1.24");
});
