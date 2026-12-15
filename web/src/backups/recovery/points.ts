// 깨끗한 복구 지점 찾기와 복구 시험(계획 108)의 질의·순수 도움 함수. 시험 목록은 watch 사건이 오면 다시 읽는다(`LiveProvider`의
// `VIEW_KINDS` — `["recovery-checks"]`).
import { type QueryClient, useQuery } from "@tanstack/react-query";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import type { Backup } from "@/api/types";
import type { StatusTone } from "@/components/StatusChip";

type Schemas = components["schemas"];
export type RecoveryPoints = Schemas["RecoveryPoints"];
export type RecoveryPoint = Schemas["RecoveryPoint"];
export type PointVerdict = Schemas["PointVerdict"];
export type PointConfidence = Schemas["PointConfidence"];
export type Cutoff = Schemas["Cutoff"];
export type RecoveryCheck = Schemas["Resource_RecoveryCheckSpec_RecoveryCheckStatus"];
export type CheckState = Schemas["RecoveryCheckState"];
export type CheckAttempt = Schemas["CheckAttempt"];
export type AttemptPhase = Schemas["AttemptPhase"];
export type CheckWait = Schemas["CheckWait"];
export type CreateRecoveryCheck = Schemas["CreateRecoveryCheck"];
export type BootCheck = Schemas["BootCheck"];

export const CHECKS_KEY = ["recovery-checks"] as const;
const POINTS_KEY = ["recovery-points"] as const;

/** 한 시험의 후보 수 기본값·한도(서버 `DEFAULT_CANDIDATES`·`MAX_CANDIDATES`) */
export const DEFAULT_CANDIDATES = 3;
export const MAX_CANDIDATES = 5;
/** 기다림 한도의 기본값과 범위(초, 서버 `DEFAULT_TIMEOUT_SECS`·`MIN_TIMEOUT_SECS`·`MAX_TIMEOUT_SECS`) */
export const DEFAULT_TIMEOUT_SECS = 900;
export const MIN_TIMEOUT_SECS = 60;
export const MAX_TIMEOUT_SECS = 3600;

/** 판정 배지의 색 */
export const VERDICT_TONE: Record<PointVerdict, StatusTone> = {
  clean: "success",
  dismissed: "success",
  "after-suspicion": "warning",
  suspicious: "danger",
  "verify-failed": "danger",
  "boot-failed": "danger",
  "broken-chain": "danger",
};

/** 시험 상태 칩의 색 */
export const CHECK_TONE: Record<CheckState, StatusTone> = {
  pending: "info",
  running: "info",
  passed: "success",
  failed: "danger",
  kept: "warning",
  promoted: "success",
  cancelled: "neutral",
};

/** 아직 도는 시험(취소할 수 있다) */
export function isActive(state: CheckState): boolean {
  return state === "pending" || state === "running";
}

/** 끝난 시험(지울 수 있다 — 서버 `is_finished`) */
export function isFinished(state: CheckState): boolean {
  return state === "passed" || state === "failed" || state === "promoted" || state === "cancelled";
}

/** 시도의 단계 막대: 차례대로 지나는 단계(`passed`·`failed`는 기다림의 결과 자리) */
export const STEPS = [
  "networks",
  "restoring",
  "starting",
  "waiting",
  "result",
  "cleaning",
] as const;
export type Step = (typeof STEPS)[number];

/** 단계 막대에서 시도의 단계 자리 */
export function stepOf(phase: AttemptPhase): number {
  switch (phase) {
    case "networks":
      return 0;
    case "restoring":
      return 1;
    case "starting":
      return 2;
    case "waiting":
      return 3;
    case "passed":
    case "failed":
      return 4;
    case "cleaning":
    case "cleaned":
      return 5;
  }
}

/** 부팅 검증 후보가 될 수 있는 판정(서버 `recommended`와 같은 판단) */
export function eligible(point: RecoveryPoint): boolean {
  return point.verdict === "clean" || point.verdict === "dismissed";
}

/** "후보 차례로 검증"이 보낼 백업: 쓸 수 있는 지점을 새것부터 `n`개(권하는 지점이 첫째) */
export function candidates(points: readonly RecoveryPoint[], n = DEFAULT_CANDIDATES) {
  return points.filter(eligible).slice(0, n);
}

/**
 * 목록(새것부터) 안에서 "여기부터 의심 뒤" 띠를 둘 자리: 자르기 시각보다 먼저 만든 첫 지점의 차례(그 앞에 띠). 자르기가
 * 없으면 -1, 모두 뒤면 목록 길이(맨 끝).
 */
export function cutoffIndex(points: readonly RecoveryPoint[], cutoff: Cutoff | undefined): number {
  if (!cutoff) {
    return -1;
  }
  const at = points.findIndex((p) => p.created_at < cutoff.at);
  return at === -1 ? points.length : at;
}

/** 날짜·시각 칸(`datetime-local`, 이 브라우저의 시간대) → 유닉스 초. 비었거나 틀리면 undefined */
export function beforeSecs(local: string): number | undefined {
  if (local === "") {
    return undefined;
  }
  const ms = new Date(local).getTime();
  return Number.isNaN(ms) ? undefined : Math.floor(ms / 1000);
}

/** 백업 VM이 쓰는 네트워크(복구 시험의 격리 네트워크 맵 원본 — 후보 모두, 처음 나온 차례) */
export function sourceNetworks(backups: readonly Backup[]): string[] {
  return [
    ...new Set(backups.flatMap((b) => (b.spec.vm_spec.nics ?? []).map((n) => n.network))),
  ].filter((n) => n !== "user");
}

/** VM의 복구 지점(`vm`은 이름이나 id, `before`는 유닉스 초) */
export function useRecoveryPoints(vm: string | undefined, before: number | undefined) {
  const api = useApi();
  return useQuery({
    queryKey: [...POINTS_KEY, vm ?? "", before ?? null],
    queryFn: () =>
      call(
        api.GET("/backups/recovery-points", {
          params: { query: { vm: vm!, ...(before !== undefined && { before }) } },
        }),
      ),
    enabled: !!vm,
    retry: false,
  });
}

/** 복구 시험 목록(서버가 새것부터 준다, 루트 `system.read`) */
export function useRecoveryChecks(enabled = true) {
  const api = useApi();
  return useQuery({
    queryKey: CHECKS_KEY,
    queryFn: () => call(api.GET("/recovery-checks")),
    select: (list) => list.items,
    enabled,
  });
}

/** 바꾼 뒤 목록을 다시 읽는다(사건이 오기 전에도 화면이 바뀌게). */
export function refreshChecks(queryClient: QueryClient) {
  return queryClient.invalidateQueries({ queryKey: CHECKS_KEY });
}

/** 시험 탭의 그 시험 서랍 주소 */
export function checkHref(id: string): string {
  return `/backups?tab=checks&open=${encodeURIComponent(id)}`;
}

/** 걸린 시간(초) — 끝나지 않았으면 지금까지 */
export function elapsedSecs(check: RecoveryCheck, now: number): number | undefined {
  const start = check.status.started_at;
  if (start === undefined) {
    return undefined;
  }
  return Math.max(0, (check.status.finished_at ?? now) - start);
}

/** 넘기기(promote)의 원본 네트워크: 거품이 맡은 원본과 사람이 고른 격리 네트워크의 원본 */
export function promoteSources(check: RecoveryCheck): string[] {
  return [
    ...new Set([
      ...Object.keys(check.status.bubbles ?? {}),
      ...Object.keys(check.spec.networks ?? {}),
    ]),
  ].sort();
}
