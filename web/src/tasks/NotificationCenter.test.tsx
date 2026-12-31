import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { AlertView } from "@/alerts/alerts";
import { listKey } from "@/api/live";
import type { Principal, Task } from "@/api/types";
import { AppLayout } from "@/layout/AppLayout";
import { setCenterOpen } from "@/tasks/center";
import { uuidTime } from "@/lib/format";
import {
  firstRead,
  forgetReadStates,
  LONG_TASK_MS,
  markAllRead,
  markRead,
  mergeRead,
  noticesOf,
  READ_CAP,
  READ_KEY,
  unreadOf,
} from "@/tasks/unread";
import { expectNoAxeViolations } from "@/test/axe";
import { backup, backupJob, NODE, vm } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const VIEWER: Principal = {
  user: "00000000-0000-0000-0000-000000000003",
  name: "viewer",
  role: "viewer",
};

const web = vm("web", "running");
const db = vm("db", "stopped");
const job = backupJob("nightly", 1);
const bk = backup("db-1", db, 1, { spec: { job: job.id } });

function t(n: number, op: object, target: string, status: Partial<Task["status"]>): Task {
  return {
    id: `019a0f3c-8a10-7000-8000-${String(n).padStart(12, "0")}`,
    name: `t${n}`,
    revision: 1,
    spec: { op, target, node: "n1" },
    status: { state: "pending", error: null, ...status },
  } as Task;
}

const TASKS = [
  t(1, { kind: "vm-migrate", node: "n2" }, web.id, {
    state: "running",
    progress: { stage: "copying-disks", done_bytes: 2 * 1024 ** 3, total_bytes: 4 * 1024 ** 3 },
  }),
  t(2, { kind: "vm-start" }, db.id, { state: "failed", error: "no firmware" }),
  t(3, { kind: "vm-backup", backup: bk.id }, db.id, { state: "failed", error: "pool full" }),
  t(4, { kind: "vm-stop" }, web.id, { state: "succeeded" }),
];

function alert(severity: AlertView["severity"], name: string): AlertView {
  return {
    rule: `r-${severity}`,
    rule_name: `${severity} rule`,
    severity,
    state: "firing",
    since: 1_793_761_200_000,
    subject: { kind: "node", id: NODE.id, name },
  } as AlertView;
}

beforeEach(() => {
  mockLists({ vm: [web, db], node: [NODE], backup: [bk], "backup-job": [job], task: TASKS });
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "n1", members: [] }),
    ),
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({
        alerts: [alert("info", "node-b"), alert("critical", "node-a")],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
});
afterEach(() => {
  setCenterOpen(false);
  localStorage.clear();
  forgetReadStates();
});

/** 읽음 저장값(사용자별 `center.read`). `seenAt` 0이면 지금 있는 알림이 모두 읽지 않은 것이다 */
const READ = `opl.${ADMIN.user}.${READ_KEY}`;
const unseen = () => localStorage.setItem(READ, JSON.stringify({ seenAt: 0, read: [] }));

function shell(as = ADMIN) {
  return renderPage(<AppLayout />, { path: "*", url: "/", as });
}

it("shows long-running tasks as a quiet ring, not a number, and opens the center with Shift+N", async () => {
  const { router } = shell();
  // 처음 보는 사용자는 "지금부터" 센다: 지난 실패 작업 둘은 읽지 않음이 아니다(지금 울리는 위험 경보 하나만 — 지금 있는
  // 문제다). 오래 도는 Task 1은 숫자가 아니라 고리
  const bell = await screen.findByRole("button", {
    name: "Tasks and alerts — 1 unread notification — 1 running",
  });
  expect(bell).toHaveAttribute("aria-keyshortcuts", "Shift+N");
  expect(bell.querySelector("[data-bell-running]")).not.toBeNull();
  expect(bell).toHaveTextContent(/^1$/);
  // "지금"은 이 브라우저의 시계가 아니라 받은 작업 가운데 가장 새 일의 시각(서버가 적은 값)이다
  expect(JSON.parse(localStorage.getItem(READ)!).seenAt).toBe(uuidTime(TASKS[2]!.id).getTime());
  fireEvent.keyDown(document.body, { key: "N", shiftKey: true });
  const center = await screen.findByRole("dialog", { name: "Tasks and alerts" });

  const running = await within(center).findByRole("list", { name: "Running (1)" });
  const migrate = await within(running).findByRole("link", { name: "Migrate web" });
  // 작업 이름은 상세 서랍을 연다(계획 77).
  expect(migrate).toHaveAttribute("href", "/?task=019a0f3c-8a10-7000-8000-000000000001");
  expect(within(running).getByRole("progressbar", { name: "Migrate web" })).toHaveAttribute(
    "aria-valuenow",
    "50",
  );
  expect(running).toHaveTextContent("Copying disks 50% (2.0/4.0 GiB)");

  const recent = within(center).getByRole("list", { name: "Recent tasks" });
  expect(
    within(recent)
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual([
    expect.stringContaining("Stop web"),
    expect.stringContaining("Back up db"),
    expect.stringContaining("Start db"),
  ]);
  expect(recent).toHaveTextContent("no firmware");
  // 정지는 다시 하기가 없다(성공).
  expect(
    within(recent)
      .getAllByRole("button")
      .map((b) => b.getAttribute("aria-label")),
  ).toEqual(["Retry: Back up db", "Retry: Start db"]);

  const alerts = await within(center).findByRole("list", { name: "Active alerts" });
  // 심각도 높은 것부터
  expect(within(alerts).getAllByRole("listitem")[0]).toHaveTextContent("critical rule");
  expect(within(center).getByRole("heading", { name: "Alerts (1 firing)" })).toBeInTheDocument();
  await expectNoAxeViolations(center, { disable: ["region"] });

  // 깊은 링크는 서랍을 닫고 그 화면으로 간다.
  await userEvent.click(within(alerts).getByRole("link", { name: "node-a" }));
  await waitFor(() => expect(router.state.location.pathname).toBe("/nodes/node-a"));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("retries a failed power operation and runs a backup job again", async () => {
  const start = vi.fn();
  const run = vi.fn();
  server.use(
    http.post(apiUrl("/vms/:key/actions/:action"), ({ params }) => {
      start(params.key, params.action);
      return HttpResponse.json(t(9, { kind: "vm-start" }, db.id, {}), { status: 202 });
    }),
    http.post(apiUrl("/backup-jobs/:key/run"), ({ params }) => {
      run(params.key);
      return HttpResponse.json(job);
    }),
  );
  shell();
  await userEvent.click(await screen.findByRole("button", { name: /^Tasks and alerts/ }));
  const center = await screen.findByRole("dialog", { name: "Tasks and alerts" });
  await userEvent.click(await within(center).findByRole("button", { name: "Retry: Start db" }));
  await waitFor(() => expect(start).toHaveBeenCalledWith(db.id, "start"));
  await userEvent.click(within(center).getByRole("button", { name: "Retry: Back up db" }));
  await waitFor(() => expect(run).toHaveBeenCalledWith(job.id));
  expect(
    await screen.findByText("nightly starts at the scheduler's next check."),
  ).toBeInTheDocument();
});

it("shows no retry to viewers", async () => {
  shell(VIEWER);
  await userEvent.click(await screen.findByRole("button", { name: /^Tasks and alerts/ }));
  const center = await screen.findByRole("dialog", { name: "Tasks and alerts" });
  const recent = await within(center).findByRole("list", { name: "Recent tasks" });
  expect(within(recent).queryAllByRole("button")).toEqual([]);
});

it("asks before retrying a force stop and sends one start per click", async () => {
  const calls = vi.fn();
  server.use(
    http.post(apiUrl("/vms/:key/actions/:action"), async ({ params, request }) => {
      calls(params.key, params.action, new URL(request.url).searchParams.get("mode"));
      await new Promise((r) => setTimeout(r, 50));
      return HttpResponse.json(t(9, { kind: "vm-start" }, db.id, {}), { status: 202 });
    }),
  );
  mockLists({
    vm: [web, db],
    node: [NODE],
    task: [
      t(2, { kind: "vm-start" }, db.id, { state: "failed", error: "no firmware" }),
      t(5, { kind: "vm-force-stop" }, web.id, { state: "failed", error: "busy" }),
    ],
  });
  shell();
  await userEvent.click(await screen.findByRole("button", { name: /^Tasks and alerts/ }));
  const center = await screen.findByRole("dialog", { name: "Tasks and alerts" });

  // 강제 정지는 다른 곳처럼 확인을 거친다.
  await userEvent.click(
    await within(center).findByRole("button", { name: "Retry: Force stop web" }),
  );
  const confirm = await screen.findByRole("alertdialog", { name: "Force stop web?" });
  expect(calls).not.toHaveBeenCalled();
  await userEvent.click(within(confirm).getByRole("button", { name: "Force stop" }));
  await waitFor(() => expect(calls).toHaveBeenCalledWith(web.id, "stop", "force"));
  calls.mockClear();

  // 시작은 바로 보내되, 요청 중에는 단추를 막는다.
  const startAgain = await within(center).findByRole("button", { name: "Retry: Start db" });
  await userEvent.dblClick(startAgain);
  await waitFor(() => expect(calls).toHaveBeenCalledWith(db.id, "start", null));
  await waitFor(() => expect(startAgain).toBeEnabled());
  expect(calls).toHaveBeenCalledTimes(1);
});

// 계획 85 리뷰 2: 서랍의 줄은 차분하게 드나들지만 늘 새 자료로 그린다 — 끝난 작업이 "진행 중"으로 보이면 안 된다
it("never shows a finished task as running while the drawer holds its row", async () => {
  const { queryClient } = shell();
  await screen.findByRole("button", { name: /^Tasks and alerts/ });
  fireEvent.keyDown(document.body, { key: "N", shiftKey: true });
  const center = await screen.findByRole("dialog", { name: "Tasks and alerts" });
  await within(center).findByRole("list", { name: "Running (1)" });
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
  try {
    const set = (items: Task[]) =>
      act(() => {
        queryClient.setQueryData(listKey("task"), (old: object) => ({ ...old, items }));
        // react-query는 구독자에게 타이머로 알린다
        vi.advanceTimersByTime(0);
      });
    const wait = (ms: number) => act(() => vi.advanceTimersByTime(ms));
    vi.setSystemTime(Date.now() + 3_600_000);
    wait(4_000);
    const start = (state: Task["status"]["state"]) => t(9, { kind: "vm-start" }, db.id, { state });
    // 새 작업이 돈다(한가하던 서랍: 곧바로 보인다)
    set([...TASKS, start("running")]);
    let running = within(center).getByRole("list", { name: "Running (2)" });
    expect(within(running).getAllByRole("listitem")[0]).toHaveTextContent("RunningStart db");
    // 1초 뒤 끝났다: 줄은 잠깐 제자리에 남지만 끝 상태로 보이고, 수는 1이고, "최근"에 두 번 나오지 않는다
    wait(1_000);
    set([...TASKS, start("succeeded")]);
    running = within(center).getByRole("list", { name: "Running (1)" });
    const row = within(running).getAllByRole("listitem")[0]!;
    expect(row).toHaveTextContent("SucceededStart db");
    expect(row).not.toHaveTextContent("Running");
    const recent = () => within(center).getByRole("list", { name: "Recent tasks" });
    expect(within(recent()).getAllByRole("listitem")).toHaveLength(3);
    // 다음 드나듦 때 "최근"으로 간다
    wait(5_000);
    expect(
      within(within(center).getByRole("list", { name: "Running (1)" })).getAllByRole("listitem"),
    ).toHaveLength(1);
    expect(within(recent()).getAllByRole("listitem")[0]).toHaveTextContent("SucceededStart db");
  } finally {
    vi.useRealTimers();
  }
});

// 계획 85-3: 진행 중 → 실패(24시간) → 최근(같은 작업은 묶어 5줄) — 성공 줄 여럿이 실패보다 먼저 나오지 않는다
it("orders the drawer running, failed in the last day, then recent tasks grouped into five rows", async () => {
  const now = Date.UTC(2026, 11, 3, 2, 0, 0);
  const atMs = (ms: number, n: number, op: object, status: Partial<Task["status"]>): Task => {
    const h = ms.toString(16).padStart(12, "0");
    return {
      ...t(n, op, web.id, status),
      id: `${h.slice(0, 8)}-${h.slice(8, 12)}-7000-8000-${String(n).padStart(12, "0")}`,
    };
  };
  const soak = Array.from({ length: 30 }, (_, i) =>
    atMs(
      now - 60_000 - i * 1000,
      100 + i,
      { kind: i % 2 ? "vm-force-stop" : "vm-start" },
      {
        state: "succeeded",
      },
    ),
  );
  mockLists({
    vm: [web, db],
    node: [NODE],
    task: [
      atMs(now - 1000, 1, { kind: "vm-migrate", node: "n2" }, { state: "running" }),
      atMs(now - 2000, 2, { kind: "vm-start" }, { state: "failed", error: "no firmware" }),
      atMs(now - 2 * 86_400_000, 3, { kind: "vm-stop" }, { state: "failed", error: "old" }),
      ...soak,
      ...Array.from({ length: 6 }, (_, i) =>
        atMs(now - 3_600_000 * (i + 2), 200 + i, { kind: "vm-reboot" }, { state: "succeeded" }),
      ),
    ],
  });
  vi.useFakeTimers({ toFake: ["Date"], now });
  try {
    shell();
    await userEvent.click(await screen.findByRole("button", { name: /^Tasks and alerts/ }));
    const center = await screen.findByRole("dialog", { name: "Tasks and alerts" });
    await within(center).findByRole("list", { name: "Recent tasks" });
    const lists = await within(center).findAllByRole("list");
    const names = lists.map((list) => list.getAttribute("aria-labelledby"));
    expect(names.indexOf("center-running")).toBeLessThan(names.indexOf("center-failed"));
    expect(names.indexOf("center-failed")).toBeLessThan(names.indexOf("center-recent"));
    const failed = within(center).getByRole("list", { name: "Failed (24 h, 1)" });
    expect(within(failed).getAllByRole("listitem")).toHaveLength(1);
    expect(failed).toHaveTextContent("Start web");
    expect(within(center).getByRole("link", { name: "View all failed tasks" })).toHaveAttribute(
      "href",
      "/tasks?status=failed&period=24h",
    );
    const recent = within(center).getByRole("list", { name: "Recent tasks" });
    const items = within(recent).getAllByRole("listitem");
    // 반복 시험 30줄은 두 줄로 — 시작 ×15, 강제 정지 ×15 — 그다음 재시작이 낱줄(1시간 넘게 떨어져 묶이지 않음)
    expect(items.map((li) => li.textContent)).toEqual([
      expect.stringContaining("Start VM ×15 · web"),
      expect.stringContaining("Force stop VM ×15 · web"),
      expect.stringContaining("Reboot web"),
      expect.stringContaining("Reboot web"),
      expect.stringContaining("Reboot web"),
    ]);
    expect(within(items[0]!).getByRole("link")).toHaveAttribute(
      "href",
      "/tasks?kind=vm-start&requester=auto&period=1h",
    );
    // 24시간이 지난 실패는 "최근"에 남지 않고 실패 칸에도 없다 — 5줄 밖
    expect(recent).not.toHaveTextContent("old");
  } finally {
    vi.useRealTimers();
  }
});

// 대시보드 2차(사용자: "종이 계속 1로 깜빡이고 숫자가 올라가지 않는다. 없애려면 '모두 읽음'을"): 숫자 = 읽지 않은 눈여겨볼 일
describe("bell unread count", () => {
  const me = ADMIN.user;
  const mine = { labels: { "requested-by": me } };
  const at = (n: number) => 1_796_000_000_000 + n * 1000;

  it("counts failed tasks, ringing alerts and my long tasks, never routine successes", () => {
    const quick = (n: number) => ({
      ...t(n, { kind: "vm-start" }, web.id, {
        state: "succeeded",
        started_at: at(n),
        finished_at: at(n) + 300,
      }),
      ...mine,
    });
    const long = {
      ...t(50, { kind: "vm-backup", backup: bk.id }, db.id, {
        state: "succeeded",
        started_at: at(50),
        finished_at: at(50) + LONG_TASK_MS,
      }),
      ...mine,
    };
    const othersLong = {
      ...long,
      id: long.id.replace(/50$/, "51"),
      labels: { "requested-by": "x" },
    };
    const failed = t(60, { kind: "vm-start" }, db.id, { state: "failed", finished_at: at(100) });
    // 반복 시험처럼 1초마다 시작·정지가 성공해도 세지 않는다
    const routine = Array.from({ length: 40 }, (_, i) => quick(i + 1));
    expect(noticesOf(routine, [], me)).toEqual([]);
    const got = noticesOf(
      [
        ...routine,
        long,
        othersLong,
        failed,
        t(70, { kind: "vm-start" }, db.id, { state: "running" }),
      ],
      [
        alert("critical", "node-a"),
        alert("info", "node-b"),
        { ...alert("warning", "n"), state: "pending" },
      ],
      me,
    );
    // 새것부터: 실패 · 내 오래 걸린 작업(50) · 울리는 경보(위험 — info·대기 중은 아니다)
    expect(got.map((n) => n.kind)).toEqual(["task-failed", "task-done", "alert"]);
  });

  it("counts up without re-animating, marks one or all read, and remembers it across reloads", async () => {
    unseen();
    const view = shell();
    // 실패 2 + 위험 경보 1(info는 세지 않는다). 도는 작업은 숫자에 들지 않는다
    const bell = await screen.findByRole("button", {
      name: "Tasks and alerts — 3 unread notifications — 1 running",
    });
    const badge = bell.querySelector("[data-bell-badge]")!;
    expect(badge).toHaveTextContent("3");
    // 숫자 알약은 깜박이지 않는다(나타날 때 한 번, 움직임 줄이기면 그것도 없음)
    expect(badge.className).not.toMatch(/animate-pulse|animate-ping|animate-bounce/);
    expect(badge.className).toMatch(/motion-safe:animate-in/);
    // 새 실패가 생기면 하나 오른다 — 같은 원소라 다시 나타나는 움직임이 없다. 성공한 작업은 올리지 않는다
    act(() => {
      view.queryClient.setQueryData(listKey("task"), (old: object) => ({
        ...old,
        items: [
          ...TASKS,
          t(8, { kind: "vm-stop" }, web.id, { state: "succeeded" }),
          t(9, { kind: "vm-start" }, web.id, { state: "failed", error: "boom" }),
        ],
      }));
    });
    await waitFor(() => expect(bell).toHaveAttribute("data-unread", "4"));
    expect(bell.querySelector("[data-bell-badge]")).toBe(badge);

    // 서랍을 여는 것만으로는 읽은 것이 되지 않는다
    await userEvent.click(bell);
    const center = await screen.findByRole("dialog", { name: "Tasks and alerts" });
    const notices = await within(center).findByRole("list", { name: "Notifications (4 unread)" });
    expect(within(notices).getAllByRole("listitem")).toHaveLength(4);
    expect(bell).toHaveAttribute("data-unread", "4");
    // 하나만 읽음
    await userEvent.click(within(notices).getByRole("button", { name: "Mark as read: Start web" }));
    await within(center).findByRole("list", { name: "Notifications (3 unread)" });
    expect(Object.keys(JSON.parse(localStorage.getItem(READ)!).read)).toHaveLength(1);
    // 읽은 줄은 남되 점·단추가 없다
    expect(within(notices).getAllByRole("listitem")).toHaveLength(4);
    expect(within(notices).queryByRole("button", { name: "Mark as read: Start web" })).toBeNull();
    await expectNoAxeViolations(center, { disable: ["region"] });
    // 모두 읽음
    await userEvent.click(within(center).getByRole("button", { name: "Mark all read" }));
    await within(center).findByRole("list", { name: "Notifications (0 unread)" });
    expect(within(center).getByRole("button", { name: "Mark all read" })).toBeDisabled();
    expect(bell.querySelector("[data-bell-badge]")).toBeNull();

    // 다시 열어도(저장에서 읽는다) 그대로다
    view.unmount();
    setCenterOpen(false);
    forgetReadStates();
    shell();
    const again = await screen.findByRole("button", { name: "Tasks and alerts — 1 running" });
    expect(again.querySelector("[data-bell-badge]")).toBeNull();
  });

  it("marks a notification read when its link is followed", async () => {
    unseen();
    mockLists({ vm: [web, db], node: [NODE], task: [TASKS[1]!] });
    shell();
    const bell = await screen.findByRole("button", { name: /unread notification/ });
    await userEvent.click(bell);
    const center = await screen.findByRole("dialog", { name: "Tasks and alerts" });
    const notices = await within(center).findByRole("list", { name: /^Notifications/ });
    await userEvent.click(await within(notices).findByRole("link", { name: /Start db/ }));
    await waitFor(() =>
      expect(Object.keys(JSON.parse(localStorage.getItem(READ)!).read)).toHaveLength(1),
    );
  });

  it("names the rules the cluster made by what they watch, not by their internal name", async () => {
    const made = {
      ...alert("warning", "pool/bk"),
      rule_name: "default-capacity-runway",
      condition: "capacity_runway",
    } as AlertView;
    server.use(
      http.get(apiUrl("/alerts"), () =>
        HttpResponse.json({ alerts: [made], unreachable: [], unsupported: [] }),
      ),
    );
    shell();
    await screen.findByRole("button", { name: /^Tasks and alerts — 1 unread/ });
    fireEvent.keyDown(document.body, { key: "N", shiftKey: true });
    const notices = await screen.findByRole("list", { name: /Notifications/ });
    expect(await within(notices).findByText(/pool\/bk/)).not.toHaveTextContent("default-");
  });

  // 리뷰 1: 경보의 `since`는 조건이 참이 된 때다 — 대기(`for`) 뒤에 울리는 경보는 울릴 때 이미 옛 시각이라, 시각으로 견주면
  // "모두 읽음"(또는 처음 본 때) 뒤에 울린 경보가 영영 숨는다. 경보는 id로 기억한다
  it("still notifies an alert that starts firing after mark-all-read, even though it began before", () => {
    const failed = t(60, { kind: "vm-start" }, db.id, { state: "failed", finished_at: at(60) });
    const waiting = {
      ...alert("critical", "node-a"),
      state: "pending",
      since: at(10),
    } as AlertView;
    const ringing = { ...alert("warning", "node-b"), since: at(5) } as AlertView;
    const before = noticesOf([failed], [waiting, ringing], me);
    // 지금 있는 것(실패 1, 울리는 경보 1)을 모두 읽음
    const read = markAllRead(firstRead([]), before);
    expect(unreadOf(before, read)).toEqual([]);
    // 대기하던 경보가 울리기 시작한다(`since`는 그대로 — "모두 읽음"보다 앞선 시각)
    const after = noticesOf([failed], [{ ...waiting, state: "firing" }, ringing], me);
    expect(unreadOf(after, read).map((n) => n.alert?.subject.name)).toEqual(["node-a"]);
    // 처음 보는 사용자도 마찬가지다: 지난 작업은 읽은 것, 울리는 경보는 읽지 않은 것
    expect(unreadOf(after, firstRead(after)).map((n) => n.kind)).toEqual(["alert", "alert"]);
    // 같은 경보가 풀렸다 다시 울리면(시작 시각이 다르다) 새 알림이다
    const again = noticesOf([], [{ ...ringing, since: at(500) }], me);
    expect(unreadOf(again, read)).toHaveLength(1);
  });

  it("uses server-stamped times, and folds old read marks into the seen time when the list is full", () => {
    const fail = (n: number) =>
      t(n, { kind: "vm-start" }, db.id, { state: "failed", finished_at: at(n) });
    const all = noticesOf(
      Array.from({ length: READ_CAP + 5 }, (_, i) => fail(i + 1)),
      [],
      me,
    );
    // "모두 읽음"의 시각은 가장 새 일의 시각(서버) — 브라우저 시계가 한참 뒤처져 있어도 맞다
    expect(markAllRead(firstRead([]), all).seenAt).toBe(at(READ_CAP + 5));
    // 하나씩 읽어 가면: 넘친 오래된 읽음은 시각으로 접힌다 — 다시 읽지 않음으로 나오지 않는다
    let state = firstRead([]);
    for (const n of [...all].reverse()) state = markRead(state, n);
    expect(Object.keys(state.read)).toHaveLength(READ_CAP);
    expect(state.seenAt).toBe(at(5));
    expect(unreadOf(all, state)).toEqual([]);
  });

  // 리뷰 1: 같은 브라우저의 두 탭 — 읽음은 합친다(낡은 탭이 다른 탭의 "모두 읽음"을 되돌리지 못한다)
  it("merges read state across tabs and follows another tab's mark-all-read", async () => {
    expect(
      mergeRead(
        { seenAt: 10, read: { a: 20, old: 5 }, alerts: ["x"] },
        { seenAt: 15, read: { b: 30, gone: 12 }, alerts: ["y"] },
      ),
    ).toEqual({ seenAt: 15, read: { a: 20, b: 30 }, alerts: ["x", "y"] });

    unseen();
    shell();
    const bell = await screen.findByRole("button", { name: /3 unread notifications/ });
    // 다른 탭이 "모두 읽음"을 눌렀다(저장이 바뀌고 `storage` 사건이 온다)
    const theirs = JSON.stringify({
      seenAt: uuidTime(TASKS[3]!.id).getTime(),
      read: {},
      alerts: noticesOf([], [alert("critical", "node-a")], me).map((n) => n.id),
    });
    act(() => {
      localStorage.setItem(READ, theirs);
      window.dispatchEvent(new StorageEvent("storage", { key: READ, newValue: theirs }));
    });
    await waitFor(() => expect(bell).toHaveAttribute("data-unread", "0"));
    // 이 탭이 그 뒤에 제 (옛) 읽음으로 무언가를 써도 저장된 "모두 읽음"은 그대로다
    await userEvent.click(bell);
    const center = await screen.findByRole("dialog", { name: "Tasks and alerts" });
    await userEvent.click(
      within(center).getByRole("button", { name: "Mark all read" }).closest("section")!,
    );
    expect(JSON.parse(localStorage.getItem(READ)!).seenAt).toBe(JSON.parse(theirs).seenAt);
    expect(JSON.parse(localStorage.getItem(READ)!).alerts).toEqual(JSON.parse(theirs).alerts);
  });
});
