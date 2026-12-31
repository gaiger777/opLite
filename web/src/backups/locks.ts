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

const INCIDENT = "last clean backup before ransomware incident ";

/** 자동 잠금을 부른 랜섬웨어 인시던트의 VM(계획 203, `last clean backup before ransomware incident <VM>-<시각>`) */
export function autoIncident(reason: string | undefined): string | undefined {
  return reason?.startsWith(INCIDENT)
    ? reason.slice(INCIDENT.length).replace(/-\d+$/, "")
    : undefined;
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
        order(b) < 0,
    )
    .sort((a, b) => (b.status.created_at ?? 0) - (a.status.created_at ?? 0) || cmp(b.id, a.id))[0];

  /** 서버 `earlier_clean`처럼 (만든 시각, id) 차례 — 같은 초에 만든 백업은 id(UUIDv7, 만든 차례)로 가른다(리뷰 1 웹 작음 6). */
  function order(b: Backup): number {
    return (b.status.created_at ?? 0) - before || cmp(b.id, backup.id);
  }
}

const cmp = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

/** 손 잠금 입력: 지금부터 날 수 또는 날짜(이 브라우저 시간대의 그날 끝 — 그날 하루가 다 잠긴다) */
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
    // 화면의 다른 시각처럼 이 브라우저의 시간대(리뷰 1 웹 작음 1 — 예전에는 UTC 날의 끝이라 한국에서는 다음 날 08:59였다)
    until = new Date(+m[1]!, +m[2]! - 1, +m[3]!, 23, 59, 59).getTime() / 1000;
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

/** 유닉스 초를 `<input type=date>` 값(이 브라우저 시간대의 날)으로 */
export function dateInput(seconds: number): string {
  const d = new Date(seconds * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

/** 1년(365일)을 넘는 날 수의 대강의 햇수(소수 한 자리). 1년 아래면 undefined — 365와 3650을 헷갈리지 않게 함께 보인다. */
export function aboutYears(days: number): number | undefined {
  return days >= 365 ? Math.round((days / 365) * 10) / 10 : undefined;
}

/** 정책을 거는 대상: 백업 풀(그 풀의 풀 백업만 — 풀 안 저장소의 백업은 저장소 정책을 따른다) 또는 저장소 */
export type PolicyTarget = { kind: "pool" | "store"; name: string };

/**
 * 대상 정책을 `days`일로 켜거나 늘리면 지금 곧바로 잠기는 `ready` 백업 수와 가장 늦게 끝나는 시각(계획 78 리뷰 1 웹 중요 1).
 * 정책 잠금은 만든 시각(받은 사본 — `origin`이 있음 — 은 받은 시각이 더 늦으면 그때, 서버 `effective_lock`과 같다)부터 센다.
 */
export function policyImpact(
  backups: readonly Backup[],
  target: PolicyTarget,
  days: number,
  now: number,
): { count: number; latest?: number } {
  let count = 0;
  let latest: number | undefined;
  for (const b of backups) {
    const inTarget =
      target.kind === "store"
        ? b.spec.store === target.name
        : b.spec.store == null && b.spec.pool === target.name;
    if (!inTarget || b.status.phase !== "ready" || b.status.created_at == null) {
      continue;
    }
    const start =
      b.spec.origin == null
        ? b.status.created_at
        : Math.max(b.status.created_at, b.status.received_at ?? 0);
    const until = start + days * DAY;
    if (until > now) {
      count += 1;
      latest = Math.max(latest ?? 0, until);
    }
  }
  return { count, latest };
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
