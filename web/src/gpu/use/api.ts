// GPU를 쓰는 화면(계획 94-8b — VM 만들기 GPU 칸·대시보드 카드)이 읽는 것. 실시간 목록(watch) 종류가 아니어서 열 때 읽고
// 잠깐 둔다. 부르는 쪽이 `enabled`로 GPU가 있는 클러스터에서만 묻는다(없는 클러스터는 요청이 늘지 않게).
import { useQuery } from "@tanstack/react-query";

import { api, call } from "@/api/client";

/** 다시 읽는 간격(ms) — 풀 쓰임·GPU 표본 */
const REFRESH_MS = 30_000;

export const GPU_POOLS_KEY = ["gpu-pools"] as const;
export const GPUS_KEY = ["gpus"] as const;
export const NODE_GROUPS_KEY = ["node-groups"] as const;

/** `GET /gpu-pools` */
export function useGpuPools(enabled: boolean) {
  return useQuery({
    queryKey: GPU_POOLS_KEY,
    queryFn: () => call(api.GET("/gpu-pools")),
    select: (list) => list.items,
    enabled,
    refetchInterval: REFRESH_MS,
  });
}

/** `GET /gpus`(장치·풀·붙은 VM·최신 표본) */
export function useGpuRows(enabled: boolean) {
  return useQuery({
    queryKey: GPUS_KEY,
    queryFn: () => call(api.GET("/gpus")),
    select: (list) => list.items,
    enabled,
    refetchInterval: REFRESH_MS,
  });
}

/** `GET /node-groups` */
export function useNodeGroups(enabled: boolean) {
  return useQuery({
    queryKey: NODE_GROUPS_KEY,
    queryFn: () => call(api.GET("/node-groups")),
    select: (list) => list.items,
    enabled,
  });
}
