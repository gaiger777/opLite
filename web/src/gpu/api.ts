// GPU 화면(계획 94-8a)의 질의: 풀·클러스터 GPU 표·노드 점검·지표 기록. 모두 늦게 받는 조각에서만 부른다 — GPU가 없는
// 클러스터의 기존 화면 요청은 그대로다(설계 §16).
import { useQuery } from "@tanstack/react-query";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import type { Range } from "@/charts/metrics";

type Schemas = components["schemas"];
export type GpuPool = Schemas["Resource_GpuPoolSpec_GpuPoolStatus"];
export type GpuPoolSpec = Schemas["GpuPoolSpec"];
export type GpuMode = Schemas["GpuMode"];
export type GpuRow = Schemas["GpuRow"];
export type GpuDevice = Schemas["GpuDevice"];
export type GpuSample = Schemas["GpuSample"];
export type CheckLine = Schemas["CheckLine"];
export type GpuPoolPreview = Schemas["GpuPoolPreview"];
export type NodeGpus = Schemas["NodeGpus"];
export type NodeGpuConfig = Schemas["NodeGpuConfig"];
export type MigInstance = Schemas["MigInstance"];
export type GpuAssignment = Schemas["GpuAssignment"];
export type GpuRequest = Schemas["GpuRequest"];

export const GPU_MODES: readonly GpuMode[] = ["passthrough", "vgpu", "mig"];

export const GPU_POOLS_KEY = ["gpu-pools"] as const;
export const GPUS_KEY = ["gpus"] as const;

/** GPU 표의 표본은 노드가 60초마다 새로 읽으므로 30초마다 다시 읽는다 */
const GPUS_REFRESH_MS = 30_000;

/** 차트 다시 읽기(`charts/metrics`의 `refetchMs`와 같은 값). 그 값을 가져오면 늦은 조각(대시보드 GPU 카드)이 `charts/metrics`에
 * 기대어 그 모듈이 첫 화면 묶음에서 따로 조각으로 떨어져 나가므로(첫 화면 +400 B 남짓) 여기 둔다 */
function refetchMs(range: Range): number {
  return range === "hour" ? 5_000 : 60_000;
}

/** GPU 풀 목록 */
export function useGpuPools(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: GPU_POOLS_KEY,
    queryFn: () => call(api.GET("/gpu-pools")).then((list) => list.items),
    enabled,
  });
}

/** 클러스터 GPU 표(`GET /gpus` — 장치·풀·붙은 VM·최근 표본) */
export function useGpus(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: GPUS_KEY,
    queryFn: () => call(api.GET("/gpus")).then((list) => list.items),
    refetchInterval: GPUS_REFRESH_MS,
    enabled,
  });
}

/** 노드 GPU 준비 점검(`GET /nodes/{key}/gpu-check`) */
export function useGpuCheck(node: string) {
  const api = useApi();
  return useQuery({
    queryKey: ["gpu-check", node],
    queryFn: () =>
      call(api.GET("/nodes/{key}/gpu-check", { params: { path: { key: node } } })).then(
        (reply) => reply.items,
      ),
  });
}

/** 노드 GPU 하나의 지표 기록(그 노드가 답한다) */
export function useGpuHistory(node: string, address: string, range: Range) {
  const api = useApi();
  return useQuery({
    queryKey: ["history", "gpu", node, address, range],
    queryFn: () =>
      call(
        api.GET("/metrics/gpu/{key}/{address}", {
          params: { path: { key: node, address }, query: { range } },
        }),
      ),
    refetchInterval: refetchMs(range),
  });
}

/** VM GPU 지표 기록(VM의 모든 GPU 합 — 주인 노드가 답한다) */
export function useVmGpuHistory(vm: string, range: Range, enabled: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: ["history", "vm-gpu", vm, range],
    queryFn: () =>
      call(api.GET("/metrics/vm-gpu/{key}", { params: { path: { key: vm }, query: { range } } })),
    refetchInterval: refetchMs(range),
    enabled,
  });
}
