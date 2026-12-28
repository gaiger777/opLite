import i18n from "@/i18n";
import {
  blocksInBranch,
  conditionLine,
  describeHa,
  fromHa,
  type HaCondition,
  haRoot,
  hasPositive,
  kindAllowed,
  leafName,
  leafProblem,
  roleFits,
  safetyError,
  toHa,
  toWhen,
} from "@/ha-checks/haTree";
import { blocksInMessage, isGroup, leaves, withinLimits } from "@/rules/tree";
import { HA_LIMITS } from "@/ha-checks/haTree";

// 계획 82-7: HA 검사 다중 조건의 편집 모델(블록 ↔ 조건, 한도, 역할, 안전 오류의 가지, 문장)

const DESIGN: HaCondition = {
  kind: "any",
  of: [
    { kind: "power_off" },
    {
      kind: "all",
      of: [
        { kind: "link", iface: "bond0" },
        { kind: "pool", name: "ceph-rbd" },
      ],
    },
  ],
};

it("turns conditions into blocks and back", () => {
  const root = haRoot(DESIGN);
  expect(toWhen(root)).toEqual(DESIGN);
  // 아님은 블록의 칩, 아님 안의 아님은 서로 지운다
  const neg: HaCondition = { kind: "not", of: [{ kind: "link", iface: "eno1" }] };
  expect(fromHa(neg).not).toBe(true);
  expect(toHa(fromHa(neg))).toEqual(neg);
  expect(fromHa({ kind: "not", of: [neg] }).not).toBe(false);
  // 잎 하나는 묶음 없이 보낸다
  const one = haRoot({ kind: "hardware", component: "fan" });
  expect(isGroup(one.cond)).toBe(true);
  expect(toWhen(one)).toEqual({ kind: "hardware", component: "fan" });
});

it("keeps the server limits: 8 conditions, 3 levels", () => {
  const eight: HaCondition = {
    kind: "any",
    of: Array.from({ length: 8 }, (_, i) => ({ kind: "link" as const, iface: `eth${i}` })),
  };
  expect(withinLimits(haRoot(eight), HA_LIMITS)).toBe(true);
  const nine: HaCondition = {
    kind: "any",
    of: Array.from({ length: 9 }, (_, i) => ({ kind: "link" as const, iface: `eth${i}` })),
  };
  expect(withinLimits(haRoot(nine), HA_LIMITS)).toBe(false);
  // 맨 위 → 묶음 → 아님 → 잎은 4단(서버 TooDeep)
  const deep: HaCondition = {
    kind: "any",
    of: [
      { kind: "power_off" },
      {
        kind: "all",
        of: [
          { kind: "link", iface: "a" },
          { kind: "not", of: [{ kind: "pool", name: "p" }] },
        ],
      },
    ],
  };
  expect(withinLimits(haRoot(deep), HA_LIMITS)).toBe(false);
  expect(withinLimits(haRoot(DESIGN), HA_LIMITS)).toBe(true);
});

it("allows pool conditions only for the storage and node roles", () => {
  expect(kindAllowed("pool", "node")).toBe(true);
  expect(kindAllowed("pool", "storage")).toBe(true);
  expect(kindAllowed("pool", "vm")).toBe(false);
  expect(kindAllowed("pool", "management")).toBe(false);
  expect(kindAllowed("link", "vm")).toBe(true);
  expect(roleFits(haRoot(DESIGN), "vm")).toBe(false);
  expect(roleFits(haRoot(DESIGN), "node")).toBe(true);
});

it("reads the safety errors of the server", () => {
  const branch = safetyError(
    "the branch 'hardware(psu_redundancy) and not link(bond0)' has no direct evidence (a failed link, ping, pool or cluster link, or power off): hardware warnings or 'not' alone never trigger fence, use on_fail migrate or warn",
  );
  expect(branch).toEqual({
    kind: "branch",
    branch: "hardware(psu_redundancy) and not link(bond0)",
    names: ["hardware(psu_redundancy)", "link(bond0)"],
  });
  expect(safetyError("grace_secs 29 is too short for this check: use at least 30")).toEqual({
    kind: "grace",
    min: 30,
  });
  expect(safetyError("when.of[1].of[0]: invalid interface name").kind).toBe("path");
  expect(safetyError("something else").kind).toBe("other");
});

it("finds the cards of a branch and of an error path", () => {
  const root = haRoot({
    kind: "any",
    of: [
      { kind: "power_off" },
      {
        kind: "all",
        of: [
          { kind: "hardware", component: "psu_redundancy" },
          { kind: "hardware", component: "fan" },
        ],
      },
    ],
  });
  const [, psu, fan] = leaves(root);
  expect(blocksInBranch(root, ["hardware(psu_redundancy)", "hardware(fan)"])).toEqual([
    psu!.id,
    fan!.id,
  ]);
  expect(blocksInMessage(root, "when.of[1].of[1]: bad", "when")).toEqual([fan!.id]);
  // HA 경로는 `:`이 붙은 것만(맨 위 `when:`도, 깊은 경로도) — 영어 문구의 낱말 "when"은 경로가 아니다.
  expect(blocksInMessage(root, "when.of[1].of[1]: bad", "when", true)).toEqual([fan!.id]);
  expect(blocksInMessage(root, "when: any needs 2-8 conditions, not 9", "when", true)).toEqual([
    root.id,
  ]);
  expect(
    blocksInMessage(root, "the leader acts when power_off and when.of[1].of[0]: x", "when", true),
  ).toEqual([psu!.id]);
  expect(leafName({ kind: "ping", addresses: ["10.0.0.1", "10.0.0.2"], need: 1 })).toBe(
    "ping(10.0.0.1, 10.0.0.2)",
  );
  expect(leafName({ kind: "cluster_link", n: 2 })).toBe("cluster_link(2)");
});

it("checks each condition's fields", () => {
  expect(leafProblem({ kind: "link", iface: "bond0" })).toBeUndefined();
  expect(leafProblem({ kind: "link", iface: "" })).toBe("haChecks.errors.iface");
  expect(leafProblem({ kind: "ping", addresses: [], need: 1 })).toBe(
    "haChecks.errors.addressCount",
  );
  expect(leafProblem({ kind: "ping", addresses: ["10.0.0.300"], need: 1 })).toBe(
    "haChecks.errors.address",
  );
  expect(leafProblem({ kind: "ping", addresses: ["10.0.0.1"], need: 2 })).toBe(
    "haChecks.errors.need",
  );
  expect(leafProblem({ kind: "pool", name: "" })).toBe("haChecks.errors.pool");
  expect(leafProblem({ kind: "cluster_link", n: 0 })).toBe("rules.ha.errors.clusterLink");
  expect(leafProblem({ kind: "power_off" })).toBeUndefined();
});

it("needs a positive condition", () => {
  expect(hasPositive(haRoot(DESIGN))).toBe(true);
  expect(hasPositive(haRoot({ kind: "not", of: [{ kind: "link", iface: "a" }] }))).toBe(false);
});

const lines = (lng: string, when: HaCondition, action: "warn" | "fence", observe = false) =>
  describeHa(haRoot(when), i18n.getFixedT(lng), { role: "node", action, grace: 30, observe }).map(
    (l) => [l.depth, l.text],
  );

it.each([
  [
    "ko",
    "fence",
    true,
    [
      [0, "노드 전원이 꺼졌거나(BMC 확인)"],
      [1, "bond0 링크가 끊기고,"],
      [1, "ceph-rbd 풀에 연결할 수 없으면"],
      [
        0,
        "이 상태가 30초 넘게 지속되면 해당 노드의 전원을 끄고 HA VM을 다른 노드에서 재시작할 상황을 기록만 합니다(관찰 모드).",
      ],
    ],
  ],
  [
    "en",
    "fence",
    false,
    [
      [
        0,
        "If this lasts more than 30 s, power off the node and restart its HA VMs on another node:",
      ],
      [1, "the node is powered off (checked by BMC), or"],
      [2, "link bond0 is down, and"],
      [2, "pool ceph-rbd can’t be reached"],
    ],
  ],
] as const)("describes the design example in %s", (lng, action, observe, want) => {
  expect(lines(lng, DESIGN, action, observe)).toEqual(want);
});

it.each([
  [
    "ko",
    { kind: "ping", addresses: ["10.0.0.1", "10.0.0.2"], need: 2, via: "bond0" },
    "10.0.0.1, 10.0.0.2 (bond0로) 중 핑에 응답한 대상이 2개 미만이면",
  ],
  [
    "ko",
    { kind: "pool", name: "nas", degraded: true },
    "nas 풀에 연결할 수 없거나 경로 일부가 끊기면",
  ],
  ["ko", { kind: "cluster_link", n: 1 }, "클러스터 링크 1이 끊기면"],
  ["ko", { kind: "hardware", component: "fan", level: "warning" }, "팬 상태가 주의 단계 이상이면"],
  ["ko", { kind: "hardware", component: "psu_redundancy" }, "전원 이중화 상태가 위험 단계이면"],
  ["en", { kind: "ping", addresses: ["10.0.0.1"], need: 1 }, "10.0.0.1 do not answer ping"],
  ["en", { kind: "hardware", component: "temperature" }, "the temperature is critical"],
  ["en", { kind: "cluster_link", n: 2 }, "cluster link 2 is down"],
] as const)("says one %s condition", (lng, leaf, want) => {
  expect(conditionLine(leaf as HaCondition, i18n.getFixedT(lng))).toBe(want);
});

it("puts nested groups in brackets on one line for the list", () => {
  expect(conditionLine(DESIGN, i18n.getFixedT("ko"))).toBe(
    "노드 전원이 꺼졌거나(BMC 확인) (bond0 링크가 끊기고, ceph-rbd 풀에 연결할 수 없으면)",
  );
});
