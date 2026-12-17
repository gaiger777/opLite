import type { QueryClient } from "@tanstack/react-query";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { listKey } from "@/api/live";
import type { Task } from "@/api/types";
import { fitRows } from "@/components/data-table/DataTable";
import { TASK_FIT, TasksPage } from "@/tasks/TasksPage";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, mockLists, renderPage } from "@/test/render";

const VM = "019a0f3c-0000-7000-8000-000000000001";

it("lists tasks newest first with the state first and filters failures by a status chip", async () => {
  mockLists({
    vm: [{ id: VM, name: "web" }],
    node: [{ id: "n1", name: "node-a" }],
    task: [
      {
        id: "019a0f3c-8a10-7000-8000-000000000001",
        spec: { op: { kind: "vm-start" }, target: VM, node: "n1" },
        status: { state: "failed", error: "no firmware" },
      },
      {
        id: "019a0f3c-9a10-7000-8000-000000000002",
        spec: { op: { kind: "vm-stop" }, target: VM, node: "n1" },
        status: { state: "succeeded", error: null },
      },
    ],
  });
  const rendered = renderPage(<TasksPage />);
  // 작업 이름은 그 Task의 상세 서랍을 연다(계획 77).
  const stop = await screen.findByRole("link", { name: "Stop web" });
  expect(stop).toHaveAttribute("href", "/?task=019a0f3c-9a10-7000-8000-000000000002");
  const rows = await screen.findAllByRole("row");
  expect(within(rows[1]!).getByRole("link")).toBe(stop);
  // 상태가 맨 앞 열(실패를 찾으려고 오른쪽 끝을 훑지 않게)
  expect(within(rows[0]!).getAllByRole("columnheader")[0]).toHaveTextContent("State");
  expect(within(rows[2]!).getAllByRole("cell")[0]).toHaveTextContent("Failed");
  expect(rows[2]).toHaveTextContent("Start web");
  expect(rows[2]).toHaveTextContent("node-a");
  expect(rows[2]).toHaveTextContent("no firmware");

  expect(screen.getByRole("table", { name: "Tasks" })).toBeInTheDocument();
  expect(rows[2]!.querySelector("time")).toHaveAttribute("datetime", "2025-10-23T04:03:37.104Z");

  const { router } = rendered;
  const statuses = screen.getByRole("list", { name: "Filter by status" });
  // 상태 칩은 수를 보인다(실패가 있으면 강조)
  expect(
    within(statuses)
      .getAllByRole("button")
      .map((b) => b.textContent),
  ).toEqual(["All2", "In progress0", "Failed1", "Mine"]);
  await userEvent.click(within(statuses).getByRole("button", { name: /^Failed/ }));
  expect(screen.getAllByRole("row")).toHaveLength(2);
  expect(screen.queryByText("Stop web")).not.toBeInTheDocument();
  // 거르기는 주소에 남는다(홈의 "실패한 작업" 칸이 `/tasks?status=failed`로 온다).
  expect(router.state.location.search).toBe("?status=failed");
  await userEvent.click(within(statuses).getByRole("button", { name: /^All/ }));
  expect(router.state.location.search).toBe("");
});

it("opens with failures only from the address (plan 77-6)", async () => {
  mockLists({
    task: [
      {
        id: "019a0f3c-8a10-7000-8000-000000000001",
        spec: { op: { kind: "vm-start" }, target: VM, node: "n1" },
        status: { state: "failed", error: "no firmware" },
      },
      {
        id: "019a0f3c-9a10-7000-8000-000000000002",
        spec: { op: { kind: "vm-stop" }, target: VM, node: "n1" },
        status: { state: "succeeded", error: null },
      },
    ],
  });
  const { router } = renderPage(<TasksPage />, { path: "/tasks", url: "/tasks?failed=1" });
  await screen.findAllByText(/Start 0+1/);
  expect(screen.getByRole("button", { name: /^Failed/ })).toHaveAttribute("aria-pressed", "true");
  expect(screen.getAllByRole("row")).toHaveLength(2);
  // 예전 주소는 새 상태 칩의 주소로 바뀐다
  await waitFor(() => expect(router.state.location.search).toBe("?status=failed"));
});

it("names deleted targets by the end of their id and says when no task failed", async () => {
  mockLists({
    task: [
      {
        id: "019a0f3c-8a10-7000-8000-000000000003",
        spec: {
          op: { kind: "volume-delete" },
          target: "019a0f3c-0000-7000-8000-00000000beef",
          node: "n1",
        },
        status: { state: "succeeded", error: null },
      },
    ],
  });
  renderPage(<TasksPage />);
  expect(await screen.findByText("Delete volume 0000beef")).toBeInTheDocument();
  // 실패가 없으면 칩이 초록 "실패 없음"이다 — 빈 표를 열어 보지 않아도 된다
  const none = screen.getByRole("button", { name: "No failures" });
  expect(none).toHaveClass("text-success-fg");
  await userEvent.click(none);
  expect(screen.getByText("No failed tasks.")).toBeInTheDocument();
});

it("names backup tasks by the backup and the VM being restored", async () => {
  const backup = "019a0f3c-0000-7000-8006-000000000001";
  mockLists({
    vm: [{ id: VM, name: "web" }],
    backup: [{ id: backup, name: "web-1" }],
    task: [
      {
        id: "019a0f3c-8a10-7000-8000-000000000001",
        spec: { op: { kind: "vm-backup", backup }, target: VM, node: "n1" },
        status: { state: "succeeded", error: null },
      },
      {
        id: "019a0f3c-8a10-7000-8000-000000000002",
        spec: { op: { kind: "backup-delete" }, target: backup, node: "n1" },
        status: { state: "running", error: null },
      },
      {
        // 복원의 대상은 아직 없는 새 VM이다. 요청한 이름으로 보인다.
        id: "019a0f3c-8a10-7000-8000-000000000003",
        spec: {
          op: { kind: "backup-restore", backup, name: "web2", pool: "local" },
          target: "019a0f3c-0000-7000-8000-00000000cafe",
          node: "n1",
        },
        status: { state: "running", error: null },
      },
      {
        id: "019a0f3c-8a10-7000-8000-000000000004",
        spec: {
          op: { kind: "backup-replicate", remote: "dr", pool: "bk" },
          target: backup,
          node: "n1",
        },
        status: { state: "running", error: null },
      },
    ],
  });
  renderPage(<TasksPage />);
  expect(await screen.findByRole("link", { name: "Back up web" })).toHaveAttribute(
    "href",
    "/?task=019a0f3c-8a10-7000-8000-000000000001",
  );
  expect(await screen.findByText("Delete backup web-1")).toBeInTheDocument();
  expect(screen.getByText("Restore a backup as web2")).toBeInTheDocument();
  expect(screen.getByText("Copy backup web-1 to dr")).toBeInTheDocument();
});

it("names import tasks by the new VM and the import", async () => {
  const imp = "019a0f3c-0000-7000-8008-000000000001";
  mockLists({
    "vm-import": [{ id: imp, name: "web01" }],
    task: [
      {
        // 가져오기의 대상도 아직 없는 새 VM이다.
        id: "019a0f3c-8a10-7000-8000-000000000001",
        spec: {
          op: {
            kind: "vm-import",
            import: imp,
            run: { name: "web", pool: "local", keep_macs: true },
          },
          target: "019a0f3c-0000-7000-8000-00000000cafe",
          node: "n1",
        },
        status: { state: "running", error: null },
      },
      {
        id: "019a0f3c-8a10-7000-8000-000000000002",
        spec: { op: { kind: "vm-import-delete" }, target: imp, node: "n1" },
        status: { state: "running", error: null },
      },
    ],
  });
  renderPage(<TasksPage />);
  expect(await screen.findByText("Import VM web")).toBeInTheDocument();
  expect(await screen.findByRole("link", { name: "Delete import web01" })).toHaveAttribute(
    "href",
    "/?task=019a0f3c-8a10-7000-8000-000000000002",
  );
});

it("shows HA recoveries with the failed node's name", async () => {
  mockLists({
    vm: [{ id: VM, name: "web" }],
    node: [
      { id: "n1", name: "node-a" },
      { id: "n2", name: "node-b" },
    ],
    task: [
      {
        id: "019a0f3c-8a10-7000-8000-000000000004",
        spec: { op: { kind: "vm-ha-recover", from: "n1" }, target: VM, node: "n2" },
        status: { state: "succeeded", error: null },
      },
    ],
  });
  renderPage(<TasksPage />);
  const row = (
    await screen.findByRole("link", { name: "HA recovery of web (from node node-a)" })
  ).closest("tr")!;
  expect(row).toHaveTextContent("node-b");
});

it("names node update tasks by the node", async () => {
  mockLists({
    node: [{ id: "n2", name: "node-b" }],
    task: [
      {
        id: "019a0f3c-8a10-7000-8000-000000000005",
        spec: { op: { kind: "node-update-check" }, target: "n2", node: "n2" },
        status: { state: "succeeded", error: null },
      },
      {
        id: "019a0f3c-8a10-7000-8000-000000000006",
        spec: { op: { kind: "node-upgrade" }, target: "n2", node: "n2" },
        status: { state: "running", error: null },
      },
    ],
  });
  renderPage(<TasksPage />);
  expect(await screen.findByText("Check updates on node-b")).toBeInTheDocument();
  expect(screen.getByText("Upgrade node-b")).toBeInTheDocument();
});

function many(n: number, state: "failed" | "succeeded" = "succeeded") {
  return Array.from({ length: n }, (_, i) => ({
    id: `019a0f3c-8a10-7000-8000-${String(i).padStart(12, "0")}`,
    spec: { op: { kind: "vm-start" as const }, target: VM, node: "n1" },
    status: { state, error: state === "failed" ? "boom" : null },
  }));
}

/** 창 높이에 맞춘 한 쪽의 줄 수(jsdom의 창) */
const perPage = () => fitRows(window.innerHeight, "comfortable", TASK_FIT);

it("shows as many tasks as fit the window, with paging above and below", async () => {
  mockLists({ vm: [{ id: VM, name: "web" }], task: many(51) });
  // 묶기를 끄면 낱줄(같은 때의 같은 작업 51개는 묶으면 한 줄이다)
  renderPage(<TasksPage />, { url: "/?group=0" });
  const n = perPage();
  expect(await screen.findAllByText(`1–${n} of 51`)).toHaveLength(2);
  // 머리 줄 + 한 쪽
  expect(screen.getAllByRole("row")).toHaveLength(n + 1);
  await userEvent.click(screen.getByRole("button", { name: "Next" }));
  expect(screen.getAllByText(`${n + 1}–${2 * n} of 51`)).toHaveLength(2);
});

it("goes back to the first page when the filter changes", async () => {
  mockLists({ vm: [{ id: VM, name: "web" }], task: many(120, "failed") });
  renderPage(<TasksPage />);
  const n = perPage();
  await userEvent.click(await screen.findByRole("button", { name: "Next" }));
  expect(screen.getAllByText(`${n + 1}–${2 * n} of 120`)).toHaveLength(2);
  await userEvent.type(screen.getByRole("searchbox", { name: "Find by target or task" }), "web");
  // 찾기는 치기를 멈춘 뒤에 거른다
  await waitFor(() => expect(screen.getAllByText(`1–${n} of 120`)).toHaveLength(2));
});

it("shows the progress of running tasks", async () => {
  mockLists({
    vm: [{ id: VM, name: "web" }],
    task: [
      {
        id: "019a0f3c-8a10-7000-8000-000000000001",
        spec: { op: { kind: "vm-migrate", node: "n2" }, target: VM, node: "n1" },
        status: {
          state: "running",
          error: null,
          progress: { stage: "copying-disks", done_bytes: 1024 ** 3, total_bytes: 4 * 1024 ** 3 },
        },
      },
      {
        id: "019a0f3c-9a10-7000-8000-000000000002",
        spec: { op: { kind: "vm-migrate", node: "n2" }, target: VM, node: "n1" },
        status: {
          state: "running",
          error: null,
          progress: { stage: "migrating-memory", done_bytes: 0, total_bytes: 0 },
        },
      },
    ],
  });
  renderPage(<TasksPage />);
  expect(await screen.findByText("Migrating memory")).toBeInTheDocument();
  const rows = screen.getAllByRole("row");
  expect(rows[1]).toHaveTextContent("Migrating memory");
  expect(rows[2]).toHaveTextContent("Copying disks 25% (1.0/4.0 GiB)");
});

it("names the target node of a replication and shows its progress", async () => {
  mockLists({
    vm: [{ id: VM, name: "web" }],
    node: [
      { id: "n1", name: "node-a" },
      { id: "n2", name: "node-b" },
    ],
    task: [
      {
        id: "019a0f3c-8a10-7000-8000-000000000001",
        spec: { op: { kind: "vm-replicate", node: "n2" }, target: VM, node: "n1" },
        status: {
          state: "running",
          error: null,
          progress: { stage: "replicating", done_bytes: 1024 ** 3, total_bytes: 8 * 1024 ** 3 },
        },
      },
    ],
  });
  renderPage(<TasksPage />);
  expect(await screen.findByText("Replicate web to node-b")).toBeInTheDocument();
  expect(screen.getAllByRole("row")[1]).toHaveTextContent("Replicating 12% (1.0/8.0 GiB)");
});

it("names Ceph tasks by their node and shows their stage", async () => {
  const CEPH_ID = "019a0f3c-0000-7000-800d-000000000001";
  const ceph = (n: number, op: object, node: string, stage?: string) => ({
    id: `019a0f3c-8a10-7000-8000-00000000000${n}`,
    spec: { op, target: CEPH_ID, node },
    status: {
      state: stage ? "running" : "succeeded",
      error: null,
      ...(stage && { progress: { stage, done_bytes: 0, total_bytes: 0 } }),
    },
  });
  mockLists({
    node: [
      { id: "n1", name: "node-a" },
      { id: "n2", name: "node-b" },
    ],
    task: [
      ceph(1, { kind: "ceph-init" }, "n1"),
      ceph(2, { kind: "ceph-mon-add" }, "n2", "waiting-for-quorum"),
      ceph(3, { kind: "ceph-osd-add", device: "/dev/sdb", wipe: true }, "n2", "preparing-osd"),
      ceph(
        4,
        { kind: "ceph-pool-create", name: "vms", pool: "vmpool", size: 3 },
        "n1",
        "new-stage",
      ),
      ceph(5, { kind: "ceph-client-install" }, "n2"),
      ceph(6, { kind: "ceph-mgr-add" }, "n2"),
    ] as never,
  });
  renderPage(<TasksPage />);
  expect(await screen.findByText("Set up Ceph on node-a")).toBeInTheDocument();
  const rows = screen.getAllByRole("row");
  expect(rows[1]).toHaveTextContent("Add a Ceph manager on node-b");
  expect(rows[2]).toHaveTextContent("Install Ceph client packages on node-b");
  // 모르는 단계는 그 이름을 보인다.
  expect(rows[3]).toHaveTextContent("Create Ceph pool vmpool as storage pool vms (size 3)");
  expect(rows[3]).toHaveTextContent("new-stage");
  expect(rows[4]).toHaveTextContent("Add a Ceph OSD on node-b /dev/sdb");
  expect(rows[4]).toHaveTextContent("Preparing the OSD");
  expect(rows[5]).toHaveTextContent("Add a Ceph monitor on node-b");
  expect(rows[5]).toHaveTextContent("Waiting for quorum");
});

it("explains an empty task list", async () => {
  mockLists({ task: [] });
  renderPage(<TasksPage />);
  const empty = (
    await screen.findByText(/its progress and result collect here/)
  ).closest<HTMLElement>("[data-slot=empty-state]")!;
  expect(empty).toHaveTextContent("No tasks.");
  expect(within(empty).queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
});

/** 시각 `ms`에 만든 작업(id가 UUIDv7) */
function taskAt(
  ms: number,
  n: number,
  kind: "vm-start" | "vm-force-stop" | "vm-backup",
  extra: { state?: "failed" | "succeeded" | "running"; by?: string; node?: string } = {},
) {
  const h = ms.toString(16).padStart(12, "0");
  return {
    id: `${h.slice(0, 8)}-${h.slice(8, 12)}-7000-8000-${String(n).padStart(12, "0")}`,
    labels: (extra.by ? { "requested-by": extra.by, "requested-by-name": extra.by } : {}) as Record<
      string,
      string
    >,
    spec: { op: { kind } as Task["spec"]["op"], target: VM, node: extra.node ?? "n1" },
    status: {
      state: extra.state ?? "succeeded",
      error: extra.state === "failed" ? "boom" : null,
      started_at: ms,
      finished_at: extra.state === "running" ? undefined : ms + 2000,
    },
  };
}

const NOW = Date.UTC(2026, 11, 3, 2, 0, 0);

it("folds the same task by the same requester within a minute into one row that opens into its tasks", async () => {
  const user = userEvent.setup();
  mockLists({
    vm: [{ id: VM, name: "web" }],
    node: [{ id: "n1", name: "node-a" }],
    task: [
      taskAt(NOW, 1, "vm-start"),
      taskAt(NOW - 1000, 2, "vm-force-stop"),
      taskAt(NOW - 2000, 3, "vm-start"),
      taskAt(NOW - 3000, 4, "vm-force-stop", { state: "failed" }),
      taskAt(NOW - 4000, 5, "vm-start"),
      taskAt(NOW - 5000, 6, "vm-force-stop"),
    ],
  });
  const { router, container } = renderPage(<TasksPage />);
  const group = await screen.findByRole("button", { name: "Show each task: Start VM ×3" });
  const rows = screen.getAllByRole("row");
  // 머리 + 시작 ×3 + 강제 정지 ×2 + 실패(묶지 않음)
  expect(rows).toHaveLength(4);
  expect(rows[1]).toHaveTextContent("Start VM ×3");
  expect(rows[1]).toHaveTextContent("Succeeded");
  expect(rows[1]).toHaveTextContent("avg 2 s");
  // 상태는 가장 긴 상태 글 폭의 고정 자리(진행 중 줄이 들어와도 열이 넓어지지 않는다 — 리뷰 2)
  for (const row of rows.slice(1)) {
    expect(within(row).getAllByRole("cell")[0]!.querySelector("[data-state-slot]")).not.toBeNull();
  }
  expect(rows[2]).toHaveTextContent("Force stop VM ×2");
  expect(rows[3]).toHaveTextContent("Force stop web");
  expect(rows[3]).toHaveTextContent("boom");
  await expectNoAxeViolations(container);

  await user.click(group);
  expect(screen.getByRole("button", { name: "Hide each task: Start VM ×3" })).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  expect(screen.getAllByRole("row")).toHaveLength(7);
  // 낱줄은 어느 묶음의 것인지 읽어 준다
  expect(screen.getAllByRole("link", { name: "One of Start VM ×3: Start web" })).toHaveLength(3);

  await user.click(screen.getByLabelText("Group repeated tasks"));
  expect(router.state.location.search).toBe("?group=0");
  expect(screen.getAllByRole("row")).toHaveLength(7);
  expect(screen.queryByRole("button", { name: /Start VM ×3/ })).not.toBeInTheDocument();
});

it("puts every filter in the address and filters at once without an Apply button", async () => {
  const user = userEvent.setup();
  vi.useFakeTimers({ toFake: ["Date"], now: NOW + 60_000 });
  try {
    mockLists({
      vm: [{ id: VM, name: "web" }],
      node: [
        { id: "n1", name: "node-a" },
        { id: "n2", name: "node-b" },
      ],
      task: [
        taskAt(NOW, 1, "vm-start", { by: ADMIN.user }),
        taskAt(NOW - 120_000, 2, "vm-backup", { by: "kim", node: "n2", state: "running" }),
        taskAt(NOW - 2 * 86_400_000, 3, "vm-backup", { node: "n2" }),
      ],
    });
    const { router } = renderPage(<TasksPage />);
    const bar = await screen.findByRole("search", { name: "Filter tasks" });
    await screen.findByRole("link", { name: "Start web" });
    expect(within(bar).queryByRole("button", { name: /apply/i })).not.toBeInTheDocument();
    const statuses = within(bar).getByRole("list", { name: "Filter by status" });
    expect(
      within(statuses)
        .getAllByRole("button")
        .map((b) => b.textContent),
    ).toEqual(["All3", "In progress1", "No failures", "Mine"]);

    await user.click(within(statuses).getByRole("button", { name: "Mine" }));
    expect(router.state.location.search).toBe("?status=mine");
    expect(screen.getAllByRole("row")).toHaveLength(2);
    await user.click(within(statuses).getByRole("button", { name: /^All/ }));

    await user.click(within(bar).getByRole("button", { name: "Filter by Kind" }));
    await user.click(await screen.findByRole("button", { name: "Back up" }));
    await user.click(within(bar).getByRole("button", { name: "Filter by Node" }));
    await user.click(await screen.findByRole("button", { name: "node-b" }));
    await user.click(within(bar).getByRole("button", { name: "Filter by Requested by" }));
    await user.click(await screen.findByRole("button", { name: "kim" }));
    await user.click(within(bar).getByRole("button", { name: "Filter by Period" }));
    await user.click(await screen.findByRole("button", { name: "Last 24 hours" }));
    await user.type(within(bar).getByRole("searchbox", { name: "Find by target or task" }), "web");
    expect(Object.fromEntries(new URLSearchParams(router.state.location.search))).toEqual({
      kind: "vm-backup",
      node: "n2",
      requester: "kim",
      period: "24h",
      q: "web",
    });
    // 켠 조건은 칩으로 보인다
    expect(within(bar).getByRole("button", { name: "Kind: Back up" })).toBeVisible();
    const rows = screen.getAllByRole("row");
    expect(rows).toHaveLength(2);
    expect(rows[1]).toHaveTextContent("Back up web");
    expect(rows[1]).toHaveTextContent("kim");
    // 사람이 시키지 않은 작업은 "자동"
    await user.click(within(bar).getByRole("button", { name: "Clear filter Requested by" }));
    await user.click(within(bar).getByRole("button", { name: "Clear filter Period" }));
    expect(screen.getAllByRole("row")).toHaveLength(3);
  } finally {
    vi.useRealTimers();
  }
});

it("draws only one window of rows for a long soak log", async () => {
  const tasks = Array.from({ length: 1300 }, (_, i) =>
    taskAt(
      NOW - i * 1000,
      i + 1,
      i % 2 ? "vm-force-stop" : "vm-start",
      i % 97 === 0 ? { state: "failed" } : {},
    ),
  );
  mockLists({ vm: [{ id: VM, name: "web" }], task: tasks });
  renderPage(<TasksPage />);
  await screen.findAllByText(/^Start VM ×/);
  // 묶으면 실패 14줄 + 그 사이의 묶음들뿐이고, 한 쪽은 창 높이만큼이다
  expect(screen.getAllByRole("row").length).toBeLessThanOrEqual(perPage() + 1);
  expect(screen.getByRole("button", { name: /^Failed/ })).toHaveTextContent("14");
});

// 리뷰 1: 줄 id가 상태와 상관없이 같아야 차분한 표가 줄을 빼고 새로 끼우지 않는다(가짜 "새 작업 1개"·남은 "진행 중" 줄 없음)
describe("rows keep their identity while tasks change", () => {
  const set = (queryClient: QueryClient, items: unknown[]) =>
    act(() => {
      queryClient.setQueryData(listKey("task"), (old: object) => ({ ...old, items }));
      vi.advanceTimersByTime(0);
    });

  it("keeps a running task's row when it succeeds while the table is being read — no pill, no leftover row", async () => {
    const running = taskAt(NOW, 1, "vm-backup", { state: "running" });
    mockLists({ vm: [{ id: VM, name: "web" }], task: [running] });
    const { queryClient } = renderPage(<TasksPage />);
    await screen.findByText("Running");
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    try {
      // 화면을 연 직후(차례를 곧바로 따르는 때)를 지나 표를 읽는 중이다
      act(() => vi.advanceTimersByTime(10_000));
      const body = screen.getAllByRole("rowgroup")[1]!;
      fireEvent.pointerMove(body);
      set(queryClient, [{ ...running, status: { ...running.status, state: "succeeded" } }]);
      const rows = screen.getAllByRole("row").slice(1);
      expect(rows).toHaveLength(1);
      expect(rows[0]).toHaveTextContent("Succeeded");
      expect(rows[0]).not.toHaveAttribute("data-leaving");
      expect(document.querySelector("[data-slot=pending-rows]")).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps an open group open when its oldest task goes away", async () => {
    const user = userEvent.setup();
    const tasks = [0, 1, 2].map((i) => taskAt(NOW - i * 1000, i + 1, "vm-start"));
    mockLists({ vm: [{ id: VM, name: "web" }], task: tasks });
    const { queryClient } = renderPage(<TasksPage />);
    await user.click(await screen.findByRole("button", { name: "Show each task: Start VM ×3" }));
    expect(screen.getAllByRole("row")).toHaveLength(5);
    // 서버가 가장 오래된 작업을 정리했다
    await act(async () => {
      queryClient.setQueryData(listKey("task"), (old: object) => ({
        ...old,
        items: tasks.slice(0, 2),
      }));
    });
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Hide each task: Start VM ×2" })).toHaveAttribute(
        "aria-expanded",
        "true",
      ),
    );
    expect(screen.getAllByRole("row")).toHaveLength(4);
  });
});

// 리뷰 2(실험실 흔들림 측정): 한 VM을 3초마다 시작·강제 정지하는 동안 표를 읽고 있으면 아무 줄도 움직이지 않는다
it("holds every row while the table is read during a start/force-stop churn", async () => {
  const kindOf = (i: number) => (i % 2 ? "vm-force-stop" : "vm-start");
  const base = Date.now();
  const at = (i: number) => base - 60_000 + i * 3000;
  const initial = Array.from({ length: 6 }, (_, i) => taskAt(at(i), i + 1, kindOf(i)));
  mockLists({ vm: [{ id: VM, name: "web" }], task: initial });
  const { queryClient } = renderPage(<TasksPage />);
  await screen.findByRole("button", { name: "Show each task: Start VM ×3" });
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
  try {
    const set = (items: unknown[]) =>
      act(() => {
        queryClient.setQueryData(listKey("task"), (old: object) => ({ ...old, items }));
        vi.advanceTimersByTime(0);
      });
    act(() => vi.advanceTimersByTime(10_000));
    const body = () => screen.getAllByRole("rowgroup")[1]!;
    const snapshot = () =>
      screen
        .getAllByRole("row")
        .slice(1)
        .map((row) =>
          (row.textContent ?? "")
            .replace(/×\d+/, "×n")
            .replace(/avg \d+ s/, "avg")
            .replace(/\d{4}-.*$/, ""),
        );
    fireEvent.pointerMove(body());
    const before = snapshot();
    let tasks = initial;
    for (let i = 6; i < 14; i++) {
      // 새 작업이 돌기 시작하고 1초 뒤 끝난다(사이사이 표를 만진다)
      const running = taskAt(Date.now(), i + 1, kindOf(i), { state: "running" });
      tasks = [...tasks, running];
      set(tasks);
      act(() => vi.advanceTimersByTime(1000));
      fireEvent.pointerMove(body());
      tasks = tasks.map((task) =>
        task.id === running.id
          ? { ...task, status: { ...task.status, state: "succeeded", finished_at: Date.now() } }
          : task,
      );
      set(tasks);
      act(() => vi.advanceTimersByTime(2000));
      fireEvent.pointerMove(body());
      expect(snapshot()).toEqual(before);
      expect(document.querySelector("[data-leaving]")).toBeNull();
    }
  } finally {
    vi.useRealTimers();
  }
});

// 리뷰 3: 상태 열의 폭은 어느 상태가 보이든 같다 — 칸마다 네 상태 글을 모두 겹친 같은 자리이고, 그 자리는 표가 열을 가장
// 좁게 잡아도(`w-px`) 줄지 않는다(`min-w-max` — 넘침을 숨긴 격자 칸의 최소 폭 0을 막는다). 실제 폭은 브라우저에서 쟀다.
it("draws the same fixed-width state slot for running, failed and succeeded rows", async () => {
  mockLists({
    vm: [{ id: VM, name: "web" }],
    task: [
      taskAt(NOW, 1, "vm-start", { state: "running" }),
      taskAt(NOW - 1000, 2, "vm-force-stop", { state: "failed" }),
      taskAt(NOW - 2000, 3, "vm-backup"),
    ],
  });
  renderPage(<TasksPage />);
  await screen.findByText("Running");
  const slots = screen
    .getAllByRole("row")
    .slice(1)
    .map((row) => within(row).getAllByRole("cell")[0]!.querySelector("[data-state-slot]")!);
  expect(slots.map((slot) => slot.textContent)).toEqual(["Running", "Failed", "Succeeded"]);
  const reserve = (slot: Element) =>
    [...slot.querySelectorAll("[data-label]")].map((el) => [
      el.getAttribute("data-label"),
      el.className,
    ]);
  for (const slot of slots) {
    expect(reserve(slot)).toEqual(reserve(slots[0]!));
    expect(reserve(slot).map(([label]) => label)).toEqual([
      "Pending",
      "Running",
      "Succeeded",
      "Failed",
    ]);
    for (const [, className] of reserve(slot)) {
      expect(className).toContain("min-w-max");
    }
  }
});
