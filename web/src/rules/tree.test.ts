import { readFileSync } from "node:fs";

import {
  blockPaths,
  blocksInMessage,
  type Block,
  defaultLeaf,
  evaluatorOf,
  fromTerm,
  groupBlock,
  height,
  HW_KINDS,
  insert,
  isEventKind,
  isGroup,
  joinTo,
  kindFits,
  linkChoices,
  leafBlock,
  leafOfKind,
  leaves,
  locality,
  needsBuilder,
  soleLeaf,
  subjectOf,
  TREE_KINDS,
  move,
  remove,
  shapeProblems,
  toCondition,
  toTerm,
  type Condition,
  type Term,
  unwrap,
  update,
  withinLimits,
  wrap,
} from "@/rules/tree";

const FIXTURE = JSON.parse(
  readFileSync(
    `${import.meta.dirname}/../../../crates/orbivisor-types/tests/fixtures/rule-expr.json`,
    "utf8",
  ),
) as { cases: { term: Term }[] };

const cpu = (value: number) => leafBlock({ kind: "node_metric", metric: "cpu", op: "gt", value });
const mem = (value: number) =>
  leafBlock({ kind: "node_metric", metric: "mem_percent", op: "gt", value });

/** 비교용: id를 뺀 조건 */
const cond = (b: Block) => toCondition(b);

it("turns every term of the shared table into blocks and back", () => {
  for (const { term } of FIXTURE.cases) {
    expect(toTerm(fromTerm(term))).toEqual(term);
  }
});

it("finds the block of a server error path", () => {
  const root = fromTerm({
    kind: "all",
    of: [
      { kind: "node_metric", metric: "cpu", op: "gt", value: 90 },
      {
        kind: "not",
        of: [
          {
            kind: "any",
            of: [{ kind: "bond_degraded" }, { kind: "node_offline" }],
          },
        ],
      },
    ],
  } as Condition);
  const paths = blockPaths(root);
  const [first, negated] = (root.cond as { of: Block[] }).of;
  expect(paths.get(first!.id)).toEqual({ outer: "condition.of[0]", inner: "condition.of[0]" });
  expect(paths.get(negated!.id)).toEqual({
    outer: "condition.of[1]",
    inner: "condition.of[1].of[0]",
  });
  const offline = leaves(root)[2]!;
  expect(paths.get(offline.id)!.outer).toBe("condition.of[1].of[0].of[1]");
  expect(blocksInMessage(root, "condition.of[0]: the threshold must be a finite number")).toEqual([
    first!.id,
  ]);
  expect(
    blocksInMessage(
      root,
      "condition.of[0] (cpu) is evaluated on each node and condition.of[1].of[0].of[1] (node_offline) on the leader; split them into two rules",
    ),
  ).toEqual([first!.id, offline.id]);
  expect(blocksInMessage(root, "condition.of[1].of[0]: any inside any")).toEqual([negated!.id]);
  expect(blocksInMessage(root, "give at most 16 targets")).toEqual([]);
});

it("keeps groups in the shape the server takes", () => {
  const a = cpu(1);
  const b = cpu(2);
  const c = cpu(3);
  const inner = groupBlock("any", [b, c]);
  let root = groupBlock("all", [a, inner]);
  // 빼서 하나만 남은 묶음은 그 항이 된다.
  root = remove(root, c.id);
  expect(cond(root)).toEqual({ kind: "all", of: [toTerm(a), toTerm(b)] });
  // 같은 종류 묶음을 넣으면 편다.
  root = insert(root, root.id, 2, groupBlock("all", [cpu(4), cpu(5)]));
  expect(leaves(root).map((l) => toTerm(l))).toHaveLength(4);
  expect((root.cond as { of: Block[] }).of).toHaveLength(4);
  // 지속 시간이 붙은 하나짜리 묶음은 지속 시간을 항으로 옮긴다.
  const timed = { ...groupBlock("any", [mem(9)]), forSecs: 60 };
  root = insert(root, root.id, 0, timed);
  expect(toTerm((root.cond as { of: Block[] }).of[0]!)).toEqual({
    kind: "node_metric",
    metric: "mem_percent",
    op: "gt",
    value: 9,
    for_secs: 60,
  });
});

it("moves, wraps and unwraps blocks", () => {
  const a = cpu(1);
  const b = cpu(2);
  const c = cpu(3);
  let root = groupBlock("all", [a, b, c]);
  root = move(root, c.id, root.id, 0);
  expect(leaves(root).map((l) => l.id)).toEqual([c.id, a.id, b.id]);
  root = move(root, c.id, root.id, 3);
  expect(leaves(root).map((l) => l.id)).toEqual([a.id, b.id, c.id]);
  const extra = mem(5);
  root = wrap(root, b.id, "any", extra);
  const group = (root.cond as { of: Block[] }).of[1]!;
  expect(toTerm(group)).toEqual({ kind: "any", of: [toTerm(b), toTerm(extra)] });
  // 자기 안으로는 옮기지 않는다.
  expect(move(root, group.id, group.id, 0)).toBe(root);
  // 묶음 밖으로 꺼내기
  root = move(root, extra.id, root.id, 0);
  expect(leaves(root).map((l) => l.id)).toEqual([extra.id, a.id, b.id, c.id]);
  root = wrap(root, a.id, "any", mem(6));
  const g2 = (root.cond as { of: Block[] }).of[1]!;
  root = unwrap(root, g2.id);
  expect((root.cond as { of: Block[] }).of).toHaveLength(5);
  // 아님 켜고 끄기
  root = update(root, a.id, (x) => ({ ...x, not: true }));
  expect((cond(root) as { of: Term[] }).of[1]).toEqual({ kind: "not", of: [toTerm(a)] });
});

/** 트리를 짧은 글로: `1 & (2 | 3)` — 잎은 문턱 값 */
function shape(b: Block, top = true): string {
  if (!isGroup(b.cond)) {
    return `${b.not ? "!" : ""}${(b.cond as { value: number }).value}`;
  }
  const text = b.cond.of.map((c) => shape(c, false)).join(b.cond.kind === "all" ? " & " : " | ");
  return `${b.not ? "!" : ""}${top && !b.not ? text : `(${text})`}`;
}

it("joins a new condition to a block with and/or", () => {
  const [a, b] = [cpu(1), cpu(2)];
  const root = groupBlock("all", [a, b]);
  // 같은 연결이면 그 뒤에, 다른 연결이면 그 조건과 새 조건만 묶는다.
  expect(shape(joinTo(root, a.id, "all", cpu(9)))).toBe("1 & 9 & 2");
  expect(shape(joinTo(root, b.id, "any", cpu(9)))).toBe("1 & (2 | 9)");
  // 맨 위에 다른 연결을 더하면 지금까지가 한 묶음이 된다.
  expect(shape(joinTo(root, root.id, "all", cpu(9)))).toBe("1 & 2 & 9");
  expect(shape(joinTo(root, root.id, "any", cpu(9)))).toBe("(1 & 2) | 9");
  // 조건이 하나뿐이면 묶을 것이 없다.
  const one = groupBlock("all", [cpu(1)]);
  expect(shape(joinTo(one, one.id, "any", cpu(9)))).toBe("1 | 9");
  expect(shape(joinTo(one, leaves(one)[0]!.id, "any", cpu(9)))).toBe("1 | 9");
  // 맨 위에 지속 시간이 붙은 묶음 하나만 있을 때 안쪽 조건에 잇기
  const timed = { ...groupBlock("any", [cpu(1), cpu(2)]), forSecs: 60 };
  const lone = groupBlock("all", [timed]);
  expect(shape(joinTo(lone, leaves(lone)[1]!.id, "all", cpu(9)))).toBe("(1 | (2 & 9))");
});

it("offers every way to change the link between two blocks", () => {
  const texts = (root: Block, group: string, index: number) =>
    linkChoices(root, group, index).map((c) => [c.how, shape(c.root), shape(c.group)]);
  const two = groupBlock("all", [cpu(1), cpu(2)]);
  expect(texts(two, two.id, 1)).toEqual([["all", "1 | 2", "1 | 2"]]);
  const three = groupBlock("all", [cpu(1), cpu(2), cpu(3)]);
  expect(texts(three, three.id, 2)).toEqual([
    ["pair", "1 & (2 | 3)", "1 & (2 | 3)"],
    ["split", "(1 & 2) | 3", "(1 & 2) | 3"],
    ["all", "1 | 2 | 3", "1 | 2 | 3"],
  ]);
  expect(texts(three, three.id, 1).map((c) => c[1])).toEqual([
    "(1 | 2) & 3",
    "1 | (2 & 3)",
    "1 | 2 | 3",
  ]);
  // 안쪽 묶음: 바꾼 묶음만 `group`으로, 바깥과 같은 연결이 되면 바깥에 펴진다.
  const inner = groupBlock("any", [cpu(2), cpu(3)]);
  const nested = groupBlock("all", [cpu(1), inner]);
  expect(texts(nested, inner.id, 1)).toEqual([["all", "1 & 2 & 3", "2 & 3"]]);
  // 이웃이 이미 "또는" 묶음이면 그 묶음에 든다.
  const beside = groupBlock("all", [cpu(1), groupBlock("any", [cpu(2), cpu(3)]), cpu(4)]);
  expect(texts(beside, beside.id, 2)[0]).toEqual(["pair", "1 & (2 | 3 | 4)", "1 & (2 | 3 | 4)"]);
});

it("lifts the only group left to the top", () => {
  const a = cpu(1);
  const root = remove(groupBlock("all", [a, groupBlock("any", [cpu(2), cpu(3)])]), a.id);
  expect(shape(root)).toBe("2 | 3");
  // 아님·지속 시간이 붙은 묶음은 그대로 둔다(규칙의 지속 시간과 뜻이 다르다).
  const b = cpu(1);
  const timed = { ...groupBlock("any", [cpu(2), cpu(3)]), forSecs: 60 };
  expect(shape(remove(groupBlock("all", [b, timed]), b.id))).toBe("(2 | 3)");
});

it("counts depth and leaves like the server limits", () => {
  const deep = groupBlock("all", [
    cpu(1),
    groupBlock("any", [cpu(2), groupBlock("all", [cpu(3), cpu(4)])]),
  ]);
  expect(height(deep)).toBe(4);
  expect(withinLimits(deep)).toBe(true);
  const deeper = update(deep, leaves(deep)[3]!.id, (b) => ({ ...b, not: true }));
  expect(height(deeper)).toBe(5);
  expect(withinLimits(deeper)).toBe(false);
  expect(shapeProblems(deeper).get(deeper.id)).toBe("rules.problem.deep");
  const many = groupBlock(
    "all",
    Array.from({ length: 17 }, (_, i) => cpu(i)),
  );
  expect(withinLimits(many)).toBe(false);
  expect(shapeProblems(many).get(many.id)).toBe("rules.problem.many");
});

it("tells which conditions fit the rule's subject and evaluator", () => {
  const vmCpu = leafBlock({ kind: "vm_metric", metric: "cpu", op: "gt", value: 95 });
  const other = cpu(1);
  const root = groupBlock("all", [vmCpu, other]);
  // VM 규칙의 노드 조건은 호스트 노드를 본다.
  expect(kindFits(root, other.id, "node_metric")).toEqual({ ok: true, host: true });
  expect(kindFits(root, other.id, "pool_usage")).toEqual({ ok: false, why: "subject" });
  // 노드에서 평가하는 규칙에 리더 조건은 섞지 못한다.
  expect(kindFits(root, other.id, "node_offline")).toEqual({ ok: false, why: "place" });
  expect(kindFits(root, other.id, "task_failed")).toEqual({ ok: true, host: false });
  expect(evaluatorOf(root)).toBe("node");
  expect(
    evaluatorOf(
      groupBlock("all", [
        leafBlock({ kind: "bond_degraded" }),
        leafBlock({ kind: "node_offline" }),
      ]),
    ),
  ).toBe("leader");
  expect(toTerm(defaultLeaf(root))).toMatchObject({ kind: "vm_metric" });
  expect(
    toTerm(
      defaultLeaf(
        groupBlock("all", [
          leafBlock({ kind: "node_offline" }),
          leafBlock({ kind: "bond_degraded" }),
        ]),
      ),
    ),
  ).toEqual({ kind: "node_link_down", role: "uplink" });
});

// ---- 계획 82-6: 하드웨어 잎 ----

describe("hardware leaves", () => {
  const hw = (kind: Parameters<typeof leafOfKind>[0]) => leafBlock(leafOfKind(kind));
  const offline = () => leafBlock({ kind: "node_offline" });

  it("evaluates either place: next to node metrics on the node, next to node_offline on the leader", () => {
    const withCpu = groupBlock("all", [cpu(90), hw("hw_psu_failed")]);
    expect(evaluatorOf(withCpu)).toBe("node");
    expect(kindFits(withCpu, leaves(withCpu)[1]!.id, "hw_fan_failed")).toEqual({
      ok: true,
      host: false,
    });
    const withOffline = groupBlock("any", [offline(), hw("hw_temperature")]);
    expect(evaluatorOf(withOffline)).toBe("leader");
    expect(kindFits(withOffline, leaves(withOffline)[1]!.id, "hw_event").ok).toBe(true);
    // 노드 전원 꺼짐은 리더 — 노드 지표와 섞이지 않는다(흐림)
    const mixed = groupBlock("all", [cpu(90), hw("hw_raid_degraded")]);
    expect(kindFits(mixed, leaves(mixed)[1]!.id, "node_power_off")).toEqual({
      ok: false,
      why: "place",
    });
    expect(locality("node_power_off")).toBe("leader");
    expect(locality("hw_sensor")).toBe("either");
    expect(subjectOf("hw_bmc_unreachable")).toBe("node");
  });

  it("puts a VM rule's hardware leaf on the host", () => {
    const vm = groupBlock("all", [
      leafBlock({ kind: "vm_metric", metric: "cpu", op: "gt", value: 90 }),
      cpu(1),
    ]);
    expect(kindFits(vm, leaves(vm)[1]!.id, "hw_fan_failed")).toEqual({ ok: true, host: true });
  });

  it("gives each leaf its defaults and keeps the event window", () => {
    expect(leafOfKind("hw_temperature")).toEqual({ kind: "hw_temperature", level: "critical" });
    expect(leafOfKind("hw_disk_failing")).toEqual({
      kind: "hw_disk_failing",
      level: "warning",
      wear_percent: 90,
    });
    expect(leafOfKind("hw_memory_errors")).toEqual({
      kind: "hw_memory_errors",
      corrected_per_hour: 10,
    });
    expect(leafOfKind("hw_sensor")).toEqual({
      kind: "hw_sensor",
      kinds: ["voltage"],
      level: "critical",
    });
    expect(isEventKind("hw_event")).toBe(true);
    expect(TREE_KINDS).toEqual(expect.arrayContaining([...HW_KINDS]));
    const ev = fromTerm({ kind: "hw_event", level: "critical", within_secs: 600 } as Term);
    expect(ev.within).toBe(600);
    expect(toTerm(ev)).toEqual({ kind: "hw_event", level: "critical", within_secs: 600 });
  });

  it("knows what the simple form can't edit and the single card", () => {
    expect(needsBuilder({ kind: "hw_psu_failed" })).toBe(true);
    expect(needsBuilder({ kind: "node_metric", metric: "temp_max", op: "gt", value: 80 })).toBe(
      true,
    );
    expect(needsBuilder({ kind: "node_link_down", role: "uplink", speed_drop: true })).toBe(true);
    expect(needsBuilder({ kind: "node_link_down", role: "uplink" })).toBe(false);
    expect(needsBuilder({ kind: "certificate_expiring", days: 14 })).toBe(true);
    expect(needsBuilder({ kind: "certificate_renew_failed", failures: 3 })).toBe(true);
    expect(needsBuilder({ kind: "apply_set_drift" })).toBe(true);
    const one = groupBlock("all", [hw("hw_fan_failed")]);
    expect(soleLeaf(one)?.cond).toEqual({ kind: "hw_fan_failed" });
    expect(soleLeaf(groupBlock("all", [cpu(1), cpu(2)]))).toBeNull();
  });
});
