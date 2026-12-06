// 백업 일정 작성기(만들기 개편 CX-6)의 순수 함수: 값 꼴은 지금 폼(`JobForm`)에 "자동" 표시만 더한 것, 똑똑한 기본값(여유 가장 큰
// 백업 풀·조용한 시각·권장 보존·`daily-<대상>` 이름), 비슷하게, 프리셋, 시각표 칠하기, 폼 검사 → 패널 문제. 요청은 지금 함수
// 그대로(`specOf`·`patchOf`) — 바이트 같음.
import type { BackupJob, Node, StoragePool, Vm, Weekday } from "@/api/types";
import { backupPools } from "@/backups/backups";
import {
  checkForm,
  emptyForm,
  formOf,
  type JobForm,
  KEEP_UNITS,
  parseLabels,
  shiftSchedule,
  WEEKDAYS,
} from "@/backups/jobs";
import type { BackupStore } from "@/backupStores/stores";
import type { Problem } from "@/composer/problems";
import { nameFrom, quietTime, roomiestPool, toName, uniqueName } from "@/composer/suggest";

export type KeepUnit = (typeof KEEP_UNITS)[number];
type Keep = Record<KeepUnit, string>;

/** 작성기의 값: 지금 폼 + 어느 칸을 작성기가 골랐는지 */
export interface JobValues extends JobForm {
  /** 이름이 "무엇"을 따라간다(사람이 고치면 거짓) */
  nameAuto: boolean;
  /** 대상(풀·저장소)이 여유 가장 큰 것으로 골라졌다 */
  targetAuto: boolean;
  /** 시각이 조용한 시각으로 골라졌다(이유 열쇠 — `composer.why.*`) */
  atWhy: string | null;
  /** 보존이 권장값이다 */
  keepAuto: boolean;
}

export interface JobWorld {
  jobs: readonly BackupJob[];
  pools: readonly StoragePool[];
  nodes: readonly Node[];
  /** 백업을 받는 저장소(준비됐고 읽기 전용이 아님) */
  stores: readonly BackupStore[];
  /** 모든 저장소(키 지문) */
  allStores: readonly BackupStore[];
  vms: readonly Vm[];
  /** 고칠 일정 */
  job: BackupJob | null;
  /** 이 브라우저 시간대(분) — 서랍을 연 때 하나로 */
  offset: number;
}

/** 권장 보존: 하루 하나씩 7일, 주 하나씩 4주(설계 §7 프리셋 "매일 밤, 7일·4주 보관") */
export const RECOMMENDED_KEEP: Keep = { last: "", daily: "7", weekly: "4", monthly: "" };

/** 보존 칩(얼마나 패널의 고르기) */
export const KEEP_CHOICES: readonly { id: string; keep: Keep }[] = [
  { id: "recommended", keep: RECOMMENDED_KEEP },
  { id: "last7", keep: { last: "7", daily: "", weekly: "", monthly: "" } },
  { id: "long", keep: { last: "", daily: "14", weekly: "8", monthly: "12" } },
  { id: "quarter", keep: { last: "", daily: "", weekly: "13", monthly: "" } },
  { id: "all", keep: { last: "", daily: "", weekly: "", monthly: "" } },
];

/** 같은 보존인지(빈 칸 = 0) */
export function sameKeep(a: Keep, b: Keep): boolean {
  return KEEP_UNITS.every((u) => Number(a[u].trim() || "0") === Number(b[u].trim() || "0"));
}

/** 다른 일정의 시각(이 브라우저 시간대) — 고치는 일정은 뺀다 */
export function otherTimes(w: Pick<JobWorld, "jobs" | "job" | "offset">) {
  return w.jobs
    .filter((j) => j.id !== w.job?.id)
    .map((j) => ({
      name: j.name,
      ...shiftSchedule(j.spec.schedule.at, j.spec.schedule.days ?? [], w.offset),
    }));
}

/** "무엇"에서 이름 꼬리: 모두 `all`, 이름이면 첫 VM, 레이블이면 첫 값 */
function targetWord(v: JobForm): string {
  if (v.target === "names") {
    return toName(v.names.split(",")[0]?.trim() ?? "") || "vms";
  }
  if (v.target === "labels") {
    const labels = parseLabels(v.labels);
    const first = labels && Object.entries(labels)[0];
    return (first && toName(first[1] || first[0])) || "labels";
  }
  return "all";
}

/** 이름이 자동이면 "무엇"을 따라 다시 짓는다 */
export function withAutoName(v: JobValues, w: Pick<JobWorld, "jobs">): JobValues {
  return v.nameAuto
    ? {
        ...v,
        name: nameFrom("backup-job", { taken: w.jobs.map((j) => j.name), target: targetWord(v) }),
      }
    : v;
}

/** 여유 가장 큰 백업 풀, 없으면 첫 저장소 */
export function bestTarget(w: Pick<JobWorld, "pools" | "nodes" | "stores">) {
  const pool = roomiestPool(backupPools(w.pools), [...w.nodes]);
  if (pool) {
    return { kind: "pool" as const, name: pool.value.name, why: pool.why };
  }
  const store = w.stores[0];
  return store ? { kind: "store" as const, name: store.name, why: "onlyOne" } : null;
}

/** 새 일정의 첫 값(설계 §6): 모든 VM, 여유 가장 큰 백업 풀, 매일 조용한 밤 시각, 7일·4주 보관, `daily-all` */
export function initialJob(w: JobWorld): JobValues {
  const target = bestTarget(w);
  const quiet = quietTime(otherTimes(w).map((x) => x.at));
  const base = emptyForm(
    target?.kind === "pool" ? target.name : "",
    target?.kind === "store" ? target.name : "",
  );
  return withAutoName(
    {
      ...base,
      at: quiet.value,
      keep: { ...RECOMMENDED_KEEP },
      nameAuto: true,
      targetAuto: target !== null,
      atWhy: quiet.why,
      keepAuto: true,
    },
    w,
  );
}

/** 고칠 일정의 값(자동 표시 없음) */
export function editJob(job: BackupJob, offset: number): JobValues {
  return {
    ...formOf(job, offset),
    nameAuto: false,
    targetAuto: false,
    atWhy: null,
    keepAuto: false,
  };
}

/** 비슷하게 만들기(설계 §7): 대상·일정·보존·복사를 베끼고 이름은 겹치지 않게, 켜 둠 */
export function jobFrom(job: BackupJob, w: JobWorld): JobValues {
  return {
    ...editJob(job, w.offset),
    name: uniqueName(
      job.name,
      w.jobs.map((j) => j.name),
    ),
    enabled: true,
  };
}

/** 머리 프리셋(설계 §7): 값만 채운다 */
export const PRESETS = [
  {
    id: "nightly",
    apply: (v: JobValues, w: JobWorld): JobValues => {
      const quiet = quietTime(otherTimes(w).map((x) => x.at));
      return {
        ...v,
        days: [],
        at: quiet.value,
        atWhy: quiet.why,
        keep: { ...RECOMMENDED_KEEP },
        keepAuto: true,
        fullEvery: "",
      };
    },
  },
  {
    id: "weekly",
    apply: (v: JobValues, w: JobWorld): JobValues => {
      const quiet = quietTime(otherTimes(w).map((x) => x.at));
      return {
        ...v,
        days: ["sun"],
        at: quiet.value,
        atWhy: quiet.why,
        keep: { last: "", daily: "", weekly: "13", monthly: "" },
        keepAuto: false,
        fullEvery: "",
      };
    },
  },
] as const;

// ---- 시각표(요일 × 시) ----

/** `HH:MM`의 시·분(아니면 null) */
export function hourMinute(at: string): [number, number] | null {
  const m = /^([01]\d|2[0-3]):([0-5]\d)$/.exec(at);
  return m ? [Number(m[1]), Number(m[2])] : null;
}

const two = (n: number) => String(n).padStart(2, "0");

/** 칸이 칠해졌는지: 그 시이고 요일이 들었거나(요일이 비면 매일) */
export function painted(v: Pick<JobForm, "at" | "days">, day: Weekday, hour: number): boolean {
  const hm = hourMinute(v.at);
  return hm !== null && hm[0] === hour && (v.days.length === 0 || v.days.includes(day));
}

/**
 * 칸 하나 누름(설계 §4.3 꼴 5 — 시각표 끌어 칠함): 지금 시의 칸이면 그 요일을 켜고 끄고(마지막 요일을 끄면 매일), 다른 시의
 * 칸이면 요일은 그대로 두고 그 시로 옮기며 그 요일을 켠다. 돌려주는 `on`은 끌어 지나가는 칸에 칠할 것이다.
 */
export function pressCell(
  v: Pick<JobForm, "at" | "days">,
  day: Weekday,
  hour: number,
): { at: string; days: Weekday[]; on: boolean } {
  const hm = hourMinute(v.at) ?? [hour, 0];
  if (hm[0] !== hour) {
    const days = v.days.length === 0 || v.days.includes(day) ? [...v.days] : [...v.days, day];
    return {
      at: `${two(hour)}:${two(hm[1])}`,
      days: WEEKDAYS.filter((d) => days.includes(d)),
      on: true,
    };
  }
  const every = v.days.length === 0;
  const on = !every && !v.days.includes(day);
  return { at: v.at, days: paintDay(v.days, day, on), on };
}

/** 끌어 지나간 칸(지금 시의 칸만): 요일을 `on`대로 */
export function paintDay(days: readonly Weekday[], day: Weekday, on: boolean): Weekday[] {
  const all = days.length === 0 ? [...WEEKDAYS] : [...days];
  const next = on ? (all.includes(day) ? all : [...all, day]) : all.filter((d) => d !== day);
  // 일곱을 모두 켠 것은 그대로 일곱(옛 폼의 일곱 체크와 같은 요청), 다 끈 것은 매일
  return days.length === 0 && on ? [] : WEEKDAYS.filter((d) => next.includes(d));
}

/** 분 바꾸기 */
export function withMinute(at: string, minute: number): string {
  const hm = hourMinute(at);
  return hm ? `${two(hm[0])}:${two(minute)}` : at;
}

// ---- 검사 ----

/** 폼 검사 열쇠 → 패널·칸 */
const PLACE: Record<string, [string, string]> = {
  name: ["name", "job-name"],
  pool: ["where", "job-where"],
  store: ["where", "job-where"],
  copyStore: ["copy", "job-copy-store"],
  copyKeep: ["copy", "job-copy-keep-last"],
  replicatePool: ["copy", "job-replicate-pool"],
  names: ["what", "job-what"],
  labels: ["what", "job-labels"],
  at: ["when", "job-when"],
  keep: ["keep", "job-keep-last"],
  fullEvery: ["mode", "job-full-every"],
};

/** 지금 폼 검사(`checkForm`)를 패널 문제로 */
export function jobProblems(v: JobValues, w: JobWorld): Problem[] {
  const taken = w.job ? null : w.jobs.map((j) => j.name);
  return Object.entries(checkForm(v, taken)).map(([key, message]) => {
    const [at, field] = PLACE[key] ?? ["what", undefined];
    return { at, field, key: message, level: "error" as const, source: "browser" as const };
  });
}
