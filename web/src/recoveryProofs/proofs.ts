// 정기 복구 테스트(계획 202 `recovery-proof`)의 질의와 순수 함수. 목록·VM별 결과·보고서는 모두 `["recovery-proofs"]` 아래 둔다 — 일정의
// 상태가 바뀌었다는 watch 사건 하나로 함께 다시 읽는다(`api/live.ts`의 `VIEW_KINDS`).
import { useQuery } from "@tanstack/react-query";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Weekday } from "@/api/types";
import { parseLabels, shiftSchedule } from "@/backups/jobs";
import type { StatusTone } from "@/components/StatusChip";
import { validName } from "@/vms/form";

type Schemas = components["schemas"];
export type RecoveryProof = Schemas["Resource_RecoveryProofSpec_RecoveryProofStatus"];
export type ProofSpec = Schemas["RecoveryProofSpec"];
export type ProofLevel = Schemas["ProofLevel"];
export type ProofResult = Schemas["ProofResult"];
export type ProofItem = Schemas["ProofItem"];
export type ProofRun = Schemas["ProofRun"];
export type Coverage = Schemas["ProofCoverage"];
export type CoveredVm = Schemas["CoveredVm"];
export type ReportSummary = Schemas["ProofReportSummary"];
export type SignedReport = Schemas["SignedReport"];
export type ReportBody = Schemas["ReportBody"];

/** 노드의 기능(서버 `node::RECOVERY_PROOF`) */
export const RECOVERY_PROOF = "recovery-proof";
export const PROOFS_KEY = ["recovery-proofs"] as const;
export const LEVELS: readonly ProofLevel[] = ["auto", "app", "agent", "running"];
/** 서버 상한(`MAX_PER_RUN`·`MAX_AGE_DAYS`) */
const MAX_PER_RUN = 100;
const MAX_AGE_DAYS = 365;

export function useProofs(enabled: boolean) {
  return useQuery({
    queryKey: PROOFS_KEY,
    queryFn: () => call(api.GET("/recovery-proofs")),
    select: (list) => list.items,
    enabled,
  });
}

const path = (key: string) => ({ params: { path: { key } } });

/** 일정이 맡는 VM과 마지막 결과 */
export function useCoverage(id: string) {
  return useQuery({
    queryKey: [...PROOFS_KEY, id, "coverage"],
    queryFn: () => call(api.GET("/recovery-proofs/{key}/coverage", path(id))),
  });
}

export function useReports(id: string) {
  return useQuery({
    queryKey: [...PROOFS_KEY, id, "reports"],
    queryFn: () => call(api.GET("/recovery-proofs/{key}/reports", path(id))),
  });
}

/** 서명한 보고서(바뀌지 않는다) */
export function useReport(id: string, number: number) {
  return useQuery({
    queryKey: ["recovery-report", id, number],
    queryFn: () =>
      call(
        api.GET("/recovery-proofs/{key}/reports/{number}", {
          params: { path: { key: id, number } },
        }),
      ),
    staleTime: Infinity,
  });
}

/** 서명한 본문(base64 JSON)을 푼다. 서명은 확인하지 않는다 — 확인은 받은 파일로 `orbivisorctl`이 한다. */
export function bodyOf(signed: SignedReport): ReportBody {
  const bytes = Uint8Array.from(atob(signed.payload), (c) => c.charCodeAt(0));
  return JSON.parse(new TextDecoder().decode(bytes)) as ReportBody;
}

export const RESULT_TONE: Record<ProofResult, StatusTone> = {
  proven: "success",
  failed: "danger",
  "no-point": "warning",
  skipped: "neutral",
};

/** 도는 회차가 지금 켜 보는 VM(끝난 것 다음의 첫째) */
export function runProgress(run: ProofRun) {
  const done = run.items.filter((i) => i.outcome).length;
  return { done, total: run.items.length, current: run.items.find((i) => !i.outcome)?.name };
}

/** 모든 VM을 한 번씩 확인하는 데 걸리는 날수(요일이 비면 매일) */
export function cycleDays(vms: number, perRun: number, days: number): number {
  return Math.ceil((Math.ceil(vms / perRun) * 7) / (days || 7));
}

// ---- 폼 ----

export interface ProofForm {
  name: string;
  target: "all" | "names" | "labels";
  names: string[];
  /** 쉼표로 나눈 `KEY=VALUE` */
  labels: string;
  at: string;
  days: Weekday[];
  pool: string;
  level: ProofLevel;
  perRun: string;
  maxAgeDays: string;
  /** VM 하나를 기다리는 시간과 목표 시간(분) */
  timeoutMin: string;
  targetMin: string;
}

/** 새 일정: 일요일 새벽 3시, 한 번에 10대, 30일 안(서버 기본값) */
export function newForm(pool: string): ProofForm {
  return {
    name: "",
    target: "all",
    names: [],
    labels: "",
    at: "03:00",
    days: ["sun"],
    pool,
    level: "auto",
    perRun: "10",
    maxAgeDays: "30",
    timeoutMin: "15",
    targetMin: "",
  };
}

/** `offset`(분)만큼 옮겨 이 브라우저의 시간대로 보인다. */
export function formOf({ name, spec }: RecoveryProof, offset: number): ProofForm {
  const local = shiftSchedule(spec.schedule.at, spec.schedule.days ?? [], offset);
  const vms = spec.vms;
  return {
    name,
    target: "all" in vms ? "all" : "names" in vms ? "names" : "labels",
    names: "names" in vms ? vms.names : [],
    labels:
      "labels" in vms
        ? Object.entries(vms.labels)
            .map(([k, v]) => `${k}=${v}`)
            .join(", ")
        : "",
    at: local.at,
    days: local.days,
    pool: spec.pool,
    level: spec.level ?? "auto",
    perRun: String(spec.per_run ?? 10),
    maxAgeDays: String(spec.max_age_days ?? 30),
    timeoutMin: String((spec.timeout_secs ?? 900) / 60),
    targetMin: spec.target_rto_secs === undefined ? "" : String(spec.target_rto_secs / 60),
  };
}

const whole = (text: string, min: number, max: number) => {
  const n = Number(text.trim());
  return text.trim() !== "" && Number.isInteger(n) && n >= min && n <= max;
};

/** 서버와 같은 검사. 값은 번역 키다. `taken`은 다른 일정의 이름이고 고치기면 null */
export function checkForm(f: ProofForm, taken: readonly string[] | null): Record<string, string> {
  const found: Record<string, string> = {};
  if (taken && !validName(f.name)) {
    found.name = "forms.name";
  } else if (taken?.includes(f.name)) {
    found.name = "recoveryProofs.errors.exists";
  }
  if (f.target === "names" && f.names.length === 0) {
    found.vms = "recoveryProofs.errors.names";
  }
  if (f.target === "labels" && Object.keys(parseLabels(f.labels) ?? {}).length === 0) {
    found.vms = "recoveryProofs.errors.labels";
  }
  if (f.pool === "") {
    found.pool = "backups.errors.pool";
  }
  if (!whole(f.perRun, 1, MAX_PER_RUN)) {
    found.perRun = "recoveryProofs.errors.perRun";
  }
  if (!whole(f.maxAgeDays, 1, MAX_AGE_DAYS)) {
    found.maxAgeDays = "recoveryProofs.errors.maxAgeDays";
  }
  if (!whole(f.timeoutMin, 2, 60)) {
    found.timeoutMin = "recoveryProofs.errors.timeoutMin";
  }
  if (f.targetMin.trim() !== "" && !whole(f.targetMin, 1, 1440)) {
    found.targetMin = "recoveryProofs.errors.targetMin";
  }
  return found;
}

/** 보낼 스펙. 폼에 없는 값(`networks`·`settle_secs`·켬)은 고치던 일정의 것을 그대로 둔다. */
export function specOf(f: ProofForm, offset: number, was?: ProofSpec): ProofSpec {
  const target = f.targetMin.trim();
  return {
    ...(was ?? { enabled: true, settle_secs: 60 }),
    vms:
      f.target === "all"
        ? { all: true }
        : f.target === "names"
          ? { names: f.names }
          : { labels: parseLabels(f.labels) ?? {} },
    schedule: shiftSchedule(f.at, f.days, -offset),
    pool: f.pool,
    level: f.level,
    per_run: Number(f.perRun),
    max_age_days: Number(f.maxAgeDays),
    timeout_secs: Number(f.timeoutMin) * 60,
    target_rto_secs: target === "" ? undefined : Number(target) * 60,
  };
}
