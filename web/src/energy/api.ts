// 에너지(계획 93)의 서버 자료: `GET /energy`·`/energy/history`(노드 읽기), `GET /nodes/{key}/power`(전력 지금 값),
// `GET /nodes/{key}/power-settings`(전원 관리 설정·단계), `GET /dpm`(DPM 상태·노드 단계). 묻는 문은 부르는 쪽이 `model.ts`로
// 정한다 — 기능을 쓰지 않는 클러스터는 요청이 계획 93 전과 같다.
import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";

import { ApiError, call, useApi } from "@/api/client";
import type { Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { type DpmNodeView, wantsPhases } from "@/energy/model";

/** 요약·노드 전력은 30초마다(노드 표본은 5초지만 카드 숫자는 그보다 자주 바뀔 까닭이 없다) */
const ENERGY_REFRESH_MS = 30_000;
/** DPM 판단은 리더가 30초마다 — 단계는 그보다 자주(2초 모음)라 15초 */
const DPM_REFRESH_MS = 15_000;

export const DPM_KEY = ["dpm"] as const;
export const energyKey = ["energy"] as const;
export const powerSettingsKey = (node: string) => ["power-settings", node] as const;
export const nodePowerKey = (node: string) => ["node-power", node] as const;

/** 403(읽기 없음)·409(섞인 판)·404(옛 서버)는 다시 묻지 않는다 */
function retry(count: number, error: unknown): boolean {
  if (error instanceof ApiError && [403, 404, 409].includes(error.status)) return false;
  return count < 1;
}

export function useEnergy(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: energyKey,
    queryFn: () => call(api.GET("/energy")),
    refetchInterval: ENERGY_REFRESH_MS,
    refetchIntervalInBackground: false,
    retry,
    enabled,
  });
}

export type EnergyRange = "day" | "week";

/** 노드 하나(`node`)나 클러스터 합의 전력 열과 기간 합 */
export function useEnergyHistory(range: EnergyRange, node: string | undefined, enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: ["energy", "history", node ?? "", range],
    queryFn: () =>
      call(
        api.GET("/energy/history", {
          params: { query: { range, points: 96, ...(node && { node }) } },
        }),
      ),
    refetchInterval: range === "day" ? 60_000 : 5 * 60_000,
    refetchIntervalInBackground: false,
    retry,
    enabled,
  });
}

export function useNodePower(node: string, enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: nodePowerKey(node),
    queryFn: () => call(api.GET("/nodes/{key}/power", { params: { path: { key: node } } })),
    refetchInterval: ENERGY_REFRESH_MS,
    refetchIntervalInBackground: false,
    retry,
    enabled,
  });
}

/** 노드의 전원 관리 설정과 단계. 설정이 없으면(404) `null`. `poll`이면 3초마다(깨우기 시험을 지켜볼 때). */
export function usePowerSettings(node: string, enabled = true, poll = false) {
  const api = useApi();
  return useQuery({
    queryKey: powerSettingsKey(node),
    queryFn: async () => {
      try {
        return await call(
          api.GET("/nodes/{key}/power-settings", { params: { path: { key: node } } }),
        );
      } catch (err) {
        if (err instanceof ApiError && err.status === 404) return null;
        throw err;
      }
    },
    refetchInterval: poll ? 3000 : false,
    retry,
    enabled,
  });
}

export function useDpm(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: DPM_KEY,
    queryFn: () => call(api.GET("/dpm")),
    refetchInterval: DPM_REFRESH_MS,
    refetchIntervalInBackground: false,
    retry,
    enabled,
  });
}

/**
 * 노드 id → 전원 단계(`active`가 아닌 노드만). 모든 노드가 `dpm`을 알고 유지보수 노드가 있을 때만 `GET /dpm`을 묻는다
 * (`wantsPhases`). 루트 읽기가 없으면 묻지 않는다.
 */
export function usePowerPhases(nodes: readonly Node[] | undefined): Map<string, DpmNodeView> {
  const perms = usePermissions();
  const dpm = useDpm(perms.has("cluster.read") && wantsPhases(nodes));
  return useMemo(
    () =>
      new Map((dpm.data?.nodes ?? []).filter((n) => n.phase !== "active").map((n) => [n.node, n])),
    [dpm.data],
  );
}
