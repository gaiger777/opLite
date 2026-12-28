// VM 하드웨어 탭의 미러링 표시(계획 183): 지금 복사되는 NIC 순번 → 미러링 이름들. 미러링 화면 조각과 따로 둔다.
import { useQuery } from "@tanstack/react-query";

import { call, useApi } from "@/api/client";
import { useClusterFeature } from "@/flows/feature";

/** 서버 `node::PORT_MIRROR` */
export const PORT_MIRROR_FEATURE = "port-mirror";

export function useVmMirrors(vm: { id: string }): ReadonlyMap<number, string> {
  const api = useApi();
  const known = useClusterFeature(PORT_MIRROR_FEATURE) === "yes";
  const list = useQuery({
    queryKey: ["vm-port-mirrors", vm.id],
    queryFn: () => call(api.GET("/vms/{key}/port-mirrors", { params: { path: { key: vm.id } } })),
    enabled: known,
  });
  const out = new Map<number, string>();
  for (const { nic, mirror } of list.data ?? []) {
    out.set(nic, out.has(nic) ? `${out.get(nic)}, ${mirror}` : mirror);
  }
  return out;
}
