// 보안 패치 화면의 조각: 상태 칩과 까닭, 공지 수
import { useTranslation } from "react-i18next";

import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { others, type PatchState, type Report, urgent } from "@/patches/model";

const TONE: Record<PatchState, StatusTone> = {
  patches: "warning",
  reboot: "warning",
  current: "success",
  noAdvisories: "neutral",
  oldFile: "warning",
  failed: "danger",
  never: "neutral",
  off: "neutral",
  noAgent: "neutral",
};

/** 상태 칩. 확인하지 못했거나 확인할 수 없는 상태는 까닭과 할 일을 칩 아래에 늘 보인다. */
export function StateCell({ state, report }: { state: PatchState; report?: Report | null }) {
  const { t } = useTranslation();
  const tone = state === "patches" && report && urgent(report) > 0 ? "danger" : TONE[state];
  const shown = state === "patches" || state === "reboot" || state === "current";
  return (
    <div className="flex max-w-96 min-w-0 flex-col items-start gap-1 whitespace-normal">
      <StatusChip tone={tone} hint={shown && t(`patches.hint.${state}`)}>
        {t(`patches.state.${state}`)}
      </StatusChip>
      {!shown && (
        <p className="text-xs break-keep text-muted-foreground">
          {t(`patches.why.${state === "failed" ? (report?.problem ?? "failed") : state}`)}
        </p>
      )}
      {state === "failed" && report?.problem === "failed" && report.error && (
        <p className="line-clamp-3 text-xs break-all text-destructive">{report.error}</p>
      )}
    </div>
  );
}

const DOT = "inline-flex h-5 items-center rounded-full px-2 text-xs font-medium whitespace-nowrap";

/** 심각·중요·기타 공지 수 */
export function Counts({ report }: { report: Report | null | undefined }) {
  const { t } = useTranslation();
  if (!report || report.checked_at == null) return "—";
  const { critical, high, unrated } = report.counts;
  const rest = others(report);
  if (critical + high + rest === 0) {
    // 확인하지 못했거나 공지가 없는 원본이면 "없음"이 아니라 모르는 것이다.
    const unknown = report.problem || report.error || report.advisories_missing;
    return unknown ? "—" : t("patches.none");
  }
  return (
    <span className="flex flex-wrap gap-1">
      {critical > 0 && (
        <span className={`${DOT} bg-danger-soft text-danger-fg`}>
          {t("patches.critical", { count: critical })}
        </span>
      )}
      {high > 0 && (
        <span className={`${DOT} bg-warning-soft text-warning-fg`}>
          {t("patches.important", { count: high })}
        </span>
      )}
      {rest > 0 && (
        <span className={`${DOT} bg-muted text-muted-foreground`}>
          {t(rest === unrated ? "patches.unrated" : "patches.other", { count: rest })}
        </span>
      )}
    </span>
  );
}

/** 재부팅 칸: 지금 필요한지, 설치하면 필요한지 */
export function RebootCell({ report }: { report: Report | null | undefined }) {
  const { t } = useTranslation();
  if (report?.reboot_required) {
    return <span className="text-warning-fg">{t("patches.rebootNeeded")}</span>;
  }
  return report?.expect_reboot === "security" ? t("patches.rebootExpected") : "—";
}
