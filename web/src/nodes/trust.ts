// 호스트 신뢰(계획 105 §5): 노드 TPM quote를 리더가 승인한 PCR과 견준 판정. 노드 개요 카드·노드 목록 칩·설정 카드가 함께 쓴다.
import { useQuery } from "@tanstack/react-query";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";
import type { StatusTone } from "@/components/StatusChip";
import { clusterHas } from "@/storage/san";

type Schemas = components["schemas"];
export type TrustVerdict = Schemas["TrustVerdict"];
export type TrustView = Schemas["NodeTrustView"];
export type HostTrustMode = Schemas["HostTrustMode"];

/** 서버 `node::HOST_TRUST` — 위트니스 아닌 모든 노드가 알 때만 모드를 켤 수 있다(409 `feature_unavailable`) */
export const HOST_TRUST_FEATURE = "host-trust";

/** 서버 `node::EXEC_WATCH` — 위트니스까지 모든 노드가 알 때만 실행 파일 감시를 켤 수 있다 */
export const EXEC_WATCH_FEATURE = "exec-watch";

/** 노드 개요의 실행 파일 감시 구획(진단이 `#exec-watch`로 연다) */
export const EXEC_WATCH_ID = "exec-watch";

/** 서버 기본 PCR(펌웨어·부트 로더·Secure Boot 정책) */
export const DEFAULT_PCRS = [0, 1, 2, 3, 4, 5, 6, 7];

export const TRUST_LIST_KEY = ["node-trust"] as const;
export const trustKey = (node: string) => ["node-trust", node] as const;

export const VERDICT_TONE: Record<TrustVerdict, StatusTone> = {
  trusted: "success",
  untrusted: "danger",
  unapproved: "warning",
  unavailable: "neutral",
  unknown: "neutral",
};

/** 서버처럼 위트니스는 빼고 본다(`require_feature`가 위트니스를 건너뜀) */
export function trustCapable(nodes: readonly Node[] | null | undefined): boolean {
  return clusterHas(
    nodes?.filter((n) => !n.spec.witness),
    HOST_TRUST_FEATURE,
  );
}

/** 노드 하나의 신뢰 뷰(`GET /nodes/{key}/trust`). 판정은 리더가 10분마다 갱신하므로 1분마다 다시 읽는다. */
export function useNodeTrust(node: Node, enabled: boolean) {
  return useQuery({
    queryKey: trustKey(node.id),
    queryFn: () => call(api.GET("/nodes/{key}/trust", { params: { path: { key: node.id } } })),
    refetchInterval: 60_000,
    enabled,
  });
}

/** 모든 노드의 신뢰 뷰(`GET /node-trust`) — 노드 목록 칩 열 */
export function useNodeTrustList(enabled: boolean) {
  return useQuery({
    queryKey: TRUST_LIST_KEY,
    queryFn: () => call(api.GET("/node-trust")),
    refetchInterval: 60_000,
    enabled,
  });
}

/** "0, 1, 2 4" → 번호들(숫자가 아닌 조각이 있으면 null) */
export function parsePcrs(text: string): number[] | null {
  const parts = text.split(/[\s,]+/).filter((p) => p !== "");
  if (parts.some((p) => !/^\d{1,2}$/.test(p))) {
    return null;
  }
  return parts.map(Number);
}

/** PCR 목록 검사(서버 `check_pcrs`와 같은 규칙): 오류 번역 키, 맞으면 null */
export function pcrsError(pcrs: readonly number[] | null): string | null {
  if (pcrs === null) return "settingsUi.hostTrust.errors.number";
  if (pcrs.length === 0) return "settingsUi.hostTrust.errors.empty";
  if (pcrs.some((p) => p > 23)) return "settingsUi.hostTrust.errors.range";
  if (new Set(pcrs).size !== pcrs.length) return "settingsUi.hostTrust.errors.duplicate";
  return null;
}

/** 긴 hex(지문·PCR 값)의 앞·뒤 몇 자 */
export function shortHex(hex: string, keep = 8): string {
  return hex.length <= keep * 2 + 1 ? hex : `${hex.slice(0, keep)}…${hex.slice(-keep)}`;
}
