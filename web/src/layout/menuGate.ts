import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";

import { useApiScope } from "@/api/client";
import { fetchList, type List, listKey, useList, useSettings } from "@/api/live";
import type { Vm } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import { useNavUser } from "@/auth/usePermissions";
import { hasGpus } from "@/gpu/use/gate";
import type { Gate } from "@/layout/nav";

/** VM들이 단 레이블 키(메뉴 문 `NavItem.vmLabel`) */
function labelKeys(list: List<Vm>): string {
  const keys = new Set<string>();
  for (const vm of list.items) {
    for (const key of Object.keys(vm.labels ?? {})) {
      keys.add(key);
    }
  }
  // 글 하나로 돌려 VM 사건마다가 아니라 키 모음이 바뀔 때만 메뉴를 다시 그린다
  return [...keys].sort().join("\n");
}

/**
 * 메뉴(사이드바·팔레트)의 권한 + 기능(`NavItem.feature`): 그 기능을 모르는 노드가 있으면 그 항목을 감춘다 — 서버도 모든 노드가
 * 알 때만 끝점을 연다(사용량 `metering`). 노드를 읽을 수 없는 사용자(폴더 사용자)·노드를 읽지 못했으면 감추지 않는다(화면이
 * 빈 상태로 알린다). 노드를 읽는 중에는 감춘다(보였다 사라지지 않게).
 * 레이블(`NavItem.vmLabel` — 쿠버네티스, 계획 88-10): 그 키를 단 VM이 있을 때만 보인다. VM 목록은 `LiveProvider`가 이미 받은
 * 캐시를 같이 쓴다(첫 화면에 질의를 더하지 않음). 읽는 중·읽지 못함·VM을 읽을 수 없으면 감춘다.
 * 역할별 메뉴(설정 `hidden_menus`): 관리자가 내 전역 역할에서 숨긴 항목을 감춘다. 이 클러스터의 화면에서만 — 원격 화면의 설정은 그
 * 클러스터의 것이다.
 */
export function useMenuGate(): Gate {
  const { gate } = useNavUser();
  const readable = gate.reads("node");
  const nodes = useList("node");
  const { data, isError } = nodes;
  const vmLabels = useQuery({
    queryKey: listKey("vm"),
    queryFn: () => fetchList("vm"),
    staleTime: Infinity,
    select: labelKeys,
    enabled: gate.reads("vm"),
  }).data;
  const { role } = usePrincipal();
  const remote = useApiScope() !== null;
  const menus = useSettings().data?.spec.hidden_menus;
  const hidden = remote || role === "none" ? undefined : menus?.[role];
  return useMemo(() => {
    const present = new Set(vmLabels ? vmLabels.split("\n") : []);
    return {
      has: gate.has.bind(gate),
      reads: gate.reads.bind(gate),
      anywhere: gate.anywhere.bind(gate),
      foldersAllowing: gate.foldersAllowing.bind(gate),
      lacks: (feature: string) => {
        if (!readable || isError) {
          return false;
        }
        if (!data) {
          return true;
        }
        return data.some((n) => !(n.status.features ?? []).includes(feature));
      },
      labelled: (key: string) => present.has(key),
      // 위임받은 노드(계획 101): 루트 `cluster.read`가 없는 사람에게 노드 화면은 보일 노드가 있을 때만
      seesNodes: () => (data?.length ?? 0) > 0,
      // 있는 것만 메뉴에(계획 110-4): 목록을 읽을 수 없거나 읽지 못했으면 감추지 않는다, 읽는 중에는 감춘다
      present: () => !readable || isError || (data !== undefined && hasGpus(data)),
      hides: (item: string) => hidden?.includes(item) ?? false,
    };
  }, [gate, readable, data, isError, vmLabels, hidden]);
}
