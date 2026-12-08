// 노드 그룹(계획 94-8a — 설계 §8) 질의. 늦게 받는 조각(노드 그룹·GPU 화면)에서만 부른다.
import { useQuery } from "@tanstack/react-query";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type NodeGroup = Schemas["Resource_NodeGroupSpec_NodeGroupStatus"];
export type NodeGroupSpec = Schemas["NodeGroupSpec"];
export type Reserve = Schemas["Reserve"];

export const NODE_GROUPS_KEY = ["node-groups"] as const;

/** 노드 그룹 목록 */
export function useNodeGroups(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: NODE_GROUPS_KEY,
    queryFn: () => call(api.GET("/node-groups")).then((list) => list.items),
    enabled,
  });
}
