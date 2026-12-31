// 경보 조건 트리의 편집 모델(계획 82 §3·§6): 서버의 조건(`AlertCondition` — all·any·not 묶음과 잎)을 블록으로 바꿔
// 고치고 다시 조건으로 돌린다. 블록은 화면이 쓰는 고정 id를 가진다(끌어 옮겨도 입력 중인 글이 남게). 순수 함수만 둔다 —
// 화면(`RuleTree.tsx`)은 늦게 받지만 이 파일은 규칙 대화상자가 바로 쓴다(보내기·오류 경로).
import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type Condition = Schemas["AlertCondition"];
export type Term = Schemas["Term"];
export type GroupKind = "all" | "any";
/** 묶음이 아닌 조건(잎) */
export type Leaf = Exclude<Condition, { kind: "all" | "any" | "not" }>;
/** 하드웨어 조건의 단계 문턱(계획 82 §7.4 — 기본 `critical`) */
export type HwLevel = Schemas["HwLevel"];
export type ComponentKind = Schemas["ComponentKind"];
export type LeafKind = Leaf["kind"];

/** 하드웨어 잎 종류(계획 82-6 — 부품 상자 "하드웨어" 묶음, 차례대로). 모두 클러스터 기능 `hardware-health`가 있어야 저장된다. */
export const HW_KINDS = [
  "hw_psu_redundancy_lost",
  "hw_psu_failed",
  "hw_fan_failed",
  "hw_temperature",
  "hw_disk_failing",
  "hw_memory_errors",
  "hw_raid_degraded",
  "hw_bmc_unreachable",
  "hw_sensor",
  "hw_event",
  "node_power_off",
] as const satisfies readonly LeafKind[];

/** 하드웨어 기능(`hardware-health`)이 있어야 하는 잎(노드 지표 `temp_max`·`net_errors`, `speed_drop`도 그렇다) */
export function isHwKind(kind: string): boolean {
  return (HW_KINDS as readonly string[]).includes(kind);
}

/** 클러스터 기능 이름(서버 `node::HARDWARE_HEALTH`) */
export const HARDWARE_HEALTH = "hardware-health";

/** 클러스터 기능 이름(서버 `node::RULE_BUILDER` — 조건 트리·HA 다중 조건 검사) */
export const RULE_BUILDER = "rule-builder";

/**
 * 규칙 대화상자의 간단 폼이 고치지 못하는 잎(계획 82-6 — 하드웨어 조건, 노드 지표 `temp_max`·`net_errors`, `speed_drop`,
 * 인증서·적용 묶음 어긋남 조건):
 * 조건이 하나뿐이어도 빌더(카드 하나)로 연다.
 */
export function needsBuilder(leaf: Leaf): boolean {
  return (
    isHwKind(leaf.kind) ||
    (leaf.kind === "node_metric" && (leaf.metric === "temp_max" || leaf.metric === "net_errors")) ||
    (leaf.kind === "node_link_down" && leaf.speed_drop === true) ||
    leaf.kind === "certificate_expiring" ||
    leaf.kind === "certificate_renew_failed" ||
    leaf.kind === "apply_set_drift" ||
    leaf.kind === "token_expiring" ||
    leaf.kind === "remote_token_expiring" ||
    leaf.kind === "realm_credential_expiring" ||
    leaf.kind === "sdn_lb_certificate_expiring" ||
    leaf.kind === "sdn_lb_server_errors" ||
    leaf.kind === "token_reuse_detected"
  );
}

/** 맨 위 묶음(아님 아님)에 잎 하나만 있으면 그 잎 — 저장할 때는 묶음 없이 그 조건 하나로 보낸다 */
export function soleLeaf(root: Block): Block | null {
  if (!isGroup(root.cond) || root.not || root.cond.of.length !== 1) {
    return null;
  }
  const only = root.cond.of[0]!;
  return isGroup(only.cond) ? null : only;
}

/** 서버 한도(`orbivisor-types` `alert/tree.rs`) */
export const MAX_LEAVES = 16;
export const MAX_DEPTH = 4;
export const MAX_GROUP = 16;
export const MAX_FOR_SECS = 86_400;
export const DEFAULT_WITHIN_SECS = 300;

/** 편집기가 다루는 잎의 가장 작은 모양(경보 조건·HA 검사 조건이 같은 편집기를 쓴다 — 계획 82-7) */
export interface AnyLeaf {
  kind: string;
}

export interface Group<L extends AnyLeaf = Leaf> {
  kind: GroupKind;
  of: Block<L>[];
}

/** 블록 하나: 잎 또는 묶음. `not`이면 `{"kind":"not","of":[…]}`로 감싼 것이다(빨간 "아님" 칩). */
export interface Block<L extends AnyLeaf = Leaf> {
  id: string;
  not: boolean;
  /** `not` 묶음 자신의 지속 시간(받은 그대로 지킨다 — 편집기는 고치지 않음) */
  notFor: number;
  /** 이 항이 참인 채 이어져야 하는 초(0 = 바로) */
  forSecs: number;
  /** VM 규칙의 노드 잎이 그 VM이 도는 노드를 본다 */
  host: boolean;
  /** 이벤트 잎: 지난 N초 안에 일어났으면 참(없으면 서버 기본 300) */
  within?: number;
  cond: L | Group<L>;
}

let seq = 0;
/** 새 블록 id(화면 안에서만 쓴다) */
export function newId(): string {
  seq += 1;
  return `b${seq}`;
}

export function isGroup<L extends AnyLeaf>(c: L | Group<L>): c is Group<L> {
  return c.kind === "all" || c.kind === "any";
}

/** 잎 블록 */
export function leafBlock(leaf: Leaf, part: Partial<Omit<Block, "cond" | "id">> = {}): Block {
  return { id: newId(), not: false, notFor: 0, forSecs: 0, host: false, ...part, cond: leaf };
}

/** 묶음 블록 */
export function groupBlock<L extends AnyLeaf = Leaf>(kind: GroupKind, of: Block<L>[]): Block<L> {
  return { id: newId(), not: false, notFor: 0, forSecs: 0, host: false, cond: { kind, of } };
}

// ---- 조건 ↔ 블록 ----

type AnyTerm = {
  kind: string;
  of?: AnyTerm[];
  for_secs?: number;
  on?: string;
  within_secs?: number;
};

/** 조건(또는 항)을 블록으로. `not` 안의 `not`(서버가 받지 않음)은 서로 지운다. */
export function fromTerm(term: Term | Condition): Block {
  const t = term as AnyTerm;
  if (t.kind === "not") {
    const inner = fromTerm((t.of?.[0] ?? { kind: "node_offline" }) as Term);
    if (inner.not) {
      return { ...inner, not: false, notFor: 0 };
    }
    return { ...inner, not: true, notFor: t.for_secs ?? 0 };
  }
  const base = {
    id: newId(),
    not: false,
    notFor: 0,
    forSecs: t.for_secs ?? 0,
    host: t.on === "host",
    ...(t.within_secs !== undefined && { within: t.within_secs }),
  };
  if (t.kind === "all" || t.kind === "any") {
    return { ...base, cond: { kind: t.kind, of: (t.of ?? []).map((c) => fromTerm(c as Term)) } };
  }
  const leaf: Record<string, unknown> = { ...t };
  for (const k of ["for_secs", "on", "within_secs"]) {
    delete leaf[k];
  }
  return { ...base, cond: leaf as Leaf };
}

/** 블록을 항으로(기본값인 칸은 쓰지 않는다 — 서버 출력과 같은 모양) */
export function toTerm(b: Block): Term {
  const inner = {
    ...(isGroup(b.cond) ? { kind: b.cond.kind, of: b.cond.of.map(toTerm) } : b.cond),
    ...(b.forSecs > 0 && { for_secs: b.forSecs }),
    ...(b.host && { on: "host" as const }),
    ...(b.within !== undefined && { within_secs: b.within }),
  } as Term;
  if (!b.not) {
    return inner;
  }
  return { kind: "not", of: [inner], ...(b.notFor > 0 && { for_secs: b.notFor }) } as Term;
}

/** 맨 위 블록을 규칙의 조건으로(맨 위의 지속 시간은 규칙 `for_secs`라 여기 없다) */
export function toCondition(root: Block): Condition {
  return toTerm({ ...root, forSecs: 0, host: false, within: undefined }) as Condition;
}

// ---- 찾기·경로 ----

/** 서버 오류의 경로(`condition.of[1].of[0]`): 블록 바깥(`not` 포함)과 안쪽 */
export interface BlockPath {
  outer: string;
  inner: string;
}

export function blockPaths<L extends AnyLeaf>(
  root: Block<L>,
  prefix = "condition",
): Map<string, BlockPath> {
  const out = new Map<string, BlockPath>();
  const walk = (b: Block<L>, path: string) => {
    const inner = b.not ? `${path}.of[0]` : path;
    out.set(b.id, { outer: path, inner });
    if (isGroup(b.cond)) {
      b.cond.of.forEach((c, i) => walk(c, `${inner}.of[${i}]`));
    }
  };
  walk(root, prefix);
  return out;
}

/**
 * 서버 오류 문구에 든 경로마다 그 블록 id(가장 깊이 맞는 것). HA 검사는 경로가 `when`으로 시작하고 늘 `:`이 뒤따른다
 * (`when: …`·`when.of[1].of[0]: …`) — `colon`이면 `:`이 붙은 것만 경로로 본다(영어 문구의 낱말 "when"을 잡지 않게).
 */
export function blocksInMessage<L extends AnyLeaf>(
  root: Block<L>,
  message: string,
  prefix = "condition",
  colon = false,
): string[] {
  const found = [
    ...message.matchAll(new RegExp(`\\b(${prefix}(?:\\.of\\[\\d+\\])*)${colon ? ":" : ""}`, "g")),
  ].map((m) => m[1]!);
  const paths = [...blockPaths(root, prefix)];
  const ids: string[] = [];
  for (const p of found) {
    let best: { id: string; len: number } | null = null;
    for (const [id, bp] of paths) {
      for (const cand of [bp.outer, bp.inner]) {
        if ((p === cand || p.startsWith(`${cand}.`)) && (!best || cand.length > best.len)) {
          best = { id, len: cand.length };
        }
      }
    }
    if (best && !ids.includes(best.id)) {
      ids.push(best.id);
    }
  }
  return ids;
}

export interface Found<L extends AnyLeaf = Leaf> {
  block: Block<L>;
  /** 담은 묶음 블록(맨 위면 null)과 그 안의 자리 */
  parent: Block<L> | null;
  index: number;
}

export function find<L extends AnyLeaf>(root: Block<L>, id: string): Found<L> | null {
  if (root.id === id) {
    return { block: root, parent: null, index: 0 };
  }
  if (!isGroup(root.cond)) {
    return null;
  }
  for (const [i, c] of root.cond.of.entries()) {
    if (c.id === id) {
      return { block: c, parent: root, index: i };
    }
    const deeper = find(c, id);
    if (deeper) {
      return deeper;
    }
  }
  return null;
}

/** `id` 블록과 그 안의 블록 id들 */
export function idsIn<L extends AnyLeaf>(b: Block<L>): string[] {
  return [b.id, ...(isGroup(b.cond) ? b.cond.of.flatMap(idsIn) : [])];
}

export function leaves<L extends AnyLeaf>(b: Block<L>): Block<L>[] {
  return isGroup(b.cond) ? b.cond.of.flatMap(leaves) : [b];
}

/** 높이: 잎 1, 묶음 1 + 가장 깊은 안쪽, `not`은 한 단 더(서버의 깊이와 같은 셈) */
export function height<L extends AnyLeaf>(b: Block<L>): number {
  const own = isGroup(b.cond) ? 1 + Math.max(0, ...b.cond.of.map(height)) : 1;
  return own + (b.not ? 1 : 0);
}

// ---- 고치기(모두 새 트리를 돌려준다) ----

function mapBlock<L extends AnyLeaf>(
  root: Block<L>,
  id: string,
  fn: (b: Block<L>) => Block<L>,
): Block<L> {
  if (root.id === id) {
    return fn(root);
  }
  if (!isGroup(root.cond)) {
    return root;
  }
  return { ...root, cond: { ...root.cond, of: root.cond.of.map((c) => mapBlock(c, id, fn)) } };
}

/** 블록 하나를 바꾼다 */
export function update<L extends AnyLeaf>(
  root: Block<L>,
  id: string,
  fn: (b: Block<L>) => Block<L>,
): Block<L> {
  return tidy(mapBlock(root, id, fn));
}

/** 블록을 뺀다 */
export function remove<L extends AnyLeaf>(root: Block<L>, id: string): Block<L> {
  const f = find(root, id);
  if (!f?.parent) {
    return root;
  }
  return tidy(
    mapBlock(root, f.parent.id, (p) => ({
      ...p,
      cond: { ...(p.cond as Group<L>), of: (p.cond as Group<L>).of.filter((c) => c.id !== id) },
    })),
  );
}

/** 묶음 `groupId`의 `index` 자리에 넣는다 */
export function insert<L extends AnyLeaf>(
  root: Block<L>,
  groupId: string,
  index: number,
  block: Block<L>,
): Block<L> {
  return tidy(
    mapBlock(root, groupId, (p) => {
      const of = [...(p.cond as Group<L>).of];
      of.splice(index, 0, block);
      return { ...p, cond: { ...(p.cond as Group<L>), of } };
    }),
  );
}

/** 블록을 다른 자리로(같은 묶음 안이면 순서 바꾸기). 자기 안으로는 옮기지 않는다. */
export function move<L extends AnyLeaf>(
  root: Block<L>,
  id: string,
  groupId: string,
  index: number,
): Block<L> {
  const f = find(root, id);
  if (!f?.parent || idsIn(f.block).includes(groupId)) {
    return root;
  }
  const at = f.parent.id === groupId && f.index < index ? index - 1 : index;
  const without = mapBlock(root, f.parent.id, (p) => ({
    ...p,
    cond: { ...(p.cond as Group<L>), of: (p.cond as Group<L>).of.filter((c) => c.id !== id) },
  }));
  return tidy(
    mapBlock(without, groupId, (p) => {
      const of = [...(p.cond as Group<L>).of];
      of.splice(at, 0, f.block);
      return { ...p, cond: { ...(p.cond as Group<L>), of } };
    }),
  );
}

/** 블록을 새 묶음으로 감싼다(새 조건 `extra`와 함께 — 묶음은 항이 둘 이상이어야 한다) */
export function wrap<L extends AnyLeaf>(
  root: Block<L>,
  id: string,
  kind: GroupKind,
  extra: Block<L>,
): Block<L> {
  return update(root, id, (b) => groupBlock(kind, [b, extra]));
}

/**
 * 새 조건 `extra`를 블록 `id`에 `kind`로 잇는다: 담은 묶음이 같은 연결이면 바로 뒤에, 아니면 그 블록과 새 조건만 새 묶음으로.
 * `id`가 맨 위면 트리 전체에 잇는다(다른 연결이면 지금까지가 한 묶음이 된다). 묶을 것이 없는 하나짜리는 연결만 바꾼다.
 */
export function joinTo<L extends AnyLeaf>(
  root: Block<L>,
  id: string,
  kind: GroupKind,
  extra: Block<L>,
): Block<L> {
  const f = find(root, id);
  const top = root.cond as Group<L>;
  if (!f?.parent || (f.parent.id === root.id && top.of.length < 2)) {
    const of = top.kind === kind || top.of.length < 2 ? top.of : [groupBlock<L>(top.kind, top.of)];
    return tidy({ ...root, cond: { kind, of: [...of, extra] } });
  }
  return (f.parent.cond as Group<L>).kind === kind
    ? insert(root, f.parent.id, f.index + 1, extra)
    : wrap(root, id, kind, extra);
}

/** 이웃한 두 블록 사이의 연결을 바꾸는 길 하나: 바꾼 트리와, 그 안에서 바뀐 묶음만(식으로 보이기) */
export interface LinkChoice<L extends AnyLeaf = Leaf> {
  /** 둘만 묶기 · 앞뒤로 나누기 · 묶음 전체 */
  how: "pair" | "split" | "all";
  root: Block<L>;
  group: Block<L>;
}

/**
 * 묶음 `groupId`에서 `index`번째와 그 앞 블록 사이의 연결을 다른 것으로 바꾸는 길들. 항이 셋 이상이면 "그리고"와 "또는"이 섞이므로
 * 무엇을 먼저 묶는지에 따라 뜻이 다르다 — 모두 돌려주고 사용자가 결과 식을 보고 고른다.
 */
export function linkChoices<L extends AnyLeaf>(
  root: Block<L>,
  groupId: string,
  index: number,
): LinkChoice<L>[] {
  const block = find(root, groupId)!.block;
  const { kind, of } = block.cond as Group<L>;
  const other: GroupKind = kind === "all" ? "any" : "all";
  const choice = (how: LinkChoice["how"], cond: Group<L>): LinkChoice<L> => {
    const next = { ...block, cond };
    return { how, root: tidy(mapBlock(root, groupId, () => next)), group: tidy(next) };
  };
  const all = choice("all", { kind: other, of });
  if (of.length < 3) {
    return [all];
  }
  const pair = groupBlock<L>(other, [of[index - 1]!, of[index]!]);
  return [
    choice("pair", { kind, of: [...of.slice(0, index - 1), pair, ...of.slice(index + 1)] }),
    choice("split", {
      kind: other,
      of: [groupBlock<L>(kind, of.slice(0, index)), groupBlock<L>(kind, of.slice(index))],
    }),
    all,
  ];
}

/** 새 id로 복제(안의 블록까지) */
export function clone<L extends AnyLeaf>(b: Block<L>): Block<L> {
  return {
    ...b,
    id: newId(),
    cond: isGroup(b.cond) ? { ...b.cond, of: b.cond.of.map(clone) } : structuredClone(b.cond),
  };
}

/** 묶음을 풀어 안의 블록을 담은 묶음에 바로 넣는다(묶음의 지속 시간·아님은 버린다) */
export function unwrap<L extends AnyLeaf>(root: Block<L>, id: string): Block<L> {
  const f = find(root, id);
  if (!f?.parent || !isGroup(f.block.cond)) {
    return root;
  }
  const children = f.block.cond.of;
  return tidy(
    mapBlock(root, f.parent.id, (p) => {
      const of = [...(p.cond as Group<L>).of];
      of.splice(f.index, 1, ...children);
      return { ...p, cond: { ...(p.cond as Group<L>), of } };
    }),
  );
}

/**
 * 서버가 받는 모양으로 다듬는다: 같은 종류 묶음 안의 묶음(지속 시간·아님 없음)은 펴고, 항이 하나뿐인 묶음은 그 항으로
 * 바꾼다(지속 시간·아님을 옮길 수 있을 때). 맨 위에 묶음(지속 시간·아님 없음) 하나만 남으면 그 묶음이 맨 위가 된다. 잎 하나만
 * 남은 맨 위는 그대로 둔다 — 대화상자가 간단 모드로 돌아간다.
 */
export function tidy<L extends AnyLeaf>(root: Block<L>): Block<L> {
  const walk = (b: Block<L>): Block<L> => {
    if (!isGroup(b.cond)) {
      return b;
    }
    const kind = b.cond.kind;
    const of: Block<L>[] = [];
    for (const raw of b.cond.of.map(walk)) {
      const c = isGroup(raw.cond) ? collapse(raw) : raw;
      if (isGroup(c.cond) && c.cond.kind === kind && !c.not && c.forSecs === 0) {
        of.push(...c.cond.of);
      } else if (!isGroup(c.cond) || c.cond.of.length > 0) {
        of.push(c);
      }
    }
    return { ...b, cond: { kind, of } };
  };
  const top = walk(root);
  const only = isGroup(top.cond) && top.cond.of.length === 1 ? top.cond.of[0]! : null;
  return only && isGroup(only.cond) && !only.not && only.forSecs === 0
    ? { ...top, cond: only.cond }
    : top;
}

/** 항이 하나뿐인 묶음을 그 항으로(옮길 수 없으면 그대로 — 검사가 알린다) */
function collapse<L extends AnyLeaf>(g: Block<L>): Block<L> {
  const of = (g.cond as Group<L>).of;
  if (of.length !== 1) {
    return g;
  }
  const c = of[0]!;
  if (g.forSecs > 0 && c.forSecs > 0) {
    return g;
  }
  if (g.not && c.not) {
    return g;
  }
  return {
    ...c,
    forSecs: c.forSecs || g.forSecs,
    not: c.not || g.not,
    notFor: c.not ? c.notFor : g.notFor,
  };
}

// ---- 대상·평가 자리 ----

export type Locality = "node" | "leader" | "either";

/** 잎의 평가 자리(서버 `AlertCondition::locality`) */
export function locality(kind: LeafKind): Locality {
  switch (kind) {
    case "node_metric":
    case "vm_metric":
    case "pool_usage":
    case "vm_failed":
    case "flow_denied":
    case "certificate_expiring":
    case "task_failed":
    case "ha_recovery":
      return "node";
    case "node_link_down":
    case "bond_degraded":
    case "hw_psu_redundancy_lost":
    case "hw_psu_failed":
    case "hw_fan_failed":
    case "hw_temperature":
    case "hw_disk_failing":
    case "hw_memory_errors":
    case "hw_raid_degraded":
    case "hw_bmc_unreachable":
    case "hw_sensor":
    case "hw_event":
      return "either";
    default:
      return "leader";
  }
}

type Subject = Schemas["SubjectKind"];

/** 조건의 대상(서버 `subject_kind`) */
export function subjectOf(kind: LeafKind): Subject {
  switch (kind) {
    case "node_metric":
    case "node_offline":
    case "certificate_expiring":
    case "sdn_central_down":
    case "sdn_chassis_down":
    case "sdn_physnet_not_ready":
    case "sdn_auto_failed":
    case "node_link_down":
    case "bond_degraded":
    case "node_joined":
    case "node_unstable":
    case "node_fc_port_down":
    case "s3_gateway_down":
    case "hw_psu_redundancy_lost":
    case "hw_psu_failed":
    case "hw_fan_failed":
    case "hw_temperature":
    case "hw_disk_failing":
    case "hw_memory_errors":
    case "hw_raid_degraded":
    case "hw_bmc_unreachable":
    case "hw_sensor":
    case "hw_event":
    case "node_power_off":
    case "ha_check_observed":
    case "ha_capacity_insufficient":
    case "overcommit_exceeded":
    case "node_wake_failed":
    case "gpu_xid":
    case "gpu_ecc_uncorrectable":
    case "gpu_temperature":
    case "gpu_missing":
    case "key_provider_unreachable":
    case "node_lockdown_overridden":
    case "node_untrusted":
    case "node_trust_unapproved":
    case "node_unknown_executable":
    case "node_exec_log_tampered":
    case "ca_request_waiting":
    case "node_secrets_locked":
    case "wire_encryption_failed":
    case "port_mirror_failed":
    case "router_bgp_down":
    case "evpn_down":
    case "os_security_updates":
    case "dhcp_failing":
    case "audit_chain_broken":
    case "audit_write_failed":
    case "audit_retention_short":
    case "security_advisory":
      return "node";
    case "gpu_pool_exhausted":
      return "gpu_pool";
    case "s3_down":
    case "capacity_runway":
      return "cluster";
    case "sdn_quorum_lost":
    case "sdn_sync_failed":
      return "sdn";
    case "sdn_gateway_unavailable":
    case "sdn_gateway_failover":
      return "router";
    case "sdn_lb_member_down":
    case "sdn_lb_no_members":
    case "sdn_lb_autoscale_max":
    case "sdn_lb_certificate_expiring":
    case "sdn_lb_server_errors":
      return "load_balancer";
    case "vm_metric":
    case "vm_failed":
    case "flow_denied":
    case "ft_unprotected":
    case "ft_failover":
    case "ft_seed_failed":
    case "usb_disconnected":
    case "share_failed":
    case "ransomware_suspected":
    case "vm_trust_violated":
      return "vm";
    case "share_nearly_full":
      return "shared_folder";
    case "bucket_nearly_full":
    case "bucket_key_expiring":
      return "s3_bucket";
    case "pool_usage":
    case "pool_lock_host_conflict":
    case "pool_path_down":
    case "ceph_fs_down":
    case "ceph_fs_no_standby":
      return "pool";
    case "task_failed":
    case "ha_recovery":
      return "task";
    case "backup_job_failed":
      return "backup_job";
    case "backup_verify_failed":
    case "backup_suspicious":
      return "backup";
    case "backup_store_unavailable":
      return "backup_store";
    case "recovery_check_failed":
      return "recovery_check";
    case "recovery_proof_failed":
    case "recovery_proof_overdue":
      return "recovery_proof";
    case "remediation_waiting":
      return "remediation";
    case "certificate_renew_failed":
      return "certificate";
    case "apply_set_drift":
      return "apply_set";
    case "token_expiring":
    case "token_reuse_detected":
      return "api_token";
    // 원격 연결 토큰(계획 122): 관리 › 전체 클러스터 › 연결
    case "remote_token_expiring":
      return "remote";
    // SAML 인증서·SCIM 토큰(계획 193): 관리 › 인증 영역
    case "realm_credential_expiring":
      return "realm";
    case "dr_rpo_exceeded":
    case "dr_run_failed":
    case "dr_source_returned":
    case "dr_replica_failed":
      return "recovery_plan";
  }
}

/** 한 번 일어나는 일(서버 `is_event`) */
export function isEventKind(kind: LeafKind): boolean {
  return (
    kind === "task_failed" ||
    kind === "ha_recovery" ||
    kind === "backup_job_failed" ||
    kind === "sdn_gateway_failover" ||
    kind === "dr_run_failed" ||
    kind === "hw_event" ||
    kind === "ha_check_observed"
  );
}

/** 잎이 볼 수 있는 대상(서버 `leaf_subjects` — 트리 안의 Task 이벤트는 그 노드·VM) */
export function leafSubjects(kind: LeafKind, host: boolean): Subject[] {
  if (host) {
    return ["vm"];
  }
  if (kind === "task_failed" || kind === "ha_recovery") {
    return ["node", "vm"];
  }
  return [subjectOf(kind)];
}

/** 트리에 넣을 수 있는 잎 종류. 리더가 한 번 보내는 이벤트는 넣지 않는다(서버 400). */
export const TREE_KINDS = [
  "node_metric",
  "vm_metric",
  "pool_usage",
  "node_offline",
  "vm_failed",
  "task_failed",
  "ha_recovery",
  "node_joined",
  "node_unstable",
  "node_fc_port_down",
  "node_link_down",
  "bond_degraded",
  "certificate_expiring",
  "certificate_renew_failed",
  "apply_set_drift",
  "token_expiring",
  "remote_token_expiring",
  "realm_credential_expiring",
  "token_reuse_detected",
  "sdn_quorum_lost",
  "sdn_central_down",
  "sdn_chassis_down",
  "sdn_gateway_unavailable",
  "sdn_sync_failed",
  "sdn_physnet_not_ready",
  "sdn_lb_member_down",
  "sdn_lb_no_members",
  "sdn_lb_autoscale_max",
  "sdn_lb_certificate_expiring",
  "sdn_lb_server_errors",
  "backup_verify_failed",
  "backup_store_unavailable",
  "backup_suspicious",
  "ransomware_suspected",
  "remediation_waiting",
  "vm_trust_violated",
  "recovery_check_failed",
  "recovery_proof_failed",
  "recovery_proof_overdue",
  "dr_rpo_exceeded",
  "dr_source_returned",
  "dr_replica_failed",
  ...HW_KINDS,
] as const satisfies readonly LeafKind[];

/**
 * 트리의 고르기 목록에 없는 잎 종류: 서버가 트리에 받지 않는 것(이벤트·용량)과 규칙 폼·기본 규칙으로만 만드는 것. 빠진 종류가 있으면
 * 타입 검사가 실패한다.
 */
const OTHER_KINDS: Record<Exclude<LeafKind, (typeof TREE_KINDS)[number]>, true> = {
  sdn_auto_failed: true,
  ha_check_observed: true,
  ha_capacity_insufficient: true,
  overcommit_exceeded: true,
  node_wake_failed: true,
  gpu_xid: true,
  gpu_ecc_uncorrectable: true,
  gpu_temperature: true,
  gpu_missing: true,
  key_provider_unreachable: true,
  node_lockdown_overridden: true,
  node_untrusted: true,
  node_trust_unapproved: true,
  node_unknown_executable: true,
  node_exec_log_tampered: true,
  ca_request_waiting: true,
  node_secrets_locked: true,
  wire_encryption_failed: true,
  port_mirror_failed: true,
  router_bgp_down: true,
  evpn_down: true,
  os_security_updates: true,
  dhcp_failing: true,
  audit_chain_broken: true,
  audit_write_failed: true,
  audit_retention_short: true,
  security_advisory: true,
  gpu_pool_exhausted: true,
  capacity_runway: true,
  sdn_gateway_failover: true,
  flow_denied: true,
  ft_unprotected: true,
  ft_failover: true,
  ft_seed_failed: true,
  usb_disconnected: true,
  share_nearly_full: true,
  bucket_nearly_full: true,
  bucket_key_expiring: true,
  s3_down: true,
  s3_gateway_down: true,
  share_failed: true,
  pool_lock_host_conflict: true,
  pool_path_down: true,
  ceph_fs_down: true,
  ceph_fs_no_standby: true,
  backup_job_failed: true,
  dr_run_failed: true,
};

/** 모든 잎 종류(식 파서가 이름을 확인한다) */
export const LEAF_KINDS: readonly LeafKind[] = [
  ...TREE_KINDS,
  ...(Object.keys(OTHER_KINDS) as LeafKind[]),
];

/** `except` 블록을 뺀 나머지 잎들이 정한 대상과 평가 자리 */
export function treeShape(
  root: Block,
  except?: string,
): { subject: Subject | null; place: "node" | "leader" | null } {
  const rest = leaves(root).filter((b) => b.id !== except && !isGroup(b.cond));
  const subjects = rest.map((b) => leafSubjects((b.cond as Leaf).kind, b.host));
  const fixed = subjects.find((s) => s.length === 1)?.[0] ?? null;
  const places = rest.map((b) => locality((b.cond as Leaf).kind));
  const place = places.includes("leader") ? "leader" : places.includes("node") ? "node" : null;
  return { subject: fixed, place };
}

/**
 * 블록 `id`를 `kind`로 바꿀 수 있는지: 대상이 같고(VM 규칙의 노드 조건은 호스트로 — `host`), 평가 자리가 섞이지 않아야
 * 한다. 안 되면 까닭(`subject` · `place`).
 */
export function kindFits(
  root: Block,
  id: string,
  kind: LeafKind,
): { ok: true; host: boolean } | { ok: false; why: "subject" | "place" } {
  const { subject, place } = treeShape(root, id);
  const loc = locality(kind);
  if (place && loc !== "either" && loc !== place) {
    return { ok: false, why: "place" };
  }
  if (!subject) {
    return { ok: true, host: false };
  }
  if (leafSubjects(kind, false).includes(subject)) {
    return { ok: true, host: false };
  }
  if (subject === "vm" && subjectOf(kind) === "node") {
    return { ok: true, host: true };
  }
  return { ok: false, why: "subject" };
}

/** 평가 자리(서버 `evaluator` — 리더 잎이 있으면 리더, 노드 잎만 있으면 노드, 모두 either면 리더) */
export function evaluatorOf(root: Block): "node" | "leader" {
  return treeShape(root).place === "node" ? "node" : "leader";
}

/** 새로 더할 잎: 트리의 대상·자리에 맞는 흔한 조건 */
export function defaultLeaf(root: Block): Block {
  const { subject, place } = treeShape(root);
  if (subject === "vm") {
    return leafBlock({ kind: "vm_metric", metric: "mem_rss", op: "gt", value: 4096 });
  }
  if (subject === "pool") {
    return leafBlock({ kind: "pool_usage", percent: 90 });
  }
  if ((subject === "node" || subject === null) && place !== "leader") {
    return leafBlock({ kind: "node_metric", metric: "mem_percent", op: "gt", value: 90 });
  }
  if (subject === "node") {
    return leafBlock({ kind: "node_link_down", role: "uplink" });
  }
  const first = leaves(root)[0];
  return leafBlock(structuredClone(first!.cond as Leaf));
}

/** 종류를 바꾼 잎의 기본 칸 */
export function leafOfKind(kind: LeafKind): Leaf {
  switch (kind) {
    case "node_metric":
      return { kind, metric: "cpu", op: "gt", value: 90 };
    case "vm_metric":
      return { kind, metric: "cpu", op: "gt", value: 90 };
    case "pool_usage":
      return { kind, percent: 85 };
    case "node_link_down":
      return { kind, role: "uplink" };
    case "hw_temperature":
    case "hw_event":
      return { kind, level: "critical" };
    case "hw_disk_failing":
      return { kind, level: "warning", wear_percent: 90 };
    case "hw_memory_errors":
      return { kind, corrected_per_hour: 10 };
    case "hw_sensor":
      return { kind, kinds: ["voltage"], level: "critical" };
    case "certificate_expiring":
      return { kind, days: 14 };
    case "certificate_renew_failed":
      return { kind, failures: 3 };
    case "token_expiring":
    case "realm_credential_expiring":
      return { kind, days: 30 };
    case "remote_token_expiring":
    case "sdn_lb_certificate_expiring":
      return { kind, days: 14 };
    case "sdn_lb_server_errors":
      return { kind, percent: 5 };
    default:
      return { kind } as Leaf;
  }
}

// ---- 검사 ----

/** 트리 한도(잎 수·깊이·묶음 항 수)와 그 문구 키의 앞부분(`rules` → `rules.problem.many`) */
export interface Limits {
  leaves: number;
  depth: number;
  group: number;
  keys: string;
}

/** 경보 조건 트리의 한도(서버 `alert/tree.rs`) */
export const ALERT_LIMITS: Limits = {
  leaves: MAX_LEAVES,
  depth: MAX_DEPTH,
  group: MAX_GROUP,
  keys: "rules",
};

/** 한도에 닿았는지(새 트리로 셈) */
export function withinLimits<L extends AnyLeaf>(
  root: Block<L>,
  limits: Limits = ALERT_LIMITS,
): boolean {
  const groups = (b: Block<L>): Block<L>[] =>
    isGroup(b.cond) ? [b, ...b.cond.of.flatMap(groups)] : [];
  return (
    leaves(root).length <= limits.leaves &&
    height(root) <= limits.depth &&
    groups(root).every((g) => (g.cond as Group<L>).of.length <= limits.group)
  );
}

/** 보내기 전에 화면이 알릴 모양 문제(블록 id → 번역 키) */
export function shapeProblems<L extends AnyLeaf>(
  root: Block<L>,
  limits: Limits = ALERT_LIMITS,
): Map<string, string> {
  const out = new Map<string, string>();
  const key = (k: string) => `${limits.keys}.problem.${k}`;
  const walk = (b: Block<L>, top: boolean) => {
    if (!isGroup(b.cond)) {
      return;
    }
    if (b.cond.of.length < 2 && !top) {
      out.set(b.id, key("small"));
    }
    if (b.cond.of.length > limits.group) {
      out.set(b.id, key("big"));
    }
    b.cond.of.forEach((c) => walk(c, false));
  };
  walk(root, true);
  if (height(root) > limits.depth) {
    out.set(root.id, key("deep"));
  }
  if (leaves(root).length > limits.leaves) {
    out.set(root.id, key("many"));
  }
  return out;
}

/** 빌더의 상태(대화상자가 갖는다) */
export interface BuilderState {
  root: Block;
  mode: "blocks" | "expr";
  /** 식 보기의 글과 그 오류 */
  text: string;
  textError: string | null;
  /** 잘못 넣은 숫자 칸(`블록 id.칸`) */
  bad: string[];
  /** 서버 오류가 가리킨 블록과 문구 */
  server: { ids: string[]; message: string } | null;
}

export function builderOf(root: Block): BuilderState {
  return { root, mode: "blocks", text: "", textError: null, bad: [], server: null };
}
