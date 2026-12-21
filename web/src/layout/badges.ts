// 사이드바 항목 옆 숫자(계획 77-3). 머리줄 종이 이미 받는 Task 목록과 경보(30초)에서 센다 — 새 요청이 없다.
import { useSyncExternalStore } from "react";

import { type AlertView, useAlerts } from "@/alerts/alerts";
import { useList } from "@/api/live";
import type { Task } from "@/api/types";
import type { NavItem } from "@/layout/nav";
import { isRinging } from "@/tasks/center";
import { alertNoticeId } from "@/tasks/unread";

/** 실패를 세는 기간. 오래된 실패가 숫자를 영영 붙잡지 않게 한다. */
export const FAILED_WINDOW_MS = 24 * 60 * 60 * 1000;

/**
 * 최근(`FAILED_WINDOW_MS` 안에 끝난) 실패한 Task 중 `seenAt` 뒤에 끝난 것의 수. 끝 시각이 없는 옛 노드의 Task는 세지 않는다.
 * 활동 화면을 열면 그때까지의 실패는 본 것으로 친다(사용자 2026-12-21 — 숫자가 해결할 일처럼 보이는데 없앨 길이 없었다).
 */
export function recentFailures(tasks: readonly Task[], now: number, seenAt = 0): number {
  return tasks.filter(
    (task) =>
      task.status.state === "failed" &&
      task.status.finished_at !== undefined &&
      task.status.finished_at > seenAt &&
      now - task.status.finished_at < FAILED_WINDOW_MS,
  ).length;
}

/** 본 실패의 마지막 끝 시각(이 브라우저에 둔다 — 화면 표시일 뿐 권한·기록과 무관). */
const SEEN_KEY = "orbivisor.failedTasksSeenAt";
/**
 * 본 경보의 열쇠들(종과 같은 `alertNoticeId`). 시각이 아니라 id다: 경보의 `since`는 조건이 참이 된 때라 대기(`for`) 뒤에
 * 울리는 경보는 울릴 때 이미 옛 시각이다(tasks/unread.ts).
 */
const ALERTS_SEEN_KEY = "orbivisor.alertsSeen";
const seenListeners = new Set<() => void>();
let seenAt = readSeen();
let alertsSeen = readAlertsSeen();

function readSeen(): number {
  try {
    const v = Number(localStorage.getItem(SEEN_KEY));
    return Number.isFinite(v) ? v : 0;
  } catch {
    return 0;
  }
}

function readAlertsSeen(): string {
  try {
    return localStorage.getItem(ALERTS_SEEN_KEY) ?? "[]";
  } catch {
    return "[]";
  }
}

function parseIds(raw: string): string[] {
  try {
    const v: unknown = JSON.parse(raw);
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

/** 이 Task들 중 실패한 것을 모두 본 것으로 둔다(활동 화면이 부른다). */
export function markFailuresSeen(tasks: readonly Task[]): void {
  const latest = Math.max(
    0,
    ...tasks.flatMap((task) =>
      task.status.state === "failed" && task.status.finished_at !== undefined
        ? [task.status.finished_at]
        : [],
    ),
  );
  if (latest <= seenAt) {
    return;
  }
  seenAt = latest;
  try {
    localStorage.setItem(SEEN_KEY, String(latest));
  } catch {
    // 저장 못 하면 이 탭에서만 기억한다
  }
  seenListeners.forEach((notify) => notify());
}

/**
 * 울리는 경보 중 아직 보지 않은 것의 수. 경보 화면을 열면 그때 울리는 경보는 본 것으로 친다(사용자 2026-12-21 — 화면에
 * 들어가도 점이 꺼지지 않았다). 새로 울리면 다시 켜진다.
 */
export function unseenAlerts(alerts: readonly AlertView[], seen: readonly string[] = []): number {
  return alerts.filter((alert) => isRinging(alert) && !seen.includes(alertNoticeId(alert))).length;
}

/** 지금 울리는 경보를 모두 본 것으로 둔다(경보 화면이 부른다). 끝난 경보의 열쇠는 버린다 — 목록이 자라지 않게. */
export function markAlertsSeen(alerts: readonly AlertView[]): void {
  const next = JSON.stringify(alerts.filter(isRinging).map(alertNoticeId).sort());
  if (next === alertsSeen) {
    return;
  }
  alertsSeen = next;
  try {
    localStorage.setItem(ALERTS_SEEN_KEY, next);
  } catch {
    // 저장 못 하면 이 탭에서만 기억한다
  }
  seenListeners.forEach((notify) => notify());
}

function subscribeSeen(notify: () => void): () => void {
  seenListeners.add(notify);
  return () => seenListeners.delete(notify);
}

export type Badges = Record<NonNullable<NavItem["badge"]>, number>;

export function useNavBadges(): Badges {
  const tasks = useList("task");
  const alerts = useAlerts();
  const folders = useList("folder");
  const seenTasks = useSyncExternalStore(subscribeSeen, () => seenAt);
  const seenAlerts = useSyncExternalStore(subscribeSeen, () => alertsSeen);
  return {
    alerts: unseenAlerts(alerts.data?.alerts ?? [], parseIds(seenAlerts)),
    // 지금 시각 대신 목록을 마지막으로 받은 시각으로 잰다(그리기는 순수해야 한다 — 목록은 실시간으로 바뀐다).
    failedTasks: recentFailures(tasks.data ?? [], tasks.dataUpdatedAt, seenTasks),
    // 볼 수 있는 폴더 수(계획 83 — 폴더 목록은 실시간으로 이미 받는다)
    folders: folders.data?.length ?? 0,
  };
}
