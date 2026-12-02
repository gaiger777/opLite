// VM의 주소 한 가지 셈(계획 85-2 리뷰 1): 상세 머리의 사실 줄, 목록의 주소 열, 미리 보기 서랍이 같은 값을 보인다.
import { useQueryClient } from "@tanstack/react-query";
import { useCallback } from "react";

import type { Vm } from "@/api/types";
import { type GuestInfoResponse, guestAddresses, guestKey } from "@/vms/guest";

/**
 * cloud-init 고정 주소 + SDN NIC의 IPAM 주소 + 게스트 에이전트가 알린 주소(`guest`). 프리픽스(`/24`)는 떼고 같은 주소는 한 번만.
 */
export function vmAddresses(vm: Vm, guest: readonly string[] = []): string[] {
  const statics = (vm.spec.cloud_init?.networks ?? []).flatMap((net) =>
    [net.ipv4, net.ipv6].flatMap((c) => (c?.mode === "static" ? [c.address] : [])),
  );
  const ipam = (vm.spec.nics ?? []).flatMap((nic) => nic.ips ?? []);
  return [...new Set([...statics, ...ipam, ...guest].map((a) => a.split("/")[0] ?? a))];
}

/**
 * VM → 주소. 게스트 에이전트가 알린 주소는 **이미 읽은 것만**(VM 상세의 게스트 탭·팔레트가 읽어 둔 캐시) 쓴다 — 줄마다 묻지
 * 않는다. 지금 노드·상태의 키 하나만 읽는다(꺼지거나 옮겨진 뒤 남은 옛 키의 주소를 보이지 않게). 캐시를 구독하지 않으므로 막 읽은
 * 주소는 화면이 다시 그려질 때 보인다 — 일부러 그렇다.
 */
export function useVmAddresses(): (vm: Vm) => string[] {
  const queryClient = useQueryClient();
  return useCallback(
    (vm: Vm) => {
      const info =
        vm.status.phase === "running"
          ? queryClient.getQueryData<GuestInfoResponse>(guestKey(vm))?.info
          : undefined;
      return vmAddresses(vm, info ? guestAddresses(info) : []);
    },
    [queryClient],
  );
}
