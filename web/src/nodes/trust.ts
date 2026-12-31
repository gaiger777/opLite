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

/** 신뢰 기반 배치(계획 205)를 아는 노드의 기능 이름 */
export const TRUST_PLACEMENT = "trust-placement";
export type HostTrustMode = Schemas["HostTrustMode"];

/** 서버 `node::HOST_TRUST` — 위트니스 아닌 모든 노드가 알 때만 모드를 켤 수 있다(409 `feature_unavailable`) */
export const HOST_TRUST_FEATURE = "host-trust";

/** 서버 `node::EXEC_WATCH` — 위트니스까지 모든 노드가 알 때만 실행 파일 감시를 켤 수 있다 */
export const EXEC_WATCH_FEATURE = "exec-watch";

/** 노드 보안 탭의 실행 파일 감시 구획 */
export const EXEC_WATCH_ID = "exec-watch";
/** 노드 화면의 주소 뒤에 붙이면 그 구획이 열린다 */
export const EXEC_WATCH_LINK = `?tab=security#${EXEC_WATCH_ID}`;

export type ExecWatch = Schemas["NodeExecWatch"];
export type UnknownFile = Schemas["UnknownFile"];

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

/** 실행 파일 감시: 켜져 있지 않으면 없다. 서버의 뷰에는 노드가 알리지 않았지만 리더가 실행 기록에서 찾은 파일도 있다. */
export function useExecWatch(node: Node): ExecWatch | undefined {
  const knows = !node.spec.witness && (node.status.features ?? []).includes(EXEC_WATCH_FEATURE);
  const trust = useNodeTrust(node, knows);
  const watch = trust.data?.exec_watch ?? node.status.exec_watch;
  return watch && (watch.state !== "off" || trust.data?.exec_log) ? watch : undefined;
}

export interface FileGroup {
  folder: string;
  /** 그 폴더의 모르는 파일 모두(`files`는 노드가 실어 보낸 일부) */
  count: number;
  files: UnknownFile[];
}

/**
 * 모르는 파일을 노드가 알린 폴더로 묶는다(경로가 가장 길게 맞는 폴더). `done`(방금 승인한 것)은 뺀다. 폴더를 알리지 않는 옛 노드는 모두
 * `/` 하나다.
 */
export function fileGroups(watch: ExecWatch, done: ReadonlySet<string>): FileGroup[] {
  const groups = new Map<string, FileGroup>(
    (watch.folders ?? []).map((f) => [f.path, { folder: f.path, count: f.count, files: [] }]),
  );
  const longest = [...groups.keys()].sort((a, b) => b.length - a.length);
  const listed = watch.unknown ?? [];
  if (longest.length === 0) {
    groups.set("/", { folder: "/", count: watch.unknown_total, files: [] });
  }
  for (const f of listed) {
    const folder = longest.find((p) => p !== "/" && f.path.startsWith(`${p}/`)) ?? "/";
    let group = groups.get(folder);
    if (!group) {
      groups.set(folder, (group = { folder, count: 0, files: [] }));
    }
    if (done.has(f.sha256)) group.count -= 1;
    else group.files.push(f);
  }
  // 리더만 아는 파일은 노드가 센 수에 없다
  return [...groups.values()]
    .map((g) => ({ ...g, count: Math.max(g.count, g.files.length) }))
    .filter((g) => g.count > 0);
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
