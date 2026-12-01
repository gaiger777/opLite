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
  insert,
  kindFits,
  leafBlock,
  leaves,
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
