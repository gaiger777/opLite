// 용량 예측·HA 대비·시뮬레이션(계획 81)의 서버 자료: `GET /forecast`, `GET /ha/readiness`, `POST /simulate`. 셋 다 루트
// `cluster.read`이고, 온라인 노드가 모두 기능 `capacity-forecast`를 알아야 한다(아니면 409 `cluster_upgrading` — 화면은 "업그레이드
// 뒤 쓸 수 있음"). 시뮬레이션은 읽기 전용이다(Raft 쓰기·Task·감사 없음).
import { keepPreviousData, useQuery } from "@tanstack/react-query";

import { ApiError, api, type ApiClient, call, useApi } from "@/api/client";
import type { components } from "@/api/schema";

export type Trend = components["schemas"]["Trend"];
export type TrendStatus = components["schemas"]["TrendStatus"];
export type ForecastResponse = components["schemas"]["ForecastResponse"];
export type NodeForecast = components["schemas"]["NodeForecast"];
export type PoolForecast = components["schemas"]["PoolForecast"];
export type HaReadiness = components["schemas"]["HaReadiness"];
export type HaReadinessReport = components["schemas"]["HaReadinessReport"];
export type NodeFailureSummary = components["schemas"]["NodeFailureSummary"];
export type ReadinessLevel = components["schemas"]["ReadinessLevel"];
export type SimStep = components["schemas"]["SimStep"];
export type SimStepResult = components["schemas"]["SimStepResult"];
export type SimFailure = components["schemas"]["SimFailure"];
export type SimNodeAfter = components["schemas"]["SimNodeAfter"];
export type SimDrainResult = components["schemas"]["SimDrainResult"];
export type SimRefused = components["schemas"]["SimRefused"];
export type SimulateRequest = components["schemas"]["SimulateRequest"];
export type SimulateResponse = components["schemas"]["SimulateResponse"];

/** 예측 탭의 "만약" vCPU 비율 고르기(계획 86 — 설정값 대신 물어봄) */
export const WHAT_IF_RATIOS = [1, 2, 3, 4, 6, 8, 12, 16] as const;

/** 직선을 맞추는 창(일). 서버가 받는 값만. */
export const WINDOWS = [14, 28, 56, 91] as const;
export type ForecastWindow = (typeof WINDOWS)[number];
export const DEFAULT_WINDOW: ForecastWindow = 28;

/** 예측은 6시간 칸으로 셈하고 서버가 15분 동안 같은 답을 준다 — 그보다 자주 묻지 않는다. */
const FORECAST_REFRESH_MS = 15 * 60_000;
/** 리더는 10초마다 미리 고른다. 홈·노드 상세의 다른 자료처럼 15초마다. */
const READINESS_REFRESH_MS = 15_000;

/** 409 `cluster_upgrading`: 옛 판 노드가 있다(기능 `capacity-forecast`를 모두가 알지 못함). */
export function isUpgrading(error: unknown): boolean {
  return error instanceof ApiError && error.code === "cluster_upgrading";
}

/** 403(루트 읽기 없음)·409(섞인 판)는 일시 실패가 아니라 다시 묻지 않는다. */
function retry(count: number, error: unknown): boolean {
  if (error instanceof ApiError && (error.status === 403 || error.status === 409)) return false;
  return count < 1;
}

/** 창을 바꾸는 동안 앞 창의 답을 그대로 보인다(`isPlaceholderData`) — 화면이 "읽는 중"으로 바뀌어 고르기 초점을 잃지 않게. */
export function useForecast(
  window: ForecastWindow = DEFAULT_WINDOW,
  enabled = true,
  /** "만약" vCPU 비율(계획 86 — 없으면 서버가 설정 `overcommit`의 비율을 쓴다) */
  vcpuRatio?: number,
) {
  const api = useApi();
  return useQuery({
    queryKey: vcpuRatio === undefined ? ["forecast", window] : ["forecast", window, vcpuRatio],
    queryFn: () =>
      call(
        api.GET("/forecast", {
          params: {
            query: { window, ...(vcpuRatio !== undefined && { vcpu_ratio: vcpuRatio }) },
          },
        }),
      ),
    refetchInterval: FORECAST_REFRESH_MS,
    placeholderData: keepPreviousData,
    retry,
    enabled,
  });
}

export function useHaReadiness(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: ["ha", "readiness"],
    queryFn: () => call(api.GET("/ha/readiness")),
    refetchInterval: READINESS_REFRESH_MS,
    retry,
    enabled,
  });
}

/** 시뮬레이션 한 번(읽기 전용). 끝 상태의 N+1도 다시 잰다. */
export function simulate(
  steps: SimStep[],
  readiness = true,
  signal?: AbortSignal,
  client: ApiClient = api,
): Promise<SimulateResponse> {
  return call(client.POST("/simulate", { body: { steps, readiness, use_load: true }, signal }));
}

/** 429 `simulation_busy`(다른 시뮬레이션 둘이 도는 중)는 잠시 뒤 세 번까지 다시 묻는다. 503 시간 넘김·그 밖은 묻지 않는다. */
const BUSY_RETRIES = 3;
function previewRetry(count: number, error: unknown): boolean {
  return error instanceof ApiError && error.status === 429 && count < BUSY_RETRIES;
}
/** 1초, 1.5초, 2초 */
const previewRetryDelay = (attempt: number) => Math.min(1000 + attempt * 500, 2000);

/**
 * 단계 하나의 미리 보기(HA 탭에서 펼친 노드의 장애, 유지보수 대화상자의 비우기). 같은 단계는 30초 동안 다시 묻지 않는다 —
 * 리더의 미리 고르기보다 자주 볼 까닭이 없고, 서버는 API 노드마다 동시에 둘만 돌린다(429 `simulation_busy`). `version`(HA 대비
 * 판정의 `computed_at`)이 바뀌면 새로 묻는다 — 그동안 같은 단계의 앞 답을 그대로 보인다. 화면을 떠나면 묻던 것을 취소한다(`signal`).
 */
export function useStepPreview(step: SimStep, version?: number) {
  const client = useApi();
  return useQuery({
    queryKey: ["simulate", step, version],
    queryFn: ({ signal }) => simulate([step], false, signal, client),
    staleTime: 30_000,
    // 같은 단계의 앞 판정 답만 이어 보인다(다른 노드의 답을 잠깐이라도 보이지 않게)
    placeholderData: (previous, query) =>
      query && JSON.stringify(query.queryKey[1]) === JSON.stringify(step) ? previous : undefined,
    retry: previewRetry,
    retryDelay: previewRetryDelay,
  });
}
