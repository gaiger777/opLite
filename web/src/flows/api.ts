// 흐름·관측·제안 화면(계획 89-8)의 질의와 쓰기: `/flows`·`/flows/live`·`/flow-watches`·`/security-groups/{key}/hits`·
// `/flow-suggestions`(계획 89-2·89-5·89-6 끝점). 돌려 보기·적용·집행(계획 89-7)은 `actions.ts`.
import { keepPreviousData, useQueries, useQuery, useQueryClient } from "@tanstack/react-query";

import { api, type ApiClient, ApiError, call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import type { FlowsResponse, FlowSuggestion, FlowWatch } from "@/flows/model";

type Schemas = components["schemas"];
export type SecurityGroupHits = Schemas["SecurityGroupHits"];
export type CreateWatch = Schemas["CreateFlowWatchRequest"];
export type CreateSuggestion = Schemas["CreateFlowSuggestionRequest"];
export type SuggestionEdits = Schemas["SuggestionEdits"];

export { FLOW_OBSERVE, FLOW_SUGGESTIONS, useClusterFeature } from "@/flows/feature";

/** 기능을 모르는 서버의 답: 섞인 판(409 `cluster_upgrading`)이거나 끝점이 없는 옛 서버(404 "no API at …") */
export function isOldServer(error: unknown): boolean {
  return (
    error instanceof ApiError &&
    ((error.status === 409 && error.code === "cluster_upgrading") ||
      (error.status === 404 && error.message.startsWith("no API at ")))
  );
}

/** 권한 없음(`network.flows`가 어디에도 없음) */
export function isForbidden(error: unknown): boolean {
  return error instanceof ApiError && error.status === 403;
}

/** 404·403·409는 다시 묻지 않는다 */
function retry(count: number, error: unknown) {
  return !(error instanceof ApiError && [403, 404, 409].includes(error.status)) && count < 2;
}

export function useFlows(live: boolean, query: Record<string, string | number>, enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: ["flows", live, query],
    queryFn: (): Promise<FlowsResponse> =>
      live
        ? call(api.GET("/flows/live", { params: { query } }))
        : call(api.GET("/flows", { params: { query } })),
    enabled,
    retry,
    placeholderData: keepPreviousData,
    // 분 칸은 1분마다 닫히고 서버 캐시는 10초다
    refetchInterval: live ? 60_000 : false,
  });
}

/** 흐름 관측 목록 — 리더가 상태를 60초에 한 번 쓴다 */
export function useFlowWatches(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: ["flow-watches"],
    queryFn: async (): Promise<FlowWatch[]> =>
      (await call(api.GET("/flow-watches"))).items as FlowWatch[],
    enabled,
    retry,
    refetchInterval: 60_000,
  });
}

export function useCreateWatch() {
  const api = useApi();
  const client = useQueryClient();
  return async (body: CreateWatch) => {
    const watch = await call(api.POST("/flow-watches", { body }));
    await client.invalidateQueries({ queryKey: ["flow-watches"] });
    return watch;
  };
}

/** 규칙 맞은 수(기간은 유닉스 밀리초) */
export function useHits(group: string, from: number, to: number, enabled = true) {
  const api = useApi();
  return useQuery({ ...hitsQuery(group, from, to, api), enabled });
}

function hitsQuery(group: string, from: number, to: number, client: ApiClient = api) {
  return {
    queryKey: ["security-group-hits", group, from, to],
    queryFn: (): Promise<SecurityGroupHits> =>
      call(
        client.GET("/security-groups/{key}/hits", {
          params: { path: { key: group }, query: { from, to } },
        }),
      ),
    retry,
  };
}

/** 여러 그룹의 맞은 수(제안이 만든 그룹 — 많아야 64개, 서버 캐시 10초) */
export function useHitsOf(groups: readonly string[], from: number, to: number) {
  const api = useApi();
  return useQueries({ queries: groups.map((g) => hitsQuery(g, from, to, api)) });
}

/** 막힐 뻔한 수(규칙 + 기본 들어오기) */
export function wouldDeny(hits: SecurityGroupHits): number {
  return hits.rules.reduce((n, r) => n + r.would_deny, 0) + hits.default_in.would_deny;
}

/** 셈·적용 중인 제안이 있으면 자주 다시 읽는다(제안은 watch 대신 질의 — 첫 화면 구독 종류를 늘리지 않음) */
function pollWhileComputing(items: FlowSuggestion[] | FlowSuggestion | undefined) {
  const list = items === undefined ? [] : Array.isArray(items) ? items : [items];
  return list.some((s) => s.status.state === "computing" || s.status.state === "applying")
    ? 2_000
    : 30_000;
}

export function useSuggestions(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: ["flow-suggestions"],
    queryFn: async (): Promise<FlowSuggestion[]> =>
      (await call(api.GET("/flow-suggestions"))).items as FlowSuggestion[],
    enabled,
    retry,
    refetchInterval: (q) => pollWhileComputing(q.state.data),
  });
}

export function useSuggestion(key: string) {
  const api = useApi();
  return useQuery({
    queryKey: ["flow-suggestions", key],
    queryFn: (): Promise<FlowSuggestion> =>
      call(
        api.GET("/flow-suggestions/{key}", { params: { path: { key } } }),
      ) as Promise<FlowSuggestion>,
    retry,
    refetchInterval: (q) => pollWhileComputing(q.state.data),
  });
}

/** 제안 쓰기: 만들기(→ 셈 Task)·고치기(다시 셈)·버리기. 쓴 뒤 목록과 그 제안을 다시 읽는다. */
export function useSuggestionWrites() {
  const api = useApi();
  const client = useQueryClient();
  const refresh = () => client.invalidateQueries({ queryKey: ["flow-suggestions"] });
  return {
    async create(body: CreateSuggestion) {
      const task = await call(api.POST("/flow-suggestions", { body }));
      await refresh();
      return task;
    },
    async patch(s: FlowSuggestion, body: { edits?: SuggestionEdits; recompute?: boolean }) {
      const task = await call(
        api.PATCH("/flow-suggestions/{key}", {
          params: { path: { key: s.id }, header: { "If-Match": s.revision } },
          body,
        }),
      );
      await refresh();
      return task;
    },
    async dismiss(s: FlowSuggestion) {
      await call(
        api.DELETE("/flow-suggestions/{key}", {
          params: { path: { key: s.id }, header: { "If-Match": s.revision } },
        }),
      );
      await refresh();
    },
    refresh,
  };
}
