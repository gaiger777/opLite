// 예약 스냅샷의 일정: 폼 값(이 브라우저의 시간대)과 서버 값(UTC), 다음 실행
import type { TFunction } from "i18next";

import type { components } from "@/api/schema";
import type { Weekday } from "@/api/types";
import { shiftSchedule, WEEKDAYS } from "@/backups/jobs";

export type SnapshotSchedule = components["schemas"]["SnapshotSchedule"];

/** 서버 기능: 예약 스냅샷의 시각(`snapshot_schedule.time`) */
export const SNAPSHOT_TIME = "snapshot-time";

/** 서버의 `MAX_SCHEDULE_KEEP` */
const MAX_KEEP = 100;

/** 예약 스냅샷 입력. 끄더라도 보관 개수와 메모리는 남겨 두어 다시 켤 때 쓴다. */
export interface ScheduleRow {
  every: SnapshotSchedule["every"] | "off";
  keep: string;
  memory: boolean;
  /** 실행 시각 `HH:MM`(이 브라우저의 시간대). 비면 마지막 예약 스냅샷에서 주기가 지났을 때 */
  at?: string;
  /** 매주의 요일(이 브라우저의 시간대) */
  days?: Weekday[];
}

/** 시각을 정할 수 있는 주기인지 */
export const hasTime = (row: ScheduleRow) => row.every === "daily" || row.every === "weekly";

export function rowOf(schedule: SnapshotSchedule | null | undefined, offset: number): ScheduleRow {
  if (!schedule) {
    return { every: "off", keep: "7", memory: false };
  }
  const { every, keep, memory = false, time } = schedule;
  return {
    every,
    keep: String(keep),
    memory,
    ...(time && shiftSchedule(time.at, time.days ?? [], offset)),
  };
}

export function specOf(row: ScheduleRow, offset: number): SnapshotSchedule | null {
  if (row.every === "off") {
    return null;
  }
  const days = row.every === "weekly" ? (row.days ?? []) : [];
  return {
    every: row.every,
    keep: Number(row.keep),
    memory: row.memory,
    // 시각이 없으면 보내지 않는다(옛 클러스터는 이 칸을 모른다).
    ...(hasTime(row) && row.at && { time: shiftSchedule(row.at, days, -offset) }),
  };
}

/** 입력 오류(번역 키): `keep`, `days` */
export function scheduleErrors(row: ScheduleRow): Record<string, string> {
  const errors: Record<string, string> = {};
  const keep = Number(row.keep);
  if (row.every !== "off" && !(Number.isInteger(keep) && keep >= 1 && keep <= MAX_KEEP)) {
    errors.keep = "vmForm.errors.keep";
  }
  if (row.every === "weekly" && row.at && !row.days?.length) {
    errors.days = "vmForm.errors.scheduleDays";
  }
  return errors;
}

/** 주기와 시각(이 브라우저의 시간대): "매주 일·수 02:00" */
export function whenText(t: TFunction, { every, time }: SnapshotSchedule, offset: number): string {
  const { at, days } = time
    ? shiftSchedule(time.at, time.days ?? [], offset)
    : { at: "", days: [] };
  const names = days.map((d) => t(`backupJobs.day.${d}`)).join("·");
  return [t(`snapshots.every.${every}`), names, at].filter(Boolean).join(" ");
}

const DAY = 86_400;
const PERIOD = { hourly: 3600, daily: DAY, weekly: 7 * DAY } as const;

/** 다음 실행(유닉스 초). `last`는 마지막 예약 스냅샷을 만든 때다. 이미 때가 지났으면(곧 실행) null */
export function nextRun(
  schedule: SnapshotSchedule,
  last: number | null,
  now: number,
): number | null {
  const { time, every } = schedule;
  if (!time) {
    const next = last === null ? now : last + PERIOD[every];
    return next > now ? next : null;
  }
  const [h, m] = time.at.split(":").map(Number) as [number, number];
  const today = Math.floor(now / DAY);
  for (let day = today; ; day++) {
    const run = day * DAY + h * 3600 + m * 60;
    // 1970-01-01은 목요일이다.
    const weekday = WEEKDAYS[(day + 3) % 7]!;
    if (run > now && (!time.days?.length || time.days.includes(weekday))) {
      return run;
    }
  }
}
