// HA 검사의 다중 조건(계획 82 §8)을 트리 편집기(`rules/TreeEditor`)의 블록으로 바꾸고 되돌린다. 잎이 참이면 "실패"다.
// 순수 함수만 둔다(편집기 쪽·목록이 같이 쓴다): 블록 ↔ 조건, 한도(잎 8·깊이 3·묶음 8), 역할과 잎이 맞는지, 서버 안전 오류의
// 가지 글을 블록으로, 잎 하나의 입력 검사, 문장(`describeHa`).
import type { components } from "@/api/schema";
import type { HaCheckAction, HaCheckRole } from "@/api/types";
import { validIp } from "@/ha-checks/checks";
import { describeTree, type Ending, type Line, type Tf } from "@/rules/describe";
import {
  type Block,
  type Group,
  groupBlock,
  isGroup,
  leaves,
  type Limits,
  newId,
} from "@/rules/tree";

type Schemas = components["schemas"];
export type HaCondition = Schemas["HaCondition"];
/** 묶음이 아닌 조건(잎) */
export type HaLeaf = Exclude<HaCondition, { kind: "all" | "any" | "not" }>;
export type HaLeafKind = HaLeaf["kind"];
export type HaPart = Schemas["HaHardwarePart"];
export type HaLevel = Schemas["HaHardwareLevel"];
export type HaBlock = Block<HaLeaf>;

/** 서버 한도(`orbivisor-types` `ha_check/tree.rs` — 잎 8·깊이 3·묶음 항 2~8), 문구는 `rules.ha.*` */
export const HA_LIMITS: Limits = { leaves: 8, depth: 3, group: 8, keys: "rules.ha" };

export const HA_PARTS: readonly HaPart[] = [
  "psu_redundancy",
  "psu",
  "fan",
  "temperature",
  "disk",
  "memory",
  "raid",
];
export const HA_LEVELS: readonly HaLevel[] = ["warning", "critical"];

/** 부품 상자(잎 종류 고르기)의 묶음과 차례 */
export const HA_KIND_GROUPS: readonly { key: string; kinds: readonly HaLeafKind[] }[] = [
  { key: "network", kinds: ["link", "ping", "cluster_link"] },
  { key: "storage", kinds: ["pool"] },
  { key: "hardware", kinds: ["hardware"] },
  { key: "power", kinds: ["power_off"] },
];

/** 편집기가 보이는 역할 차례(노드 전체가 맨 앞 — 다중 조건 검사의 흔한 쓰임) */
export const HA_ROLES: readonly HaCheckRole[] = ["node", "storage", "vm", "management"];

/** 위험 대응(노드 전원을 끄거나 VM을 강제로 끈다 — 서버 `is_dangerous`) */
export function isDangerous(action: HaCheckAction): boolean {
  return action === "fence" || action === "restart_elsewhere";
}

/** 잎 종류를 이 역할에 쓸 수 있는지(풀은 스토리지·노드 역할만 — 서버 `PoolRole`) */
export function kindAllowed(kind: HaLeafKind, role: HaCheckRole): boolean {
  return kind !== "pool" || role === "storage" || role === "node";
}

/** 트리의 잎이 모두 이 역할에 맞는지 */
export function roleFits(root: HaBlock, role: HaCheckRole): boolean {
  return leaves(root).every((b) => isGroup(b.cond) || kindAllowed(b.cond.kind, role));
}

/** 새 잎의 기본 칸(`iface`·`pool`은 노드가 알린 첫 인터페이스·첫 공유 풀) */
export function haLeafOf(kind: HaLeafKind, hint: { iface?: string; pool?: string } = {}): HaLeaf {
  switch (kind) {
    case "link":
      return { kind, iface: hint.iface ?? "bond0" };
    case "ping":
      return { kind, addresses: [], need: 1 };
    case "pool":
      return { kind, name: hint.pool ?? "" };
    case "cluster_link":
      return { kind, n: 1 };
    case "hardware":
      return { kind, component: "psu_redundancy" };
    case "power_off":
      return { kind };
  }
}

function leafBlock(leaf: HaLeaf, not = false): HaBlock {
  return { id: newId(), not, notFor: 0, forSecs: 0, host: false, cond: leaf };
}

/** 조건을 블록으로. `not` 안의 `not`(서버가 받지 않음)은 서로 지운다. */
export function fromHa(c: HaCondition): HaBlock {
  if (c.kind === "not") {
    const inner = fromHa(c.of[0] ?? { kind: "power_off" });
    return { ...inner, not: !inner.not };
  }
  if (c.kind === "all" || c.kind === "any") {
    return groupBlock<HaLeaf>(c.kind, c.of.map(fromHa));
  }
  return leafBlock(structuredClone(c));
}

/** 블록을 조건으로 */
export function toHa(b: HaBlock): HaCondition {
  const inner: HaCondition = isGroup(b.cond)
    ? { kind: b.cond.kind, of: b.cond.of.map(toHa) }
    : b.cond;
  return b.not ? { kind: "not", of: [inner] } : inner;
}

/** 편집기의 맨 위 묶음(받은 조건이 묶음이 아니면 감싼다) */
export function haRoot(when: HaCondition | undefined, first?: HaLeaf): HaBlock {
  if (!when) {
    return groupBlock<HaLeaf>("all", first ? [leafBlock(first)] : []);
  }
  const b = fromHa(when);
  return isGroup(b.cond) && !b.not ? b : groupBlock<HaLeaf>("all", [b]);
}

/** 보낼 조건: 맨 위 묶음에 하나만 있으면 묶음 없이 그것으로(서버는 항 하나짜리 묶음을 받지 않는다) */
export function toWhen(root: HaBlock): HaCondition {
  const g = root.cond as Group<HaLeaf>;
  if (!root.not && g.of.length === 1) {
    return toHa(g.of[0]!);
  }
  return toHa(root);
}

/** 잎의 짧은 이름(서버 `leaf_name` — 안전 오류의 가지 글과 맞춘다) */
export function leafName(leaf: HaLeaf): string {
  switch (leaf.kind) {
    case "link":
      return `link(${leaf.iface})`;
    case "pool":
      return `pool(${leaf.name})`;
    case "cluster_link":
      return `cluster_link(${leaf.n})`;
    case "ping":
      return `ping(${leaf.addresses.join(", ")})`;
    case "hardware":
      return `hardware(${leaf.component})`;
    case "power_off":
      return "power_off";
  }
}

/** 서버 안전 오류의 종류(계획 82 §8.3): 증거 없는 가지(그 잎 이름들), grace가 짧음(하한), 그 밖 */
export type SafetyError =
  | { kind: "branch"; branch: string; names: string[] }
  | { kind: "grace"; min: number }
  | { kind: "path"; message: string }
  | { kind: "other"; message: string };

/** 400 문구를 읽는다(`the branch '…' has no direct evidence`, `grace_secs 29 is too short …: use at least 30`, `when.of[1]: …`) */
export function safetyError(message: string): SafetyError {
  const branch = /the branch '(.+?)' has no direct evidence/.exec(message);
  if (branch) {
    const text = branch[1]!;
    return {
      kind: "branch",
      branch: text,
      names: text.split(" and ").map((n) => n.replace(/^not /, "")),
    };
  }
  const grace = /grace_secs \d+ is too short for this check: use at least (\d+)/.exec(message);
  if (grace) {
    return { kind: "grace", min: Number(grace[1]) };
  }
  if (/\bwhen(?:\.of\[\d+\])*: /.test(message)) {
    return { kind: "path", message };
  }
  return { kind: "other", message };
}

/** 가지 글의 잎 이름에 맞는 잎 블록 */
export function blocksInBranch(root: HaBlock, names: readonly string[]): string[] {
  return leaves(root)
    .filter((b) => !isGroup(b.cond) && names.includes(leafName(b.cond)))
    .map((b) => b.id);
}

/** 서버의 `valid_ifname`(1~15자, `/`·`:`·공백 없음) */
export function validIface(name: string): boolean {
  return /^[\x21-\x7e]{1,15}$/.test(name) && !/[/:]/.test(name) && name !== "." && name !== "..";
}

/** 잎 하나의 입력 오류(번역 키). 없으면 undefined */
export function leafProblem(leaf: HaLeaf): string | undefined {
  switch (leaf.kind) {
    case "link":
      return validIface(leaf.iface) ? undefined : "haChecks.errors.iface";
    case "ping": {
      const a = leaf.addresses;
      if (a.length === 0 || a.length > 8) {
        return "haChecks.errors.addressCount";
      }
      if (a.some((x) => !validIp(x))) {
        return "haChecks.errors.address";
      }
      if (new Set(a.map((x) => x.toLowerCase())).size !== a.length) {
        return "haChecks.errors.duplicate";
      }
      if (!Number.isInteger(leaf.need) || leaf.need < 1 || leaf.need > a.length) {
        return "haChecks.errors.need";
      }
      return leaf.via !== undefined && !validIface(leaf.via) ? "haChecks.errors.iface" : undefined;
    }
    case "pool":
      return leaf.name ? undefined : "haChecks.errors.pool";
    case "cluster_link":
      return Number.isInteger(leaf.n) && leaf.n >= 1 && leaf.n <= 255
        ? undefined
        : "rules.ha.errors.clusterLink";
    default:
      return undefined;
  }
}

/** 트리에 직접 증거가 아닌 잎만 있는지 볼 때 쓰는 긍정 잎(모든 잎이 거짓이면 참인 트리는 서버가 거절 — `NoPositive`) */
export function hasPositive(root: HaBlock): boolean {
  const walk = (b: HaBlock): boolean => {
    // 모든 잎이 거짓일 때 참인지
    const inner = isGroup(b.cond)
      ? b.cond.kind === "all"
        ? b.cond.of.every(walk)
        : b.cond.of.some(walk)
      : false;
    return b.not ? !inner : inner;
  };
  return !walk(root);
}

// ---- 문장 ----

/** 잎 하나의 말(이음 꼴 포함) — 키 `rules.ha.say.<종류>_<이음>` */
function haPhrase(t: Tf, leaf: HaLeaf, e: Ending): string {
  const say = (key: string, vars: Record<string, unknown> = {}) =>
    t(`rules.ha.say.${key}`, { ...vars, context: e });
  switch (leaf.kind) {
    case "link":
      return say("link", { iface: leaf.iface });
    case "ping": {
      const via = leaf.via ? t("rules.ha.say.via", { via: leaf.via }) : "";
      const addresses = leaf.addresses.join(", ") || "…";
      return leaf.need > 1
        ? say("ping_need", { addresses, need: leaf.need, via })
        : say("ping", { addresses, via });
    }
    case "pool":
      return say(leaf.degraded ? "pool_degraded" : "pool", { name: leaf.name || "…" });
    case "cluster_link":
      return say("cluster_link", { n: leaf.n });
    case "hardware":
      return say(`hardware_${leaf.level ?? "critical"}`, {
        part: t(`rules.ha.partSay.${leaf.component}`),
      });
    case "power_off":
      return say("power_off");
  }
}

/** 검사가 할 일 한 줄("그 노드의 HA VM을 다른 노드에서 다시 켭니다", 관찰 모드면 "…할 일을 기록만 합니다") */
export function actionText(
  t: Tf,
  role: HaCheckRole,
  action: HaCheckAction,
  observe: boolean,
): string {
  const vms = t(`rules.ha.vms.${role}`);
  return t(`rules.ha.${observe ? "watch" : "do"}.${action}`, { vms });
}

/** 다중 조건 검사를 사람 말로(앞·뒤 줄에 기다릴 시간과 할 일) */
export function describeHa(
  root: HaBlock,
  t: Tf,
  spec: { role: HaCheckRole; action: HaCheckAction; grace: number; observe: boolean },
): Line[] {
  const what = actionText(t, spec.role, spec.action, spec.observe);
  return describeTree(root, t, {
    phrase: (tf, leaf, e) => haPhrase(tf, leaf as HaLeaf, e),
    intro: t("rules.ha.say.intro", { grace: spec.grace, what }),
    outro: t("rules.ha.say.outro", { grace: spec.grace, what }),
  });
}

/** 목록의 조건 열: 문장의 잎 줄만 한 줄로, 안의 묶음은 괄호로("노드 전원이 꺼졌거나 (bond0 링크가 끊기고, … 않으면)") */
export function conditionLine(when: HaCondition, t: Tf): string {
  const lines = describeTree(haRoot(when), t, {
    phrase: (tf, leaf, e) => haPhrase(tf, leaf as HaLeaf, e),
    intro: "",
    outro: "",
  });
  let depth = 0;
  const parts: string[] = [];
  for (const l of lines) {
    const open = "(".repeat(Math.max(0, l.depth - depth));
    if (l.depth < depth) {
      parts[parts.length - 1] += ")".repeat(depth - l.depth);
    }
    parts.push(open + l.text);
    depth = l.depth;
  }
  if (depth > 0 && parts.length > 0) {
    parts[parts.length - 1] += ")".repeat(depth);
  }
  return parts.join(" ");
}
