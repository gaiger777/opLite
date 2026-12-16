import type { Task } from "@/api/types";
import {
  type AttentionItem,
  groupFailures,
  isSnoozed,
  orderItems,
  snooze,
  SNOOZE_MS,
} from "@/dashboard/attentionItems";

/** UUIDv7 id: 앞 48비트가 ms 시각 */
function idAt(ms: number, n: number): string {
  const hex = ms.toString(16).padStart(12, "0");
  return `${hex.slice(0, 8)}-${hex.slice(8)}-7000-8000-${n.toString(16).padStart(12, "0")}`;
}

const NOW = Date.UTC(2026, 11, 16, 12);
const HOUR = 60 * 60 * 1000;

function t(ago: number, n: number, kind: string, target: string, state: string): Task {
  return {
    id: idAt(NOW - ago, n),
    spec: { op: { kind, vm: target }, node: "n1" },
    status: { state, error: state === "failed" ? `boom ${n}` : null },
  } as unknown as Task;
}
const keyOf = (task: Task) =>
  `${task.spec.op.kind}|${(task.spec.op as unknown as { vm: string }).vm}`;

afterEach(() => localStorage.clear());

it("groups failures of the same job in the last day and keeps the newest", () => {
  const groups = groupFailures(
    [
      t(1 * HOUR, 1, "vm-backup", "a", "failed"),
      t(2 * HOUR, 2, "vm-backup", "a", "failed"),
      t(3 * HOUR, 3, "vm-start", "b", "failed"),
      t(30 * HOUR, 4, "vm-backup", "a", "failed"),
    ],
    NOW,
    keyOf,
  );
  expect(groups.map((g) => [g.key, g.count, g.latest.status.error])).toEqual([
    ["vm-backup|a", 2, "boom 1"],
    ["vm-start|b", 1, "boom 3"],
  ]);
});

it("drops a failure that a later success of the same job settled", () => {
  const groups = groupFailures(
    [
      t(1 * HOUR, 1, "vm-backup", "a", "succeeded"),
      t(2 * HOUR, 2, "vm-backup", "a", "failed"),
      t(3 * HOUR, 3, "vm-start", "b", "succeeded"),
      t(1 * HOUR, 4, "vm-start", "b", "failed"),
    ],
    NOW,
    keyOf,
  );
  expect(groups.map((g) => g.key)).toEqual(["vm-start|b"]);
});

it("orders by urgency, then newest first", () => {
  const item = (id: string, tone: AttentionItem["tone"], at: number): AttentionItem => ({
    id,
    tone,
    at,
    title: id,
    snoozable: true,
    kind: "task",
  });
  expect(
    orderItems([
      item("todo", "todo", 9),
      item("old-warn", "warning", 1),
      item("info", "info", 10),
      item("new-warn", "warning", 5),
      item("danger", "danger", 0),
    ]).map((i) => i.id),
  ).toEqual(["danger", "new-warn", "old-warn", "todo", "info"]);
});

it("puts an item off for a week for that user only", () => {
  snooze("alice", "setup:pool", NOW);
  expect(isSnoozed("alice", "setup:pool", NOW + SNOOZE_MS - 1)).toBe(true);
  expect(isSnoozed("alice", "setup:pool", NOW + SNOOZE_MS)).toBe(false);
  expect(isSnoozed("bob", "setup:pool", NOW)).toBe(false);
});
