import { subjectName } from "@/alerts/alerts";
import i18n from "@/i18n";
import type { Task } from "@/api/types";
import {
  alertRuleTitle,
  type AttentionItem,
  bundleFailures,
  groupAlerts,
  groupFailures,
  isDefaultRule,
  isSnoozed,
  orderItems,
  runwayDays,
  shortReason,
  snooze,
  SNOOZE_MS,
  targetGone,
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

it("puts wider impact first within the same urgency, then the newest", () => {
  const item = (id: string, impact: AttentionItem["impact"], at: number): AttentionItem => ({
    id,
    tone: "warning",
    impact,
    at,
    title: id,
    snoozable: true,
    kind: "task",
  });
  expect(
    orderItems([
      item("one-vm-new", 2, 9),
      item("cluster", 0, 1),
      item("many", 1, 5),
      item("one-vm-old", undefined, 3),
    ]).map((i) => i.id),
  ).toEqual(["cluster", "many", "one-vm-new", "one-vm-old"]);
});

describe("shortReason", () => {
  it("keeps the last meaningful clause without paths and ids", () => {
    expect(
      shortReason(
        "qemu-img failed: qemu-img: /var/lib/orbivisor-fault/pool/.01a27ed3-f1f4-70f7-a154-3ec8d48a0605.qcow2.ae3bd2ba-22eb-4233-8b7f-01649fa22658.part: Could not write qcow2 header: Input/output error",
      ),
    ).toBe("Input/output error");
  });

  it("reads the last line of a multi-line error", () => {
    expect(
      shortReason(
        "qemu-img failed: qemu-img: Failed to flush the L2 table cache: Input/output error\nqemu-img: /var/lib/x.part: Could not resize image: Failed to grow the L1 table: Input/output error",
      ),
    ).toBe("Input/output error");
  });

  it("skips a trailing bare word for the clause before it", () => {
    expect(shortReason("connect to 10.0.0.9:9000: connection refused")).toBe("connection refused");
    expect(shortReason("backup store s3: timeout")).toBe("backup store s3: timeout");
  });

  it("keeps the clause a trailing number belongs to", () => {
    expect(
      shortReason(
        'lvcreate failed: Volume group "labsan" has insufficient free space (813 extents): 1024 required.',
      ),
    ).toBe('Volume group "labsan" has insufficient free space (813 extents): 1024 required.');
  });

  it("cuts at 80 characters", () => {
    const out = shortReason(`failed: ${"very long reason ".repeat(10)}`);
    expect(out.length).toBeLessThanOrEqual(80);
    expect(out.endsWith("…")).toBe(true);
  });

  it("leaves a short plain sentence as it is", () => {
    expect(shortReason("VM was deleted")).toBe("VM was deleted");
    expect(shortReason("")).toBe("");
  });
});

describe("targetGone", () => {
  const failed = (kind: string, target: string, error: string | null, labels = {}) =>
    ({
      id: idAt(NOW, 1),
      labels,
      spec: { op: { kind }, node: "n1", target },
      status: { state: "failed", error },
    }) as unknown as Task;
  const vms = new Set(["vm-live"]);

  it("is true when the error says the target was deleted", () => {
    expect(targetGone(failed("vm-force-stop", "vm-live", "VM was deleted"), vms)).toBe(true);
  });

  it("is true for a VM task whose VM is no longer listed", () => {
    expect(targetGone(failed("vm-start", "vm-gone", "boom", { "target-kind": "vm" }), vms)).toBe(
      true,
    );
    expect(targetGone(failed("vm-start", "vm-live", "boom", { "target-kind": "vm" }), vms)).toBe(
      false,
    );
  });

  it("does not guess before the VM list is read, nor for tasks that create the VM", () => {
    expect(
      targetGone(failed("vm-start", "vm-gone", "boom", { "target-kind": "vm" }), undefined),
    ).toBe(false);
    expect(
      targetGone(failed("backup-restore", "vm-new", "boom", { "target-kind": "vm" }), vms),
    ).toBe(false);
    expect(targetGone(failed("volume-create", "vol-1", "Input/output error"), vms)).toBe(false);
  });
});

it("bundles failures of the same kind and cause across targets, newest first", () => {
  const groups = groupFailures(
    [
      t(1 * HOUR, 1, "volume-create", "v1", "failed"),
      t(2 * HOUR, 2, "volume-create", "v2", "failed"),
      t(3 * HOUR, 3, "volume-create", "v2", "failed"),
      t(4 * HOUR, 4, "vm-start", "a", "failed"),
    ],
    NOW,
    keyOf,
  );
  const bundles = bundleFailures(groups, (task) =>
    task.spec.op.kind === "volume-create" ? "Input/output error" : "other",
  );
  expect(
    bundles.map((b) => [b.key, b.count, b.targets, b.latest.status.error, b.groups.length]),
  ).toEqual([
    ["volume-create|Input/output error", 3, 2, "boom 1", 2],
    ["vm-start|other", 1, 1, "boom 4", 1],
  ]);
});

describe("경보 줄(계획 120)", () => {
  const a = (rule: string, name: string, condition = "node_metric", value?: number) => ({
    rule,
    rule_name: name,
    condition,
    since: 0,
    ...(value !== undefined && { value }),
  });

  it("기본 규칙은 이름이 default-로 시작한다", () => {
    expect(isDefaultRule(a("r", "default-capacity-runway"))).toBe(true);
    expect(isDefaultRule(a("r", "cpu-high"))).toBe(false);
  });

  it("기본 규칙은 규칙 화면과 같은 조건 종류의 말로, 조건을 모르면 이름에서 읽는다", () => {
    const t = i18n.getFixedT("ko");
    expect(alertRuleTitle(t, "default-sdn-quorum-lost", "sdn_quorum_lost")).toBe("SDN 정족수 상실");
    expect(alertRuleTitle(t, "default-capacity-runway")).toBe("용량 소진 예상");
    expect(alertRuleTitle(t, "cpu-high", "node_metric")).toBe("cpu-high");
    // "SDN 경보 켜기"가 만든 규칙
    expect(alertRuleTitle(t, "sdn-lb-no-members")).toBe("로드 밸런서에 정상 대상 없음");
    expect(alertRuleTitle(t, "sdn-lb-no-members", "node_metric")).toBe("sdn-lb-no-members");
    expect(alertRuleTitle(i18n.getFixedT("en"), "default-sdn-quorum-lost")).not.toContain(
      "default-",
    );
  });

  it("노드마다 따로인 대상은 노드까지 보인다", () => {
    const pool = { kind: "pool", id: "p", name: "local" } as const;
    expect(subjectName({ ...pool, node: "n1" })).toBe("local@n1");
    expect(subjectName(pool)).toBe("local");
  });

  it("같은 규칙은 한 묶음, 처음 나온 순서", () => {
    const list = [a("x", "x"), a("y", "y"), a("x", "x2")];
    expect(groupAlerts(list).map((g) => g.map((v) => v.rule_name))).toEqual([["x", "x2"], ["y"]]);
  });

  it("남은 날은 용량 가득 예상의 값에서만", () => {
    expect(runwayDays(a("r", "n", "capacity_runway", 12.4))).toBe(12);
    expect(runwayDays(a("r", "n", "capacity_runway"))).toBeUndefined();
    expect(runwayDays(a("r", "n", "pool_usage", 90))).toBeUndefined();
  });
});
