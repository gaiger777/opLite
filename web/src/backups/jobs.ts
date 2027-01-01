import type { components } from "@/api/schema";
import type { BackupJob, Weekday } from "@/api/types";
import { validName } from "@/lib/validName";

type Spec = BackupJob["spec"];
type Keep = components["schemas"]["Keep"];
export type BackupJobPatch = components["schemas"]["BackupJobPatch"];

/** 월요일부터 */
export const WEEKDAYS: readonly Weekday[] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

export const KEEP_UNITS = ["last", "daily", "weekly", "monthly"] as const;
type KeepUnit = (typeof KEEP_UNITS)[number];

/** 서버의 u32 상한 */
const U32_MAX = 4_294_967_295;

/** 유닉스 초를 `2026-11-04 03:00 UTC`처럼(서버의 일정은 UTC다 — 화면은 브라우저 시간대로 보이고 이것은 풍선에 둔다) */
export function formatUtc(seconds: number): string {
  const iso = new Date(seconds * 1000).toISOString();
  return `${iso.slice(0, 10)} ${iso.slice(11, 16)} UTC`;
}

/** 이 브라우저의 시간대가 UTC보다 앞선 분(서울 +540, 뉴욕 겨울 −300). 일정의 시각을 바꿀 때 쓴다. */
export function browserOffset(): number {
  return -new Date().getTimezoneOffset();
}

/** 시간대를 UTC에서 떨어진 만큼으로: `UTC`, `UTC+9`, `UTC+5:30`, `UTC-5`(일정 칸·입력 칸 이름 — 옮기는 값과 같은 것을 보인다) */
export function offsetName(minutes: number): string {
  if (minutes === 0) {
    return "UTC";
  }
  const abs = Math.abs(minutes);
  const mins = abs % 60;
  return `UTC${minutes > 0 ? "+" : "-"}${Math.floor(abs / 60)}${mins ? `:${String(mins).padStart(2, "0")}` : ""}`;
}

/**
 * 이 브라우저의 시간대가 서머타임으로 앞뒤 시각을 바꾸는지(1월과 7월의 차이). 그러면 같은 UTC 일정이 철마다 다른 현지 시각이다 —
 * 일정 칸·입력은 오늘의 차이(`browserOffset`)로 옮기므로 그 사실을 함께 말한다.
 */
export function observesDst(year = new Date().getFullYear()): boolean {
  return new Date(year, 0, 1).getTimezoneOffset() !== new Date(year, 6, 1).getTimezoneOffset();
}

const DAY_MIN = 24 * 60;

/**
 * 일정(`HH:MM` + 요일)을 `minutes`만큼 옮긴다(계획 85-7 — 사람은 브라우저 시간대로 넣고 서버는 UTC로 둔다). 날을 넘으면 요일도
 * 하루 옮긴다(서울 월 03:00 = UTC 일 18:00). 요일이 비면(매일) 그대로 빈다. `HH:MM`이 아니면 그대로 둔다(폼 검사가 막는다).
 */
export function shiftSchedule(
  at: string,
  days: readonly Weekday[],
  minutes: number,
): { at: string; days: Weekday[] } {
  const m = /^([01]\d|2[0-3]):([0-5]\d)$/.exec(at);
  if (!m || minutes === 0) {
    return { at, days: [...days] };
  }
  const total = Number(m[1]) * 60 + Number(m[2]) + minutes;
  const shift = Math.floor(total / DAY_MIN);
  const left = ((total % DAY_MIN) + DAY_MIN) % DAY_MIN;
  const two = (n: number) => String(n).padStart(2, "0");
  const moved = days.map((d) => WEEKDAYS[(((WEEKDAYS.indexOf(d) + shift) % 7) + 7) % 7]!);
  return {
    at: `${two(Math.floor(left / 60))}:${two(left % 60)}`,
    days: WEEKDAYS.filter((d) => moved.includes(d)),
  };
}

/** 쉼표로 나눈 `KEY=VALUE`. 하나라도 잘못되면 null. 값에는 `=`가 있어도 된다. */
export function parseLabels(text: string): Record<string, string> | null {
  const labels: Record<string, string> = {};
  for (const part of text.split(",").map((p) => p.trim())) {
    if (part === "") {
      continue;
    }
    const at = part.indexOf("=");
    const key = at < 0 ? "" : part.slice(0, at).trim();
    if (key === "") {
      return null;
    }
    labels[key] = part.slice(at + 1).trim();
  }
  return labels;
}

function parseNames(text: string): string[] {
  return text
    .split(",")
    .map((n) => n.trim())
    .filter((n) => n !== "");
}

/** 0이 아닌 보존 단위와 개수. 비면 지우지 않는 작업이다. */
export function keepParts(keep: Keep | undefined): [KeepUnit, number][] {
  return KEEP_UNITS.filter((unit) => (keep?.[unit] ?? 0) > 0).map((unit) => [unit, keep![unit]]);
}

/** 만들기·바꾸기 폼의 값. 숫자도 입력 그대로 문자열로 둔다. */
export interface JobForm {
  name: string;
  /** 백업이 가는 곳: 백업 풀 또는 백업 저장소(계획 68) */
  targetKind: "pool" | "store";
  pool: string;
  store: string;
  /** 복사본을 보낼 다른 저장소(계획 68 §12.5). 비면 복사하지 않는다. 저장소 작업만이다. */
  copyStore: string;
  /** 복사본의 보존(모두 비면 작업의 보존을 쓴다) */
  copyKeep: Record<KeepUnit, string>;
  target: "all" | "names" | "labels";
  /** 쉼표로 나눈 VM 이름 */
  names: string;
  /** 쉼표로 나눈 `KEY=VALUE` */
  labels: string;
  at: string;
  days: Weekday[];
  keep: Record<KeepUnit, string>;
  enabled: boolean;
  /** 사본을 보낼 원격. 비면 복제하지 않는다. */
  replicateRemote: string;
  /** 원격의 백업 풀 */
  replicatePool: string;
  /** 전체 백업 사이에 둘 증분 백업 수. 비거나 0이면 늘 전체다. */
  fullEvery: string;
}

export function emptyForm(pool: string, store = ""): JobForm {
  return {
    name: "",
    targetKind: pool === "" && store !== "" ? "store" : "pool",
    pool,
    store,
    copyStore: "",
    copyKeep: { last: "", daily: "", weekly: "", monthly: "" },
    target: "all",
    names: "",
    labels: "",
    at: "",
    days: [],
    keep: { last: "", daily: "", weekly: "", monthly: "" },
    enabled: true,
    replicateRemote: "",
    replicatePool: "",
    fullEvery: "",
  };
}

/** 작업의 폼. `offset`(분 — `browserOffset`)이 있으면 UTC 일정을 그 시간대로 옮겨 보인다. */
export function formOf(job: BackupJob, offset = 0): JobForm {
  const vms = job.spec.vms;
  const local = shiftSchedule(job.spec.schedule.at, job.spec.schedule.days ?? [], offset);
  const keep = job.spec.keep;
  const copyKeep = job.spec.copy_to?.keep;
  return {
    name: job.name,
    targetKind: job.spec.store ? "store" : "pool",
    pool: job.spec.pool ?? "",
    store: job.spec.store ?? "",
    copyStore: job.spec.copy_to?.store ?? "",
    copyKeep: {
      last: copyKeep ? String(copyKeep.last) : "",
      daily: copyKeep ? String(copyKeep.daily) : "",
      weekly: copyKeep ? String(copyKeep.weekly) : "",
      monthly: copyKeep ? String(copyKeep.monthly) : "",
    },
    target: "all" in vms ? "all" : "names" in vms ? "names" : "labels",
    names: "names" in vms ? vms.names.join(", ") : "",
    labels:
      "labels" in vms
        ? Object.entries(vms.labels)
            .map(([k, v]) => `${k}=${v}`)
            .join(", ")
        : "",
    at: local.at,
    days: local.days,
    keep: {
      last: String(keep?.last ?? 0),
      daily: String(keep?.daily ?? 0),
      weekly: String(keep?.weekly ?? 0),
      monthly: String(keep?.monthly ?? 0),
    },
    enabled: job.spec.enabled,
    replicateRemote: job.spec.replicate?.remote ?? "",
    replicatePool: job.spec.replicate?.pool ?? "",
    fullEvery: String(job.spec.full_every ?? 0),
  };
}

/** 서버와 같은 검사. 오류는 필드별 번역 키다. `taken`은 다른 작업의 이름이고 바꾸기면 null(이름 없음). */
export function checkForm(form: JobForm, taken: string[] | null): Record<string, string> {
  const found: Record<string, string> = {};
  if (taken !== null) {
    if (!validName(form.name)) {
      found.name = "forms.name";
    } else if (taken.includes(form.name)) {
      found.name = "backupJobs.errors.exists";
    }
  }
  if (form.targetKind === "pool" && form.pool === "") {
    found.pool = "backups.errors.pool";
  }
  if (form.targetKind === "store") {
    if (form.store === "") {
      found.store = "backupJobs.errors.store";
    } else if (form.copyStore === form.store) {
      found.copyStore = "backupJobs.errors.copySame";
    }
  }
  if (
    form.targetKind === "store" &&
    form.copyStore !== "" &&
    KEEP_UNITS.some((unit) => {
      const n = form.copyKeep[unit].trim();
      return n !== "" && !(/^\d+$/.test(n) && Number(n) <= U32_MAX);
    })
  ) {
    found.copyKeep = "backupJobs.errors.keep";
  }
  if (form.replicateRemote !== "" && form.replicatePool === "") {
    found.replicatePool =
      form.targetKind === "store" ? "backups.errors.store" : "backups.errors.pool";
  }
  if (form.target === "names" && parseNames(form.names).length === 0) {
    found.names = "backupJobs.errors.names";
  }
  if (form.target === "labels") {
    const labels = parseLabels(form.labels);
    if (labels === null || Object.keys(labels).length === 0) {
      found.labels = "backupJobs.errors.labels";
    }
  }
  if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(form.at)) {
    found.at = "backupJobs.errors.at";
  }
  if (
    KEEP_UNITS.some((unit) => {
      const n = form.keep[unit].trim();
      return n !== "" && !(/^\d+$/.test(n) && Number(n) <= U32_MAX);
    })
  ) {
    found.keep = "backupJobs.errors.keep";
  }
  const every = form.fullEvery.trim();
  if (every !== "" && !(/^\d+$/.test(every) && Number(every) <= U32_MAX)) {
    found.fullEvery = "backupJobs.errors.fullEvery";
  }
  return found;
}

/** 검사한 폼의 스펙. 빈 보존 칸은 0이다. `offset`(분)이 있으면 폼의 시각은 그 시간대이고 UTC로 옮겨 보낸다. */
export function specOf(form: JobForm, offset = 0): Spec {
  const utc = shiftSchedule(form.at, form.days, -offset);
  const vms: Spec["vms"] =
    form.target === "all"
      ? { all: true }
      : form.target === "names"
        ? { names: parseNames(form.names) }
        : { labels: parseLabels(form.labels) ?? {} };
  const count = (unit: KeepUnit) => Number(form.keep[unit].trim() || "0");
  const fullEvery = Number(form.fullEvery.trim() || "0");
  const store = form.targetKind === "store";
  // 복사본의 보존은 칸을 하나라도 채웠을 때만 보낸다(없으면 작업의 보존).
  const copyKeep = KEEP_UNITS.some((unit) => form.copyKeep[unit].trim() !== "")
    ? {
        last: Number(form.copyKeep.last.trim() || "0"),
        daily: Number(form.copyKeep.daily.trim() || "0"),
        weekly: Number(form.copyKeep.weekly.trim() || "0"),
        monthly: Number(form.copyKeep.monthly.trim() || "0"),
      }
    : undefined;
  return {
    vms,
    ...(store ? { store: form.store } : { pool: form.pool }),
    ...(store &&
      form.copyStore !== "" && {
        copy_to: { store: form.copyStore, ...(copyKeep && { keep: copyKeep }) },
      }),
    schedule: { at: utc.at, days: WEEKDAYS.filter((d) => utc.days.includes(d)) },
    keep: {
      last: count("last"),
      daily: count("daily"),
      weekly: count("weekly"),
      monthly: count("monthly"),
    },
    enabled: form.enabled,
    // 복제하지 않으면 필드를 빼서 보낸다.
    ...(form.replicateRemote !== "" && {
      replicate: { remote: form.replicateRemote, pool: form.replicatePool },
    }),
    // 0(늘 전체)이면 뺀다. 잘못 적은 값(NaN)도 넣어 두어야 바꾸기 폼이 바뀐 것으로 보고 검사한다.
    ...(fullEvery !== 0 && { full_every: fullEvery }),
  };
}

/**
 * 작업에서 바뀐 필드만(`PATCH` 본문). 일정과 보존 규칙은 통째로 보낸다. 요일은 집합으로 비교한다. 복제를
 * 끄면 `replicate: null`이고, 증분을 끄면 `full_every: 0`이다(빼면 그대로 둔다).
 */
export function patchOf(job: BackupJob, spec: Spec): BackupJobPatch {
  const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
  const keep = (k: Keep | undefined) => KEEP_UNITS.map((unit) => k?.[unit] ?? 0);
  const patch: BackupJobPatch = {};
  if (!same(job.spec.vms, spec.vms)) {
    patch.vms = spec.vms;
  }
  // 저장소를 주면 풀이 비고, 풀을 주면 저장소가 빈다(서버 — 계획 68).
  if (spec.store !== undefined) {
    if (job.spec.store !== spec.store) {
      patch.store = spec.store;
    }
  } else if (job.spec.pool !== spec.pool || job.spec.store !== undefined) {
    patch.pool = spec.pool;
  }
  const copy = (c: Spec["copy_to"]) => (c ? [c.store, c.keep ? keep(c.keep) : null] : null);
  if (!same(copy(job.spec.copy_to), copy(spec.copy_to))) {
    patch.copy_to = spec.copy_to ?? null;
  }
  const days = (d: Weekday[] | undefined) => WEEKDAYS.filter((w) => d?.includes(w));
  const schedule = { at: job.spec.schedule.at, days: days(job.spec.schedule.days) };
  if (!same(schedule, { at: spec.schedule.at, days: days(spec.schedule.days) })) {
    patch.schedule = spec.schedule;
  }
  if (!same(keep(job.spec.keep), keep(spec.keep))) {
    patch.keep = spec.keep;
  }
  if (job.spec.enabled !== spec.enabled) {
    patch.enabled = spec.enabled;
  }
  const target = (r: Spec["replicate"]) => (r ? [r.remote, r.pool] : null);
  if (!same(target(job.spec.replicate), target(spec.replicate))) {
    patch.replicate = spec.replicate ?? null;
  }
  if ((job.spec.full_every ?? 0) !== (spec.full_every ?? 0)) {
    patch.full_every = spec.full_every ?? 0;
  }
  return patch;
}
