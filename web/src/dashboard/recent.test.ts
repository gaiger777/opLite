import type { AlertView, NotificationRecord } from "@/alerts/alerts";
import type { Task } from "@/api/types";
import { recentRows } from "@/dashboard/recent";

const NOW = Date.UTC(2026, 11, 17, 9);
const HOUR = 60 * 60 * 1000;

function idAt(ms: number, n: number): string {
  const hex = ms.toString(16).padStart(12, "0");
  return `${hex.slice(0, 8)}-${hex.slice(8)}-7000-8000-${n.toString(16).padStart(12, "0")}`;
}

function task(ago: number, n: number, kind: string, target: string, state: string): Task {
  return {
    id: idAt(NOW - ago, n),
    spec: { op: { kind }, node: "n1", target },
    status: { state, error: state === "failed" ? "boom" : null },
  } as unknown as Task;
}

const rec = (
  ago: number,
  state: NotificationRecord["state"],
  rule = "node-offline",
  subject = "svc02",
): NotificationRecord => ({ at: NOW - ago, node: "svc01", ok: true, state, rule, subject });

const alert = (since: number, severity = "critical", rule = "pool-full"): AlertView =>
  ({
    rule: "r1",
    rule_name: rule,
    severity,
    state: "firing",
    since,
    condition: "pool_usage",
    subject: { kind: "storage-pool", id: "p1", name: "local" },
  }) as unknown as AlertView;

it("lists failed tasks of the last day newest first, marking ones a later success settled", () => {
  const rows = recentRows({
    tasks: [
      task(5 * HOUR, 1, "vm-backup", "db", "failed"),
      task(4 * HOUR, 2, "vm-backup", "db", "succeeded"),
      task(3 * HOUR, 3, "volume-create", "v1", "failed"),
      task(30 * HOUR, 4, "vm-start", "a", "failed"),
      task(2 * HOUR, 5, "vm-start", "a", "succeeded"),
    ],
    records: [],
    active: [],
    now: NOW,
  });
  expect(rows.map((r) => [r.task?.slice(-1), r.recovered])).toEqual([
    ["3", false],
    ["1", true],
  ]);
});

it("keeps HA recoveries, bond problems and lease losses even when they succeeded", () => {
  const rows = recentRows({
    tasks: [
      task(1 * HOUR, 1, "vm-ha-recover", "web", "succeeded"),
      task(2 * HOUR, 2, "bond-degraded", "svc02", "succeeded"),
      task(3 * HOUR, 3, "vm-ha-recover", "web", "running"),
      task(4 * HOUR, 4, "node-lease-lost", "svc02", "succeeded"),
    ],
    records: [],
    active: [],
    now: NOW,
  });
  expect(rows.map((r) => [r.task?.slice(-1), r.tone])).toEqual([
    ["1", "info"],
    ["2", "warning"],
    ["4", "warning"],
  ]);
});

it("joins a firing alert to its resolve once, even when sent to several targets", () => {
  const rows = recentRows({
    tasks: [],
    records: [
      rec(3 * HOUR, "firing"),
      rec(3 * HOUR - 1000, "firing"),
      rec(2 * HOUR, "resolved"),
      rec(2 * HOUR - 1000, "resolved"),
      rec(1 * HOUR, "test"),
    ],
    active: [],
    now: NOW,
  });
  expect(rows).toEqual([
    {
      id: `alert:node-offline|svc02:${NOW - 3 * HOUR}`,
      at: NOW - 3 * HOUR,
      kind: "alert",
      tone: "warning",
      title: "node-offline · svc02",
      recovered: true,
    },
  ]);
});

it("shows a resolve whose firing is older than the window, and events once", () => {
  const rows = recentRows({
    tasks: [],
    records: [
      rec(2 * HOUR, "resolved"),
      rec(1 * HOUR, "event", "ha-recovery", "web"),
      rec(1 * HOUR - 500, "event", "ha-recovery", "web"),
    ],
    active: [],
    now: NOW,
  });
  expect(rows.map((r) => [r.title, r.tone, r.recovered])).toEqual([
    ["ha-recovery · web", "info", false],
    ["node-offline · svc02", "warning", true],
  ]);
});

it("adds alerts that started in the window and still fire, once, with their severity", () => {
  const rows = recentRows({
    tasks: [],
    records: [rec(1 * HOUR, "firing", "pool-full", "local")],
    active: [alert(NOW - 1 * HOUR), alert(NOW - 30 * HOUR, "warning", "cpu-hot")],
    now: NOW,
  });
  expect(rows.map((r) => [r.title, r.tone, r.recovered])).toEqual([
    ["pool-full · local", "danger", false],
  ]);
  const silent = recentRows({
    tasks: [],
    records: [],
    active: [alert(NOW - HOUR, "warning")],
    now: NOW,
  });
  expect(silent.map((r) => [r.title, r.tone])).toEqual([["pool-full · local", "warning"]]);
});

it("names alert rules with the given title, from the condition when the alert is active", () => {
  const seen: [string, string | undefined][] = [];
  const rows = recentRows({
    tasks: [],
    records: [rec(2 * HOUR, "firing", "default-sdn-quorum-lost", "sdn")],
    active: [alert(NOW - HOUR, "warning", "default-pool-usage")],
    now: NOW,
    ruleTitle: (name, condition) => {
      seen.push([name, condition]);
      return name.toUpperCase();
    },
  });
  expect(rows.map((r) => r.title)).toEqual([
    "DEFAULT-POOL-USAGE · local",
    "DEFAULT-SDN-QUORUM-LOST · sdn",
  ]);
  expect(seen).toContainEqual(["default-pool-usage", "pool_usage"]);
});

it("starts the window at the given time (since the login before this one)", () => {
  const tasks = [
    task(30 * HOUR, 1, "vm-start", "a", "failed"),
    task(3 * HOUR, 2, "volume-create", "v1", "failed"),
    task(50 * HOUR, 3, "vm-stop", "b", "failed"),
  ];
  const since = NOW - 40 * HOUR;
  const rows = recentRows({
    tasks,
    records: [rec(35 * HOUR, "firing"), rec(45 * HOUR, "firing", "pool-full")],
    active: [alert(NOW - 39 * HOUR), alert(NOW - 41 * HOUR, "warning", "disk-full")],
    now: NOW,
    since,
  });
  expect(rows.map((r) => r.task?.slice(-1) ?? r.title)).toEqual([
    "2",
    "1",
    "node-offline · svc02",
    "pool-full · local",
  ]);
  // 창을 주지 않으면 지난 24시간
  expect(
    recentRows({ tasks, records: [], active: [], now: NOW }).map((r) => r.task?.slice(-1)),
  ).toEqual(["2"]);
});
