import { useMemo } from "react";

import { useList } from "@/api/live";
import { useNavUser } from "@/auth/usePermissions";
import type { Gate } from "@/layout/nav";

/**
 * 메뉴(사이드바·팔레트)의 권한 + 기능(`NavItem.feature`): 그 기능을 모르는 노드가 있으면 그 항목을 감춘다 — 서버도 모든 노드가
 * 알 때만 끝점을 연다(사용량 `metering`). 노드를 읽을 수 없는 사용자(폴더 사용자)·노드를 읽지 못했으면 감추지 않는다(화면이
 * 빈 상태로 알린다). 노드를 읽는 중에는 감춘다(보였다 사라지지 않게).
 */
export function useMenuGate(): Gate {
  const { gate } = useNavUser();
  const readable = gate.reads("node");
  const nodes = useList("node");
  const { data, isError } = nodes;
  return useMemo(
    () => ({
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
    }),
    [gate, readable, data, isError],
  );
}
