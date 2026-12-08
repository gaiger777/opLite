// GPU를 쓰는 화면(계획 94-8b — VM 만들기 GPU 칸·대시보드 카드)이 읽는 것. GPU 화면(94-8a)과 같은 질의 키를 쓰므로 캐시 모양이
// 같아야 한다 — 그래서 그쪽 훅을 그대로 쓴다. 부르는 쪽이 `enabled`로 GPU가 있는 클러스터에서만 묻는다(없는 클러스터는 요청이 늘지 않게).
export { GPU_POOLS_KEY, GPUS_KEY, useGpuPools, useGpus as useGpuRows } from "@/gpu/api";
export { NODE_GROUPS_KEY, useNodeGroups } from "@/nodeGroups/api";
