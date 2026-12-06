// 계획 89-7 끝점(돌려 보기·적용·집행)의 어댑터 — **흉내**: 89-8을 만들 때 서버(89-7)가 아직 없어 요청·응답 꼴을 설계 §9·§10에서
// 손으로 옮겼다(`schema.d.ts`에 없음). 89-7을 합친 뒤 `pnpm gen:api`로 생긴 타입·`api.POST`로 이 파일만 바꾸면 화면은 그대로다.
// 끝점이 없는 서버(404 "no API at …")면 화면이 "이 서버는 아직 모름"으로 알린다(`isOldServer`).
import { api, call } from "@/api/client";
import type { Evidence, PeerRef, Rule } from "@/flows/model";

/** 돌려 보기에서 새 규칙이면 막힐 흐름 하나(설계 §9.1 `would_block`의 줄 — 근거 줄과 같은 칸) */
export interface BlockedFlow {
  vm: string;
  nic: number;
  dir: "in" | "out";
  peer?: string;
  peer_ref?: PeerRef;
  proto: number;
  port: number;
  count: number;
  last_ms: number;
}

/** 돌려 보기 답: 묶음(그룹)마다 막힐 흐름과 새로 열리는 수, 관측되지 않아 모르는 NIC 수 */
export interface SimulateResult {
  from_ms: number;
  to_ms: number;
  groups: { group: string; would_block: BlockedFlow[]; newly_allowed: number }[];
  unknown_nics: number;
}

/** 적용 요청(설계 §9.2) */
export interface ApplyRequest {
  mode: "audit" | "enforce";
  monitor_days: number;
  /** 일부 묶음만(비면 모두) */
  groups?: string[];
}

/** 쓰기가 연 Task(있으면) */
export interface Started {
  task?: string;
}

/** 손 고침 돌려 보기 요청(설계 §9.1 `POST /security-groups/simulate`) */
export interface SimulateGroupsRequest {
  groups: { name: string; spec: { rules: Rule[]; mode?: "enforce" | "audit" } }[];
  window: { from: number; to: number };
}

/** 스키마에 없는 경로를 같은 클라이언트(401 처리 미들웨어)로 보낸다 — 89-7을 합치면 `api.POST`의 타입 경로로 바꾼다 */
type UntypedPost = (
  path: string,
  init: { body?: unknown },
) => Promise<{ data?: unknown; error?: unknown; response: Response }>;

async function post<T>(path: string, body?: unknown): Promise<T> {
  return (await call((api.POST as unknown as UntypedPost)(path, { body }))) as T;
}

const enc = encodeURIComponent;

/** `POST /flow-suggestions/{key}/simulate {window?}` — 기본은 제안 기간 */
export function simulateSuggestion(key: string, window?: { from: number; to: number }) {
  return post<SimulateResult>(`/flow-suggestions/${enc(key)}/simulate`, window ? { window } : {});
}

/** `POST /flow-suggestions/{key}/apply` → Task `flow-suggestion-apply`(202, 중간 실패는 서버가 되돌림) */
export async function applySuggestion(key: string, req: ApplyRequest): Promise<Started> {
  const task = await post<{ id?: string } | undefined>(`/flow-suggestions/${enc(key)}/apply`, req);
  return { task: task?.id };
}

/** `POST /flow-suggestions/{key}/enforce` — 제안이 만든 그룹을 집행으로 */
export async function enforceSuggestion(key: string): Promise<Started> {
  const task = await post<{ id?: string } | undefined>(`/flow-suggestions/${enc(key)}/enforce`);
  return { task: task?.id };
}

/** `POST /security-groups/simulate` — 그룹 화면의 "저장 전 돌려 보기" */
export function simulateGroups(req: SimulateGroupsRequest) {
  return post<SimulateResult>("/security-groups/simulate", req);
}

/** 막힐 흐름 수(모든 묶음) */
export function blockedCount(result: SimulateResult): number {
  return result.groups.reduce((n, g) => n + g.would_block.reduce((m, f) => m + f.count, 0), 0);
}

/** 막힐 흐름 줄을 근거 줄 꼴로(같은 표를 쓴다) */
export function asEvidence(flow: BlockedFlow): Evidence {
  return {
    vm: flow.vm,
    nic: flow.nic,
    peer: flow.peer,
    peer_ref: flow.peer_ref,
    proto: flow.proto,
    port: flow.port,
    count: flow.count,
    first_ms: flow.last_ms,
    last_ms: flow.last_ms,
  };
}
