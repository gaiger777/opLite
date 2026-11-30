// 백업 잠금·의심 판정(계획 78)의 순수 도움 함수. 잠금은 서버가 셈해 백업 뷰 `status.lock`에 넣는다(대상 정책·손·자동 잠금 가운데
// 늦은 것) — 끝난 잠금도 돌려주므로 지금 잠겼는지는 여기서 본다.
import type { Backup } from "@/api/types";

export const DAY = 86_400;
/** 잠금·정책 날 수의 한도(서버 `MAX_LOCK_DAYS`) */
export const MAX_LOCK_DAYS = 3650;

export type BackupLock = NonNullable<Backup["status"]["lock"]>;
export type Suspicion = NonNullable<Backup["status"]["suspicion"]>;

/** 지금(유닉스 초) 걸려 있는 잠금. 없거나 끝났으면 undefined */
export function activeLock(backup: Backup, now: number): BackupLock | undefined {
  const lock = backup.status.lock;
  return lock && lock.until > now ? lock : undefined;
}

/** 정책 잠금의 날 수(`until − created_at`, 정책이 그 날 수로 셈한다). 만든 시각을 모르면 undefined */
export function policyDays(backup: Backup, lock: BackupLock): number | undefined {
  const created = backup.status.created_at;
  return created == null ? undefined : Math.round((lock.until - created) / DAY);
}

const MANUAL = "manual by ";
const AUTO = "last clean backup before suspicious ";

/** 손 잠금을 건 사용자(`manual by <user>`) */
export function manualUser(reason: string | undefined): string | undefined {
  return reason?.startsWith(MANUAL) ? reason.slice(MANUAL.length) : undefined;
}

/** 자동 잠금을 부른 의심 백업 이름(`last clean backup before suspicious <backup>`) */
export function autoSuspect(reason: string | undefined): string | undefined {
  return reason?.startsWith(AUTO) ? reason.slice(AUTO.length) : undefined;
}

/** 오탐 표시가 없는 의심 판정 */
export function isSuspicious(backup: Backup): boolean {
  const s = backup.status.suspicion;
  return s !== undefined && s.dismissed_at === undefined;
}

/**
 * 의심 백업의 VM·저장소에서 그보다 먼저 만든 마지막 깨끗한(의심이 아니거나 오탐 표시한) `ready` 백업 — 서버가 자동으로
 * 잠그는 그 백업이다. 없으면 undefined
 */
export function lastCleanBackup(backup: Backup, all: readonly Backup[]): Backup | undefined {
  const before = backup.status.created_at ?? Number.POSITIVE_INFINITY;
  return all
    .filter(
      (b) =>
        b.id !== backup.id &&
        b.spec.vm === backup.spec.vm &&
        (b.spec.store ?? null) === (backup.spec.store ?? null) &&
        (b.spec.store != null || b.spec.pool === backup.spec.pool) &&
        b.status.phase === "ready" &&
        !isSuspicious(b) &&
        (b.status.created_at ?? 0) < before,
    )
    .sort((a, b) => (b.status.created_at ?? 0) - (a.status.created_at ?? 0))[0];
}

/** 손 잠금 입력: 지금부터 날 수 또는 날짜(UTC 날의 끝 — 그날 하루가 다 잠긴다) */
export type LockInput = { mode: "days"; days: string } | { mode: "date"; date: string };

/**
 * 입력을 잠금 끝 시각으로. 틀리면 오류 번역 키. 늘리기만 된다: 지금 잠금(정책 포함)보다 뒤여야 하고 지금부터 3650일
 * 안이어야 한다(서버 `extend`와 같다).
 */
export function lockUntil(
  input: LockInput,
  current: number | undefined,
  now: number,
): { until: number } | { error: string } {
  let until: number;
  if (input.mode === "days") {
    const text = input.days.trim();
    if (!/^\d+$/.test(text) || Number(text) < 1 || Number(text) > MAX_LOCK_DAYS) {
      return { error: "backups.lock.errors.days" };
    }
    until = now + Number(text) * DAY;
  } else {
    const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(input.date);
    if (!m) {
      return { error: "backups.lock.errors.date" };
    }
    until = Date.UTC(+m[1]!, +m[2]! - 1, +m[3]!, 23, 59, 59) / 1000;
    if (until <= now) {
      return { error: "backups.lock.errors.past" };
    }
    if (until > now + MAX_LOCK_DAYS * DAY) {
      return { error: "backups.lock.errors.tooFar" };
    }
  }
  if (current !== undefined && until <= current) {
    return { error: "backups.lock.errors.shorter" };
  }
  return { until };
}

/** 날 수 입력이 지금 잠금보다 길어지려면 고를 가장 작은 날 수 */
export function minLockDays(current: number | undefined, now: number): number {
  return current === undefined || current <= now ? 1 : Math.floor((current - now) / DAY) + 1;
}

/** 유닉스 초를 `<input type=date>` 값(UTC 날)으로 */
export function dateInput(seconds: number): string {
  return new Date(seconds * 1000).toISOString().slice(0, 10);
}

/**
 * 대상 정책 날 수(저장소 `immutability.days`·풀 `backup_lock_days`) 입력. 빈 칸은 끔이고 지금 값이 있으면 끌 수 없다.
 * 줄이기·끄기는 서버가 409 `lock_policy_decrease`로 막으므로 먼저 막는다. 맞으면 null, 틀리면 오류 번역 키
 */
export function policyDaysError(text: string, current: number | undefined): string | null {
  const value = text.trim();
  if (value === "") {
    return current === undefined ? null : "backups.policy.errors.off";
  }
  if (!/^\d+$/.test(value) || Number(value) < 1 || Number(value) > MAX_LOCK_DAYS) {
    return "backups.policy.errors.range";
  }
  return current !== undefined && Number(value) < current ? "backups.policy.errors.shorter" : null;
}

/** 0~1 비율을 퍼센트 글로(작은 값은 소수 한 자리) */
export function percent(value: number): string {
  const p = value * 100;
  return `${p >= 10 || p === 0 ? Math.round(p) : +p.toFixed(1)}%`;
}
