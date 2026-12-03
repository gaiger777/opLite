import type { Task } from "@/api/types";
import {
  GROUP_GAP_MS,
  groupTasks,
  matchesFilter,
  rowMemory,
  matchesStatus,
  taskDuration,
  taskRows,
} from "@/tasks/group";
import { TASK_LABELS } from "@/tasks/target";

const T0 = Date.UTC(2026, 11, 3, 10, 0, 0);
const hex = (n: number, width: number) => n.toString(16).padStart(width, "0");
let seq = 0;

/** 시각 `ms`에 만든 작업(id가 UUIDv7) */
function at(
  ms: number,
  kind: Task["spec"]["op"]["kind"] = "vm-start",
  extra: { state?: Task["status"]["state"]; error?: string; by?: string; node?: string } = {},
): Task {
  seq += 1;
  const h = hex(ms, 12);
  return {
    id: `${h.slice(0, 8)}-${h.slice(8, 12)}-7000-8000-${hex(seq, 12)}`,
    name: `t${seq}`,
    revision: 1,
    labels: extra.by ? { [TASK_LABELS.requestedBy]: extra.by } : {},
    spec: { op: { kind }, target: "vm-1", node: extra.node ?? "n1" },
    status: { state: extra.state ?? "succeeded", error: extra.error ?? null },
  } as Task;
}

const sizes = (tasks: Task[]) => groupTasks(tasks).map((row) => row.tasks.length);

it("groups the same kind by the same requester while each task follows the last within a minute", () => {
  // 새것부터: 0초, -60초(경계 안), -120초(앞 작업과 꼭 1분), -180.001초(1분 넘음)
  const tasks = [
    at(T0),
    at(T0 - GROUP_GAP_MS),
    at(T0 - 2 * GROUP_GAP_MS),
    at(T0 - 3 * GROUP_GAP_MS - 1),
  ];
  const rows = groupTasks(tasks);
  expect(rows.map((row) => row.tasks.length)).toEqual([3, 1]);
  // 처음 보는 묶음의 id는 가장 새 구성원의 id(낱 작업과 같은 꼴 — 접두사 없음)
  expect(rows[0]!.id).toBe(tasks[0]!.id);
  expect(rows[1]!.id).toBe(tasks[3]!.id);
});

it("keeps kinds apart even when they alternate (a soak's start and force stop)", () => {
  const tasks = Array.from({ length: 8 }, (_, i) =>
    at(T0 - i * 1000, i % 2 === 0 ? "vm-start" : "vm-force-stop"),
  );
  const rows = groupTasks(tasks);
  expect(rows.map((row) => [row.tasks[0]!.spec.op.kind, row.tasks.length])).toEqual([
    ["vm-start", 4],
    ["vm-force-stop", 4],
  ]);
});

it("never groups failures, running tasks or successes with a warning, and splits requesters", () => {
  const tasks = [
    at(T0, "vm-start", { state: "failed", error: "boom" }),
    at(T0 - 1000, "vm-start", { state: "failed", error: "boom" }),
    at(T0 - 2000, "vm-start", { state: "running" }),
    at(T0 - 3000, "vm-start", { error: "left a copy" }),
    at(T0 - 4000, "vm-start", { by: "alice" }),
    at(T0 - 5000, "vm-start", { by: "bob" }),
    at(T0 - 6000, "vm-start", { by: "alice" }),
  ];
  const rows = groupTasks(tasks);
  expect(rows.map((row) => row.tasks.length)).toEqual([1, 1, 1, 1, 2, 1]);
  // 실패·진행 중·경고는 제 id 그대로의 낱줄
  expect(rows.slice(0, 4).map((row) => row.id)).toEqual(tasks.slice(0, 4).map((task) => task.id));
  // 실패가 사이에 끼어도 묶음은 이어진다
  expect(
    sizes([at(T0), at(T0 - 1000, "vm-start", { state: "failed", error: "x" }), at(T0 - 2000)]),
  ).toEqual([2, 1]);
});

it("lists a group's tasks under it only when it is open, and nothing when grouping is off", () => {
  const tasks = [at(T0), at(T0 - 1000), at(T0 - 2000, "vm-stop")];
  const [group] = groupTasks(tasks);
  expect(taskRows(tasks, true, new Set()).map((row) => row.tasks.length)).toEqual([2, 1]);
  const open = taskRows(tasks, true, new Set([group!.id]));
  // 펼친 낱줄은 `c:` — 묶음 줄(구성원의 id를 쓴다)과 겹치지 않는다
  expect(open.map((row) => [row.id, row.child ?? false])).toEqual([
    [group!.id, false],
    [`c:${tasks[0]!.id}`, true],
    [`c:${tasks[1]!.id}`, true],
    [tasks[2]!.id, false],
  ]);
  expect(open[1]!.of).toBe(open[0]);
  expect(taskRows(tasks, false, new Set()).map((row) => row.id)).toEqual(
    tasks.map((task) => task.id),
  );
});

// 리뷰 1: 줄 id는 상태가 바뀌어도, 묶음이 자라거나 꼬리를 잃어도 그대로다(차분한 표가 줄을 빼고 새로 끼우지 않게)
it("keeps one row id while a task finishes, a single row becomes a group and a group loses its tail", () => {
  const running = at(T0, "vm-backup", { state: "running" });
  const before = groupTasks([running]);
  const done = { ...running, status: { state: "succeeded", error: null } } as Task;
  const failed = { ...running, status: { state: "failed", error: "x" } } as Task;
  expect(groupTasks([done], rowMemory(before))[0]!.id).toBe(running.id);
  expect(groupTasks([failed], rowMemory(before))[0]!.id).toBe(running.id);
  // 낱줄 → 새 작업이 들어와 묶음: 낱줄의 id를 이어받는다
  const one = [at(T0 - 5000)];
  const first = groupTasks(one);
  const two = [at(T0), ...one];
  const grown = groupTasks(two, rowMemory(first));
  expect(grown).toHaveLength(1);
  expect(grown[0]!.id).toBe(first[0]!.id);
  // 가장 오래된 구성원이 빠져도(기간·서버 정리) 묶음은 그 id 그대로
  const three = [at(T0 + 5000), ...two];
  const g = groupTasks(three, rowMemory(grown));
  const tail = groupTasks(three.slice(0, 2), rowMemory(g));
  expect(tail[0]!.id).toBe(first[0]!.id);
  // 묶음이 둘로 갈라지면 한쪽만 이어받는다(id가 겹치지 않는다)
  const split = groupTasks(
    [three[0]!, three[2]!].map((task, i) => ({
      ...task,
      id: task.id,
      ...(i === 1 && { spec: { ...task.spec, op: { kind: "vm-stop" } } }),
    })) as Task[],
    rowMemory(g),
  );
  expect(new Set(split.map((row) => row.id)).size).toBe(split.length);
});

it("filters by kind, node, requester, period and text, and by status chip", () => {
  const mine = "u-1";
  const tasks = [
    at(T0, "vm-start", { by: mine }),
    at(T0 - 2 * 3_600_000, "vm-backup", { node: "n2" }),
    at(T0 - 3000, "vm-stop", { state: "failed", error: "x", by: "u-2" }),
    at(T0 - 4000, "vm-stop", { state: "pending" }),
  ];
  const none = { q: "", kind: "", node: "", requester: "", period: "" };
  const text = (task: Task) => `${task.spec.op.kind} ${task.name}`;
  const pick = (filter: Partial<typeof none>) =>
    tasks
      .filter((task) => matchesFilter(task, { ...none, ...filter }, text, T0))
      .map((task) => task.name);
  const names = tasks.map((task) => task.name);
  expect(pick({})).toEqual(names);
  expect(pick({ kind: "vm-stop" })).toEqual([names[2], names[3]]);
  expect(pick({ node: "n2" })).toEqual([names[1]]);
  expect(pick({ requester: mine })).toEqual([names[0]]);
  expect(pick({ requester: "auto" })).toEqual([names[1], names[3]]);
  expect(pick({ period: "1h" })).toEqual([names[0], names[2], names[3]]);
  expect(pick({ q: "BACKUP" })).toEqual([names[1]]);
  const status = (s: string) =>
    tasks.filter((task) => matchesStatus(task, s, mine)).map((task) => task.name);
  expect(status("")).toEqual(names);
  expect(status("running")).toEqual([names[3]]);
  expect(status("failed")).toEqual([names[2]]);
  expect(status("mine")).toEqual([names[0]]);
});

it("measures how long a finished task took", () => {
  const task = at(T0);
  expect(taskDuration(task)).toBeUndefined();
  task.status.started_at = T0;
  task.status.finished_at = T0 + 12_000;
  expect(taskDuration(task)).toBe(12_000);
});
