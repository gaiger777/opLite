import { cn } from "cn";
import type { TFunction } from "i18next";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { StatusChip } from "@/components/StatusChip";
import type { DrPhase, DrRunKind, DrRunState, VmProtection, VmReadiness } from "@/dr/api";
import { type DotState, isFailover, PHASE_TONE, phaseDots, rpoCounts, RUN_TONE } from "@/dr/model";
import { type HintKey, stateHint } from "@/stateHints/stateHint";

/**
 * 저장 응답의 `warnings`(계획 79 — 이 계획을 지켜보는 켠 DR 경보 규칙이 없는 조건, 서버 문구에 조건 이름이 있다)를 알림 한 번으로
 * 보인다. 조건 이름을 알아보면 그 화면 이름으로, 아니면 서버 문구 그대로.
 */
export function warnAlerts(t: TFunction, warnings: readonly string[] | undefined) {
  if (!warnings?.length) {
    return;
  }
  const kinds = warnings.map((w) => /\bdr_[a-z_]+/.exec(w)?.[0]);
  const list = kinds.every((k) => k !== undefined)
    ? kinds.map((k) => t(`alerts.kind.${k}`)).join(", ")
    : warnings.join(" ");
  toast.warning(t("dr.edit.alertsMissing", { list }));
}

/**
 * 취소 확인의 설명: 실행 종류마다 취소 뒤 일(리뷰 1 웹 4) — 시험은 끝나면 뒷정리가 저절로 시작되고, 장애 조치가 만든 VM은
 * 남으며(계획된 이전은 운영 쪽에서 끈 VM을 다시 켠다 — 리뷰 2 웹 6), 뒷정리는 남은 것을 다음 뒷정리로 지운다. 종류를 모르면
 * 앞 문장만.
 */
export function cancelText(t: TFunction, kind: DrRunKind | undefined): string {
  const after = !kind
    ? ""
    : kind === "test"
      ? t("dr.cancel.afterTest")
      : kind === "failover-planned"
        ? `${t("dr.cancel.afterFailover")} ${t("dr.cancel.afterPlanned")}`
        : isFailover(kind)
          ? t("dr.cancel.afterFailover")
          : t("dr.cancel.afterCleanup");
  return after ? `${t("dr.cancel.description")} ${after}` : t("dr.cancel.description");
}

/** 실행 상태 칩 */
export function RunStateChip({ state }: { state: DrRunState }) {
  const { t } = useTranslation();
  return (
    <StatusChip
      tone={RUN_TONE[state]}
      busy={state === "running"}
      hint={state !== "running" && state !== "succeeded" && stateHint(`dr.${state}`)}
    >
      {t(`dr.runState.${state}`)}
    </StatusChip>
  );
}

const PHASE_HINT: Partial<Record<DrPhase, HintKey>> = {
  pending: "dr.vmPending",
  waiting: "dr.vmWaiting",
  failed: "dr.vmFailed",
  timed_out: "dr.vmTimedOut",
  skipped: "dr.vmSkipped",
};

/** VM 단계 칩 */
export function PhaseChip({ phase }: { phase: DrPhase }) {
  const { t } = useTranslation();
  const busy = PHASE_TONE[phase] === "info";
  const hint = PHASE_HINT[phase];
  return (
    <StatusChip tone={PHASE_TONE[phase]} busy={busy} hint={hint && stateHint(hint)}>
      {t(`dr.phase.${phase}`)}
    </StatusChip>
  );
}

const DOT: Record<DotState, string> = {
  done: "bg-success border-success",
  current: "bg-info border-info animate-pulse motion-reduce:animate-none",
  failed: "bg-danger border-danger",
  todo: "bg-transparent border-muted-foreground/50",
};

/**
 * VM 하나의 단계 점(복원 → 시작 → 기다림 → 준비). 점은 꾸밈이고 뜻은 옆의 단계 칩이 글로 전한다(색만으로 전하지 않는다).
 * 점마다 단계 이름을 `title`로 단다.
 */
export function PhaseDots({
  phase,
  dots,
  last,
}: {
  phase: DrPhase;
  dots: readonly DrPhase[];
  /** 실패한 단계(모르면 없음 — 점을 모두 빈 칸으로) */
  last?: DrPhase;
}) {
  const { t } = useTranslation();
  const states = phaseDots(phase, dots, last);
  return (
    <span aria-hidden className="inline-flex items-center gap-1">
      {dots.map((d, i) => (
        <span
          key={d}
          title={t(`dr.phase.${d}`)}
          data-state={states[i]}
          className={cn("size-2.5 rounded-full border", DOT[states[i]!])}
        />
      ))}
    </span>
  );
}

/** RPO 지킴 막대: 지키는 VM(초록)과 넘은 VM(빨강)의 비율, 옆에 `ok/전체` 글 */
export function RpoBar({ protection }: { protection: readonly VmProtection[] | undefined }) {
  const { t } = useTranslation();
  const { ok, bad, total } = rpoCounts(protection);
  if (total === 0) {
    return <span className="text-xs text-muted-foreground">—</span>;
  }
  const label = t("dr.rpoMeter", { ok, total });
  return (
    <span className="flex min-w-28 items-center gap-2">
      <span
        role="meter"
        aria-label={t("dr.rpoMeterLabel")}
        aria-valuemin={0}
        aria-valuemax={total}
        aria-valuenow={ok}
        aria-valuetext={label}
        className="flex h-2 w-20 overflow-hidden rounded-full bg-muted"
      >
        <span className="h-full bg-success" style={{ width: `${(ok / total) * 100}%` }} />
        <span className="h-full bg-danger" style={{ width: `${(bad / total) * 100}%` }} />
      </span>
      <span className={cn("text-xs tabular-nums", bad > 0 && "font-medium text-danger-fg")}>
        {label}
      </span>
    </span>
  );
}

/** 1초마다 바뀌는 지금 시각(유닉스 초). `active`가 거짓이면 멈춘다. */
export function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));
  useEffect(() => {
    if (!active) {
      return;
    }
    const timer = setInterval(() => setNow(Math.floor(Date.now() / 1000)), 1000);
    return () => clearInterval(timer);
  }, [active]);
  return now;
}

/**
 * 장애 조치 준비 칸(보고의 `failover_readiness` 한 줄): 준비됐으면 그렇다고, 아니면 문제마다 종류와 이름(`network lan` 등 —
 * 실제 장애 조치가 쓸 것이 이 클러스터에 없음). 보고에 없는 VM은 "—".
 */
export function ReadinessCell({ readiness }: { readiness: VmReadiness | undefined }) {
  const { t } = useTranslation();
  if (!readiness) {
    return <span className="text-muted-foreground">—</span>;
  }
  if (readiness.ok) {
    return <span className="text-success-fg">{t("dr.readiness.ok")}</span>;
  }
  return (
    <ul className="flex flex-col text-warning-fg">
      {(readiness.issues ?? []).map((issue, i) => (
        <li key={i}>{t(`dr.readiness.issue.${issue.kind}`, { name: issue.name ?? "" })}</li>
      ))}
    </ul>
  );
}
