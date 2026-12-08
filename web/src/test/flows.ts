// 흐름·관측·제안 화면(계획 89-8) 시험의 서버 모양
import type { Node } from "@/api/types";
import type { FlowSimulation, SimulatedFlow } from "@/flows/actions";
import type { FlowRow, FlowsResponse, FlowSuggestion, FlowWatch } from "@/flows/model";
import { folderId, NODE } from "@/test/fixtures";

/** 흐름 관측과 제안을 아는 노드 */
export const FLOW_NODE: Node = {
  ...NODE,
  status: { ...NODE.status, features: ["flow-observe", "flow-suggestions"] },
};

/** 켜진 관측(`days`일 남음) */
export function watch(name: string, days: number, extra: Partial<FlowWatch["status"]> = {}) {
  return {
    id: `019a0f3c-0000-7000-8009-${name.padStart(12, "0").slice(-12)}`,
    name,
    revision: 1,
    labels: {},
    spec: {
      scope: { folder: "019a0f3c-0000-7000-8004-000000000001" },
      // 화면의 now는 응답보다 먼저 잡히므로, 1분 앞당겨 "N일 남음" 올림이 초 경계에 흔들리지 않게
      until: Math.floor(Date.now() / 1000) + days * 86_400 - 60,
      log: { allowed: true, denied: true },
    },
    status: { expired: false, nodes: [], ...extra },
  } as unknown as FlowWatch;
}

export function flows(rows: FlowRow[], extra: Partial<FlowsResponse> = {}): FlowsResponse {
  return {
    from_ms: 0,
    to_ms: 1,
    live: false,
    group_by: "flow",
    vms: 2,
    rows,
    truncated: false,
    incomplete_nodes: [],
    ...extra,
  };
}

/** 제안(범위는 폴더 `prod`, 상태와 칸은 시험마다) */
export function suggestion(
  name: string,
  status: Partial<FlowSuggestion["status"]>,
): FlowSuggestion {
  const now = Math.floor(Date.now() / 1000);
  return {
    id: `019a0f3c-0000-7000-800a-${name.padStart(12, "0").slice(-12)}`,
    name,
    revision: 3,
    labels: {},
    spec: {
      scope: { folder: folderId("prod"), recursive: true },
      window: { from: now - 14 * 86_400, to: now },
      group_by: "auto",
      egress: false,
      include_denied: false,
    },
    // 서버는 셈 결과 칸을 늘 보낸다(빈 셈이면 빈 목록·0)
    status: {
      state: "ready",
      since: now - 600,
      group_by: "",
      groups: [],
      rules: [],
      fixes: [],
      warnings: [],
      stats: { nics: 0, nics_observed: 0, nics_grouped: 0, flows: 0, connections: 0 },
      ...status,
    },
  } as unknown as FlowSuggestion;
}

/** 막힐 흐름 한 줄(돌려 보기 답 — 기록 칸 + 지금·뒤 판정) */
export function simulatedFlow(extra: Partial<SimulatedFlow>): SimulatedFlow {
  return {
    vm: "019a0f3c-0000-7000-8001-000000000001",
    nic: 0,
    dir: "in",
    proto: 6,
    port: 22,
    rule: "default-in",
    verdict: "allow",
    count: 1,
    first_ms: 0,
    last_ms: 0,
    now: "allow",
    then: "deny",
    then_rule: "default-in",
    ...extra,
  } as SimulatedFlow;
}

/** 돌려 보기 답(89-7 `FlowSimulation`): 그룹마다 막힐 흐름 — 줄·연결 수는 그 흐름으로 센다 */
export function simulation(
  groups: { group: string; would_block: SimulatedFlow[]; newly_allowed?: number }[],
  extra: Partial<FlowSimulation> = {},
): FlowSimulation {
  const sum = (rows: SimulatedFlow[]) => rows.reduce((n, f) => n + f.count, 0);
  return {
    window: { from: 0, to: 1 },
    nics: 3,
    unobserved_nics: 0,
    unobserved: [],
    flows: 40,
    connections: 1234,
    unknown: 0,
    would_block: groups.reduce((n, g) => n + g.would_block.length, 0),
    newly_allowed: groups.reduce((n, g) => n + (g.newly_allowed ?? 0), 0),
    groups: groups.map((g) => ({
      group: g.group,
      would_block: g.would_block,
      would_block_flows: g.would_block.length,
      would_block_connections: sum(g.would_block),
      newly_allowed_flows: g.newly_allowed ?? 0,
      newly_allowed_connections: g.newly_allowed ?? 0,
    })),
    incomplete_nodes: [],
    truncated: false,
    ...extra,
  };
}
