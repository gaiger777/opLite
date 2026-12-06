// 흐름·제안 화면(계획 89-8)의 순수 함수: 범위·기간 쿼리, 상대·서비스 이름, 관측 띠 요약, 2D 묶음 그림 자료, 제안 상태·규칙 글.
// 화면 코드 없이 시험한다(`model.test.ts`).
import type { components } from "@/api/schema";
import type { Vm } from "@/api/types";

type Schemas = components["schemas"];
export type FlowRow = Schemas["FlowRow"];
export type FlowsResponse = Schemas["FlowsResponse"];
export type FlowGroupBy = Schemas["FlowGroupBy"];
export type PeerRef = Schemas["PeerRef"];
export type Verdict = Schemas["Verdict"];
export type FlowWatch = Schemas["Resource_FlowWatchSpec_FlowWatchStatus"];
export type FlowWatchScope = Schemas["FlowWatchScope"];
export type FlowSuggestion = Schemas["Resource_FlowSuggestionSpec_FlowSuggestionStatus"];
export type SuggestionState = Schemas["SuggestionState"];
export type SuggestedRule = Schemas["SuggestedRule"];
export type SuggestedGroup = Schemas["SuggestedGroup"];
export type SuggestedFix = Schemas["SuggestedFix"];
export type Evidence = Schemas["Evidence"];
export type Confidence = Schemas["Confidence"];
export type Rule = Schemas["Rule"];

export const DAY_MS = 86_400_000;

// ---- 범위·기간 ----

/** 흐름 화면의 범위 종류(주소 쿼리 키와 같다). `all`은 볼 수 있는 VM 모두 */
export const SCOPE_KINDS = ["vm", "folder", "network", "security_group"] as const;
export type ScopeKind = (typeof SCOPE_KINDS)[number];
export type Scope = { kind: "all" } | { kind: ScopeKind; id: string };

/** 주소 쿼리의 범위(하나만 — 처음 맞는 것) */
export function scopeOf(params: URLSearchParams): Scope {
  for (const kind of SCOPE_KINDS) {
    const id = params.get(kind);
    if (id) {
      return { kind, id };
    }
  }
  return { kind: "all" };
}

/** 범위를 주소 쿼리에 쓴다(다른 범위 키는 지운다) */
export function writeScope(params: URLSearchParams, scope: Scope) {
  for (const kind of SCOPE_KINDS) {
    params.delete(kind);
  }
  if (scope.kind !== "all") {
    params.set(scope.kind, scope.id);
  }
}

/** 흐름 화면의 기간. `hour`는 분 칸(`/flows/live`), 나머지는 시간 칸(`/flows`) */
export const PERIODS = ["hour", "day", "week", "month"] as const;
export type Period = (typeof PERIODS)[number];

const PERIOD_MS: Record<Period, number> = {
  hour: 3_600_000,
  day: DAY_MS,
  week: 7 * DAY_MS,
  month: 30 * DAY_MS,
};

export function periodOf(raw: string | null): Period {
  return (PERIODS as readonly string[]).includes(raw ?? "") ? (raw as Period) : "day";
}

/** 지표 범위(`?range=` — VM 모니터)를 흐름 기간으로: 1년은 서버 상한(90일) 안의 30일 */
export function periodOfRange(range: string): Period {
  return range === "hour" || range === "day" || range === "week" ? range : "month";
}

/** 흐름 질의의 쿼리(범위·기간·거름·묶기). `now`는 시험용 */
export interface FlowFilter {
  dir?: "in" | "out";
  verdict?: string;
  groupBy: FlowGroupBy;
  limit?: number;
}

export function flowQuery(
  scope: Scope,
  period: Period,
  filter: FlowFilter,
  now: number,
): { live: boolean; query: Record<string, string | number> } {
  const query: Record<string, string | number> = { group_by: filter.groupBy };
  if (scope.kind !== "all") {
    query[scope.kind] = scope.id;
  }
  if (filter.dir) {
    query.dir = filter.dir;
  }
  if (filter.verdict) {
    query.verdict = filter.verdict;
  }
  if (filter.limit) {
    query.limit = filter.limit;
  }
  if (period === "hour") {
    return { live: true, query: { ...query, minutes: 60 } };
  }
  // 시간 칸으로 잘라 같은 시간 안의 같은 질의가 서버 캐시(10초)와 화면 캐시에 맞게
  const hour = 3_600_000;
  const to = Math.floor(now / hour) * hour + hour - 1;
  return { live: false, query: { ...query, from: to + 1 - PERIOD_MS[period], to } };
}

// ---- 이름 ----

const PROTOCOLS: Record<number, string> = { 1: "ICMP", 6: "TCP", 17: "UDP", 58: "ICMPv6" };

export function protoName(proto: number | undefined): string {
  return proto === undefined ? "—" : (PROTOCOLS[proto] ?? `IP ${proto}`);
}

/** 서비스 이름(`TCP 443`·`ICMP`). ICMP는 형이 포트 자리지만 규칙에 형 칸이 없어 이름만 */
export function serviceName(proto: number | undefined, port: number | undefined): string {
  if (proto === undefined) {
    return "—";
  }
  if (proto === 1 || proto === 58 || port === undefined || port === 0) {
    return protoName(proto);
  }
  return `${protoName(proto)} ${port}`;
}

/** 상대 주소에서 `/32`·`/128`을 뗀다(접힌 칸 `/24`·`/64`는 그대로) */
export function shortAddress(peer: string | undefined): string | undefined {
  return peer?.replace(/\/(32|128)$/, "");
}

export interface PeerNames {
  vm(id: string): string | undefined;
  lb?(id: string): string | undefined;
  node?(id: string): string | undefined;
}

/**
 * 상대의 보일 이름과 종류. VM·LB·노드는 이름(주소는 덧붙임), 볼 수 없는 VM(`vm_hidden`)은 주소만, 바깥은 주소(없으면 접힌 칸 —
 * 어디든). `t`는 i18n 함수다.
 */
export function peerLabel(
  peer: string | undefined,
  ref: PeerRef | undefined,
  names: PeerNames,
  t: (key: string) => string,
): { name: string; address?: string; hidden: boolean } {
  const address = shortAddress(peer);
  const kind = ref?.kind ?? "unknown";
  if (kind === "vm_hidden") {
    return { name: address ?? t("flows.peer.anywhere"), hidden: true };
  }
  const named =
    ref?.id === undefined
      ? undefined
      : kind === "vm"
        ? names.vm(ref.id)
        : kind === "lb" || kind === "lb_monitor"
          ? names.lb?.(ref.id)
          : kind === "node"
            ? names.node?.(ref.id)
            : undefined;
  if (named) {
    return { name: named, address, hidden: false };
  }
  return { name: address ?? t("flows.peer.anywhere"), hidden: false };
}

// ---- 관측 ----

/** 관측이 지금 켜져 있는지(끝나지 않음) */
export function watchActive(watch: FlowWatch, nowSecs: number): boolean {
  return !watch.status.expired && watch.spec.until > nowSecs;
}

/** 관측 띠: 켜진 관측 수와 가장 먼저 끝나는 것의 남은 날(올림) */
export function watchSummary(
  watches: readonly FlowWatch[],
  nowSecs: number,
): { active: FlowWatch[]; soonest?: FlowWatch; daysLeft?: number; sampled: boolean } {
  const active = watches
    .filter((w) => watchActive(w, nowSecs))
    .sort((a, b) => a.spec.until - b.spec.until);
  const soonest = active[0];
  const sampled = active.some((w) => w.status.nodes.some((n) => (n.sampled_pct ?? 0) > 0));
  return {
    active,
    soonest,
    daysLeft: soonest ? Math.max(1, Math.ceil((soonest.spec.until - nowSecs) / 86_400)) : undefined,
    sampled,
  };
}

/** 관측 범위의 종류(칸 하나만 있다) */
export function watchScopeKind(
  scope: FlowWatchScope,
): "folder" | "network" | "security_group" | "labels" | "vms" {
  if (scope.folder) return "folder";
  if (scope.network) return "network";
  if (scope.security_group) return "security_group";
  if (scope.labels && Object.keys(scope.labels).length > 0) return "labels";
  return "vms";
}

/**
 * 관측 범위가 이 VM을 덮는지(VM 모니터의 관측 띠). 폴더는 경로(하위 폴더는 `recursive`일 때), 네트워크·보안 그룹은 NIC가 쓰는
 * 이름(범위는 id — `names`가 이름으로), 레이블은 모두 맞아야. 서버의 범위 풀이와 같은 규칙이다.
 */
export function watchCovers(
  scope: FlowWatchScope,
  vm: Vm,
  names: {
    folderPath(id: string): string;
    network(id: string): string | undefined;
    group(id: string): string | undefined;
  },
): boolean {
  const nics = vm.spec.nics ?? [];
  switch (watchScopeKind(scope)) {
    case "vms":
      return (scope.vms ?? []).includes(vm.id);
    case "folder": {
      const root = names.folderPath(scope.folder!);
      const path = vm.spec.folder ? names.folderPath(vm.spec.folder) : "/";
      return (
        path === root ||
        (scope.recursive !== false && (root === "/" || path.startsWith(`${root}/`)))
      );
    }
    case "network":
      return nics.some((n) => n.network === names.network(scope.network!));
    case "security_group":
      return nics.some((n) =>
        (n.security_groups ?? []).includes(names.group(scope.security_group!) ?? ""),
      );
    case "labels":
      return Object.entries(scope.labels ?? {}).every(([k, v]) => vm.labels?.[k] === v);
  }
}

/** 흐름 화면의 범위 → 관측 범위(VM 하나는 `vms`) */
export function watchScopeOf(scope: Scope): FlowWatchScope | undefined {
  switch (scope.kind) {
    case "all":
      return undefined;
    case "vm":
      return { vms: [scope.id], recursive: true };
    case "folder":
      return { folder: scope.id, recursive: true };
    case "network":
      return { network: scope.id, recursive: true };
    case "security_group":
      return { security_group: scope.id, recursive: true };
  }
}

/** 흐름 답의 배지(표 위 한 줄): 잘림·답 없는 노드·지워진 앞 기간·상한으로 놓친 기록·접힌 상대 */
export function responseBadges(
  res: FlowsResponse,
): ("truncated" | "incomplete" | "truncatedBefore" | "sampled" | "folded")[] {
  const out: ("truncated" | "incomplete" | "truncatedBefore" | "sampled" | "folded")[] = [];
  if (res.truncated) out.push("truncated");
  if (res.incomplete_nodes.length > 0) out.push("incomplete");
  if (res.truncated_before_ms !== undefined) out.push("truncatedBefore");
  if (res.rows.some((r) => r.sampled)) out.push("sampled");
  if (res.rows.some((r) => r.folded)) out.push("folded");
  return out;
}

// ---- 2D 묶음 그림 ----

/** 그림 상한(설계 §11): VM 200·선 1,000을 넘으면 묶음 상자만(VM 이름 없이) */
export const GRAPH_MAX_VMS = 200;
export const GRAPH_MAX_EDGES = 1000;
/** 선 이름표에 보일 서비스 수(나머지는 `+n`) */
export const EDGE_LABELS = 3;

/** 그림의 묶기: 폴더·보안 그룹(첫 NIC의 첫 그룹)·레이블 키 하나 */
export type GraphGroupBy = "folder" | "security_group" | `label:${string}`;

/** 레이블 키 차례(설계 §8.2 auto와 같은 선호 차례) */
export const PREFERRED_LABELS = ["tier", "role", "app", "k8s.orbivisor.io/role"];

/** 범위 VM이 가진 선호 레이블 키(그림 묶기 고르기) */
export function labelKeys(vms: readonly Vm[]): string[] {
  const keys = new Set<string>();
  for (const vm of vms) {
    for (const key of Object.keys(vm.labels ?? {})) {
      if (PREFERRED_LABELS.includes(key)) {
        keys.add(key);
      }
    }
  }
  return PREFERRED_LABELS.filter((k) => keys.has(k));
}

/** 그림의 상자 종류: VM 묶음·볼 수 없는 VM·부하 분산기·노드·바깥(구름) */
export type BoxKind = "group" | "hidden" | "lb" | "node" | "external";

export interface GraphBox {
  id: string;
  kind: BoxKind;
  /** 묶음 이름(묶음 상자만 — 다른 상자는 화면이 종류 이름을 쓴다) */
  label: string;
  /** 묶음의 VM 이름(차례대로, 상한을 넘으면 비움) */
  vms: string[];
  count: number;
  /** 왼쪽 → 오른쪽 단(바깥·들어오는 선 없는 상자 0) */
  rank: number;
}

export interface GraphEdge {
  from: string;
  to: string;
  /** 서비스 이름(연결 수 큰 차례) */
  services: string[];
  count: number;
  /** 막힌(막힐 뻔한) 연결이 있음 */
  denied: boolean;
}

export interface Graph {
  boxes: GraphBox[];
  edges: GraphEdge[];
  /** VM·선 상한을 넘어 묶음만 그렸음 */
  groupsOnly: boolean;
}

/** VM이 든 묶음 이름(없으면 빈 글 — 화면이 "묶음 없음"으로) */
export function groupOf(vm: Vm, by: GraphGroupBy, folderPath: (id: string) => string): string {
  if (by === "folder") {
    return vm.spec.folder ? folderPath(vm.spec.folder) : "/";
  }
  if (by === "security_group") {
    return (
      vm.spec.nics?.find((n) => (n.security_groups ?? []).length > 0)?.security_groups?.[0] ?? ""
    );
  }
  return vm.labels?.[by.slice("label:".length)] ?? "";
}

/**
 * `vm_pair` 줄로 2D 묶음 그림 자료를 만든다. 흐름 A→B는 A의 `out` 줄과 B의 `in` 줄로 두 번 기록되므로 선은 받는 쪽 `in` 줄로
 * 세고, `out` 줄은 상대가 기록하지 않은(범위 밖·관측 밖) 곳일 때만 센다. 같은 상자 쌍의 줄은 한 선으로 접고 서비스는 연결 수
 * 차례. 상자 단은 바깥(구름)에서 선을 따라간 걸음 수(닿지 않는 상자는 1단) — web → app → db가 왼쪽에서 오른쪽으로.
 */
export function buildGraph(
  rows: readonly FlowRow[],
  vms: readonly Vm[],
  by: GraphGroupBy,
  folderPath: (id: string) => string,
): Graph {
  const vmById = new Map(vms.map((vm) => [vm.id, vm]));
  const recorders = new Set(rows.map((r) => r.vm).filter((id): id is string => id !== undefined));
  const boxes = new Map<string, GraphBox>();
  const members = new Map<string, Set<string>>();
  const box = (id: string, kind: BoxKind, label: string) => {
    let b = boxes.get(id);
    if (!b) {
      b = { id, kind, label, vms: [], count: 0, rank: 1 };
      boxes.set(id, b);
      members.set(id, new Set());
    }
    return b;
  };
  const vmBox = (id: string): string => {
    const vm = vmById.get(id);
    if (!vm) {
      // 목록에 없는 VM(지워짐·볼 수 없음)은 볼 수 없는 VM 상자로
      box("hidden", "hidden", "");
      return "hidden";
    }
    const name = groupOf(vm, by, folderPath);
    const boxId = `g:${name}`;
    box(boxId, "group", name);
    members.get(boxId)!.add(vm.name);
    return boxId;
  };
  const peerBox = (row: FlowRow): string | undefined => {
    const ref = row.peer_ref;
    switch (ref?.kind) {
      case "vm":
        return ref.id ? vmBox(ref.id) : undefined;
      case "vm_hidden":
        box("hidden", "hidden", "");
        return "hidden";
      case "lb":
      case "lb_monitor":
        box("lb", "lb", "");
        return "lb";
      case "node":
        box("node", "node", "");
        return "node";
      default:
        box("external", "external", "");
        return "external";
    }
  };
  type Acc = { count: number; denied: boolean; services: Map<string, number> };
  const acc = new Map<string, Acc>();
  for (const row of rows) {
    if (!row.vm) {
      continue;
    }
    const here = vmBox(row.vm);
    let from: string | undefined;
    let to: string | undefined;
    if (row.dir === "in") {
      from = peerBox(row);
      to = here;
    } else {
      // 상대 VM이 스스로 기록했으면 그쪽 `in` 줄이 같은 흐름이다
      if (row.peer_ref?.kind === "vm" && row.peer_ref.id && recorders.has(row.peer_ref.id)) {
        continue;
      }
      from = here;
      to = peerBox(row);
    }
    if (!from || !to) {
      continue;
    }
    const key = `${from}\u0000${to}`;
    let a = acc.get(key);
    if (!a) {
      a = { count: 0, denied: false, services: new Map() };
      acc.set(key, a);
    }
    a.count += row.count;
    a.denied ||= row.verdict === "deny" || row.verdict === "would_deny";
    const service = serviceName(row.proto, row.port);
    a.services.set(service, (a.services.get(service) ?? 0) + row.count);
  }
  for (const [id, set] of members) {
    const b = boxes.get(id)!;
    b.count = set.size;
    b.vms = [...set].sort();
  }
  const edges: GraphEdge[] = [...acc.entries()]
    .map(([key, a]) => {
      const [from, to] = key.split("\u0000") as [string, string];
      const services = [...a.services.entries()]
        .sort((x, y) => y[1] - x[1] || x[0].localeCompare(y[0]))
        .map(([s]) => s);
      return { from, to, services, count: a.count, denied: a.denied };
    })
    .sort((x, y) => y.count - x.count || x.from.localeCompare(y.from) || x.to.localeCompare(y.to));
  const vmCount = [...boxes.values()].reduce((n, b) => n + (b.kind === "group" ? b.count : 0), 0);
  const groupsOnly = vmCount > GRAPH_MAX_VMS || edges.length > GRAPH_MAX_EDGES;
  if (groupsOnly) {
    for (const b of boxes.values()) {
      b.vms = [];
    }
  }
  rankBoxes(boxes, edges);
  const order = (b: GraphBox) =>
    b.kind === "external" ? 0 : b.kind === "group" ? 1 : b.kind === "lb" ? 2 : 3;
  return {
    boxes: [...boxes.values()].sort(
      (a, b) => a.rank - b.rank || order(a) - order(b) || a.label.localeCompare(b.label),
    ),
    edges: edges.slice(0, GRAPH_MAX_EDGES),
    groupsOnly,
  };
}

/**
 * 단: 바깥(구름)과 들어오는 선이 없는 상자(부하 분산기·볼 수 없는 VM·먼저 거는 묶음)가 0, 그 밖은 거기서 오는 가장 긴 걸음 수 —
 * web → app → db가 db로 바로 오는 선이 있어도 차례대로 선다. 되돌아가는 선(고리)은 깊이 우선으로 찾아 빼고, 닿지 않는 고리는 1.
 */
function rankBoxes(boxes: Map<string, GraphBox>, edges: readonly GraphEdge[]) {
  const next = new Map<string, string[]>();
  const incoming = new Set<string>();
  for (const e of edges) {
    if (e.from === e.to) continue;
    next.set(e.from, [...(next.get(e.from) ?? []), e.to]);
    incoming.add(e.to);
  }
  const start = [...boxes.keys()].filter((id) => id === "external" || !incoming.has(id));
  // 깊이 우선으로 끝난 차례(역순이 위상 차례), 지금 길 위에 있는 상자로 가는 선은 되돌아가는 선
  const order: string[] = [];
  const state = new Map<string, "open" | "done">();
  const back = new Set<string>();
  const visit = (id: string) => {
    state.set(id, "open");
    for (const to of next.get(id) ?? []) {
      if (state.get(to) === "open") back.add(`${id}\u0000${to}`);
      else if (!state.has(to)) visit(to);
    }
    state.set(id, "done");
    order.push(id);
  };
  start.forEach((id) => !state.has(id) && visit(id));
  const rank = new Map<string, number>(start.map((id) => [id, 0]));
  for (const id of order.reverse()) {
    const r = rank.get(id);
    if (r === undefined) continue;
    for (const to of next.get(id) ?? []) {
      // 바깥(구름)은 늘 맨 왼쪽 — 나가는 연결은 되돌아가는 선으로 그린다
      if (to !== "external" && !back.has(`${id}\u0000${to}`) && (rank.get(to) ?? -1) < r + 1) {
        rank.set(to, r + 1);
      }
    }
  }
  for (const [id, b] of boxes) {
    b.rank = rank.get(id) ?? 1;
  }
}

// ---- 제안 ----

/** 상태 칩의 색 */
export function stateTone(
  state: SuggestionState,
): "success" | "warning" | "danger" | "info" | "neutral" {
  switch (state) {
    case "ready":
    case "enforced":
      return "success";
    case "applied":
      return "info";
    case "stale":
      return "warning";
    case "failed":
      return "danger";
    case "computing":
      return "info";
    case "dismissed":
      return "neutral";
  }
}

/** 고치기·적용을 받는 상태 */
export function editable(state: SuggestionState): boolean {
  return state === "ready";
}

/** 닫힌(더 할 일이 없는) 상태 */
export function closed(state: SuggestionState): boolean {
  return state === "dismissed" || state === "enforced";
}

export function confidenceTone(c: Confidence): "success" | "warning" | "neutral" {
  return c === "high" ? "success" : c === "medium" ? "warning" : "neutral";
}

/** 규칙 상대 글: 원격 그룹(`@sg-web`)·CIDR·어디든 */
export function remoteText(rule: Rule, anywhere: string): string {
  if (rule.remote_group) {
    return `@${rule.remote_group}`;
  }
  if (!rule.remote || rule.remote === "0.0.0.0/0" || rule.remote === "::/0") {
    return anywhere;
  }
  return rule.remote;
}

/** 규칙의 서비스 글(`TCP 443`·`TCP 8000-8080`·`ICMP`·모두) */
export function ruleService(rule: Rule, any: string): string {
  if (!rule.protocol) {
    return any;
  }
  const name = rule.protocol.toUpperCase().replace("ICMPV6", "ICMPv6");
  return rule.ports ? `${name} ${rule.ports}` : name;
}

/** 제안에서 만든 그룹 이름(적용 뒤 맞은 수를 읽을 그룹) */
export function suggestedGroups(s: FlowSuggestion): string[] {
  return (s.status.groups ?? []).map((g) => g.security_group);
}

/** 고친 것에 VM 하나를 다른 묶음으로 옮김을 더한다(같은 묶음이면 옮김을 지움) */
export function withMove(
  edits: Schemas["SuggestionEdits"] | undefined,
  vm: string,
  to: string,
  from: string,
): Schemas["SuggestionEdits"] {
  const moves = { ...(edits?.moves ?? {}) };
  if (to === from) {
    delete moves[vm];
  } else {
    moves[vm] = to;
  }
  return { drop: [...(edits?.drop ?? [])], renames: { ...(edits?.renames ?? {}) }, moves };
}

/** 고친 것에 규칙(고치기) 빼기를 더하거나 되살린다 */
export function withDrop(
  edits: Schemas["SuggestionEdits"] | undefined,
  key: string,
  drop: boolean,
): Schemas["SuggestionEdits"] {
  const set = new Set(edits?.drop ?? []);
  if (drop) {
    set.add(key);
  } else {
    set.delete(key);
  }
  return {
    drop: [...set].sort(),
    renames: { ...(edits?.renames ?? {}) },
    moves: { ...(edits?.moves ?? {}) },
  };
}

/** 묶음 이름 바꾸기(`sg-` 앞 이름) */
export function withRename(
  edits: Schemas["SuggestionEdits"] | undefined,
  from: string,
  to: string,
): Schemas["SuggestionEdits"] {
  const renames = { ...(edits?.renames ?? {}) };
  if (from === to) {
    delete renames[from];
  } else {
    renames[from] = to;
  }
  return { drop: [...(edits?.drop ?? [])], moves: { ...(edits?.moves ?? {}) }, renames };
}

// ---- 규칙 꼬리표 ----

/** 그룹 id의 꼬리표 앞(서버 `group_prefix` — id 끝 12자, 계획 89-3·89-4 합치기에서 바뀜) */
export function groupPrefix(id: string): string {
  return id.replace(/-/g, "").slice(-12);
}

/**
 * 흐름 줄의 규칙 꼬리표(`<그룹 12자>.<순번 0부터>`·`default-in`·`default-out`·`observe`·`missing`) → 보일 글. 그룹 규칙은
 * "그룹 이름 #순번(1부터)", 모르는 그룹은 꼬리표 그대로. `t`는 i18n 함수다.
 */
export function ruleLabel(
  rule: string | undefined,
  groups: ReadonlyMap<string, string>,
  t: (key: string) => string,
): string {
  if (!rule) {
    return "—";
  }
  if (rule === "default-in" || rule === "default-out" || rule === "observe" || rule === "missing") {
    return t(`flows.rule.${rule}`);
  }
  const [prefix, n] = rule.split(".");
  const name = prefix ? groups.get(prefix) : undefined;
  const index = Number(n);
  return name && Number.isInteger(index) ? `${name} #${index + 1}` : rule;
}
