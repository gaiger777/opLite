// 계획 89-7 끝점(돌려 보기·적용·집행)의 호출 — 생성 타입(`schema.d.ts`)과 같은 `api` 클라이언트(401 처리 미들웨어).
// 제안 돌려 보기·적용·집행은 기능 `flow-suggestions`, 손 고침 돌려 보기는 `flow-observe`가 덮는다(그 기능을 아는 서버면 끝점이 있다).
import { api, type ApiClient, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Task } from "@/api/types";
import type { Evidence, FlowSuggestion } from "@/flows/model";

type Schemas = components["schemas"];
/** 두 돌려 보기의 답(그룹마다 막힐 흐름, 관측되지 않은 NIC, 답 없는 노드·잘림) */
export type FlowSimulation = Schemas["FlowSimulation"];
export type SimulatedFlow = Schemas["SimulatedFlow"];
export type SuggestionSimulateRequest = Schemas["SuggestionSimulateRequest"];
export type ApplyRequest = Schemas["FlowSuggestionApplyRequest"];
export type SecurityGroupSimulateRequest = Schemas["SecurityGroupSimulateRequest"];

/** `POST /flow-suggestions/{key}/simulate` — 새 그룹은 집행으로 셈("집행하면 막힐 것"), 기본은 제안 기간·모든 묶음·고치기 */
export function simulateSuggestion(
  key: string,
  body: SuggestionSimulateRequest = {},
  client: ApiClient = api,
): Promise<FlowSimulation> {
  return call(client.POST("/flow-suggestions/{key}/simulate", { params: { path: { key } }, body }));
}

/** `POST /flow-suggestions/{key}/apply` → 202 Task `flow-suggestion-apply`(제안은 곧바로 `applying`, 중간 실패는 서버가 되돌림) */
export async function applySuggestion(
  s: FlowSuggestion,
  body: ApplyRequest,
  client: ApiClient = api,
): Promise<Task> {
  return (await call(
    client.POST("/flow-suggestions/{key}/apply", {
      params: { path: { key: s.id }, header: { "If-Match": s.revision } },
      body,
    }),
  )) as Task;
}

/** `POST /flow-suggestions/{key}/enforce` → 200 바뀐 제안(`applied`만 — 그 밖 409 `suggestion_not_applied`) */
export async function enforceSuggestion(
  key: string,
  client: ApiClient = api,
): Promise<FlowSuggestion> {
  return (await call(
    client.POST("/flow-suggestions/{key}/enforce", { params: { path: { key } } }),
  )) as FlowSuggestion;
}

/** `POST /security-groups/-simulate` — 그룹 화면의 "저장 전 돌려 보기"(그룹은 이름으로 — 있으면 바꾸고 없으면 새로) */
export function simulateGroups(
  body: SecurityGroupSimulateRequest,
  client: ApiClient = api,
): Promise<FlowSimulation> {
  return call(client.POST("/security-groups/-simulate", { body }));
}

/** 막힐 연결 수(모든 그룹) */
export function blockedCount(result: FlowSimulation): number {
  return result.groups.reduce((n, g) => n + g.would_block_connections, 0);
}

/** 새로 열리는 연결 수(모든 그룹) */
export function openedCount(result: FlowSimulation): number {
  return result.groups.reduce((n, g) => n + g.newly_allowed_connections, 0);
}

/** 막힐 흐름 줄을 근거 줄 꼴로(같은 표를 쓴다) */
export function asEvidence(flow: SimulatedFlow): Evidence {
  return {
    vm: flow.vm,
    nic: flow.nic,
    peer: flow.peer,
    peer_ref: flow.peer_ref,
    proto: flow.proto,
    port: flow.port,
    count: flow.count,
    first_ms: flow.first_ms,
    last_ms: flow.last_ms,
  };
}
