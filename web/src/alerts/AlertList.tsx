import { BellOff } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { alertPhase, subjectText, type AlertView } from "@/alerts/alerts";
import { severityTone, type Severity } from "@/alerts/severity";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { alertRuleTitle, runwayDays } from "@/dashboard/attentionItems";
import { alertKey, diagnoseHref } from "@/diagnose/link";
import { AskAiButton } from "@/layout/assistantEntry";
import { formatStamp, formatTime } from "@/lib/format";
import { useFailureStrings } from "@/tasks/failures/strings";

/** 심각도 칩 */
export function SeverityBadge({ severity }: { severity: Severity }) {
  const { t } = useTranslation();
  return <StatusChip tone={severityTone(severity)}>{t(`alerts.severity.${severity}`)}</StatusChip>;
}

/** 값 숫자(단위는 규칙에 따라 다르므로 숫자만) */
function num(v: number): string {
  return String(+v.toFixed(2));
}

/**
 * 활성 경보 목록. 보여 주기만 한다(읽기·폴링은 `useAlerts()`를 쓰는 쪽이 한다). `compact`면 한 줄씩 짧게 보인다
 * (홈 위젯·종 서랍).
 */
export function AlertList({
  alerts,
  compact = false,
  label,
  subjectHref,
  onSilence,
}: {
  alerts: AlertView[];
  compact?: boolean;
  /** 목록의 접근 이름 */
  label: string;
  /** 대상의 화면(주면 대상이 링크다) */
  subjectHref?: (subject: AlertView["subject"]) => string;
  /** 주면 줄마다 "무음…"(계획 111-2 — `alert.manage`) */
  onSilence?: (alert: AlertView) => void;
}) {
  const { t, i18n } = useTranslation();
  // 경보 조건별 원인·해결(계획 77-2 — 짧은 사전, 실패 원인 사전과 같은 조각). 짧은 목록에는 보이지 않는다.
  const runbook = useFailureStrings(!compact && alerts.length > 0) && !compact;
  if (alerts.length === 0) {
    return <p className="text-sm text-muted-foreground">{t("alerts.none")}</p>;
  }
  return (
    <ul aria-label={label} className="flex flex-col divide-y text-sm">
      {alerts.map((alert) => {
        const phase = alertPhase(alert);
        return (
          <li
            key={`${alert.rule}/${alert.subject.kind}/${alert.subject.id}/${subjectText(alert.subject)}`}
            className="flex flex-wrap items-center gap-x-3 gap-y-1 py-2"
          >
            <SeverityBadge severity={alert.severity} />
            <span className="font-medium" title={alert.rule_name}>
              {alertRuleTitle(t, alert.rule_name, alert.condition)}
            </span>
            {subjectHref ? (
              <Link
                to={subjectHref(alert.subject)}
                className="font-mono text-xs underline-offset-4 hover:underline"
              >
                {subjectText(alert.subject)}
              </Link>
            ) : (
              <span className="font-mono text-xs">{subjectText(alert.subject)}</span>
            )}
            <span className="text-xs text-muted-foreground">{t(`alerts.phase.${phase}`)}</span>
            {/* 알림을 막는 무음(계획 111-2) — 누르면 무음 목록의 그 줄 */}
            {alert.silenced_by && (
              <Link
                to={`/alerts?tab=silences#silence-${alert.silenced_by}`}
                className="inline-flex items-center gap-1 rounded-full bg-muted px-2 py-0.5 text-xs text-muted-foreground hover:underline"
              >
                <BellOff className="size-3" aria-hidden />
                {t("alerts.silenced", { name: alert.silenced_by })}
              </Link>
            )}
            {!compact && alert.value !== undefined && (
              <span className="text-xs tabular-nums">
                {runwayDays(alert) !== undefined
                  ? // 용량 예측(계획 81): 값은 가득 차기까지 남은 날
                    t("home.attentionList.daysLeft", { count: runwayDays(alert) })
                  : alert.threshold !== undefined
                    ? t("alerts.valueThreshold", {
                        value: num(alert.value),
                        threshold: num(alert.threshold),
                      })
                    : t("alerts.value", { value: num(alert.value) })}
              </span>
            )}
            {/* 짧은 목록(홈·종 서랍)은 짧고 정확한 시각(`2026-12-02 20:41:07` — 올리면 시간대까지), 경보 화면은 온 시각 */}
            <span
              className="ml-auto text-xs text-muted-foreground tabular-nums"
              title={compact ? formatTime(new Date(alert.since), i18n.language) : undefined}
            >
              {t("alerts.since", {
                time: compact
                  ? formatStamp(new Date(alert.since))
                  : formatTime(new Date(alert.since), i18n.language),
              })}
            </span>
            {!compact && onSilence && !alert.silenced_by && (
              <Button
                size="sm"
                variant="ghost"
                aria-label={t("alerts.silenceOf", { name: alert.rule_name })}
                onClick={() => onSilence(alert)}
              >
                <BellOff />
                {t("alerts.silenceAction")}
              </Button>
            )}
            {/* 원인 찾기(계획 138-3) — 짧은 목록(홈·종)에는 두지 않는다 */}
            {!compact && (
              <Button asChild size="sm" variant="ghost">
                <Link
                  to={diagnoseHref("alert", alertKey(alert))}
                  aria-label={t("diagnoseEntry.openOf", { name: alert.rule_name })}
                >
                  {t("diagnoseEntry.open")}
                </Link>
              </Button>
            )}
            {/* 이 경보를 맥락으로 AI 도우미를 연다(계획 84) — 짧은 목록(홈·종)에는 두지 않는다 */}
            {!compact && (
              <AskAiButton
                context={{ kind: "alert", name: alert.rule_name }}
                label={t("assistantEntry.askAbout", { name: alert.rule_name })}
              />
            )}
            {/* 조건 트리(계획 82)의 맞은 조건 */}
            {!compact && (alert.matched ?? []).length > 0 && (
              <p className="basis-full text-xs break-words text-muted-foreground">
                {t("alerts.matched", { list: alert.matched!.map((m) => m.text).join("; ") })}
              </p>
            )}
            {runbook && i18n.exists(`alertRunbook.${alert.condition}.cause`) && (
              <details className="basis-full text-xs">
                <summary
                  className="cursor-pointer text-muted-foreground"
                  aria-label={t("failureUi.runbookOf", { name: alert.rule_name })}
                >
                  {t("failureUi.runbook")}
                </summary>
                <p className="mt-1 break-words">{t(`alertRunbook.${alert.condition}.cause`)}</p>
                <p className="mt-0.5 break-words">{t(`alertRunbook.${alert.condition}.fix`)}</p>
                {alert.condition === "capacity_runway" && (
                  <Link
                    to={forecastHref(alert.subject)}
                    className="mt-0.5 inline-block text-primary underline-offset-4 hover:underline"
                  >
                    {t("alerts.seeForecast")}
                  </Link>
                )}
              </details>
            )}
          </li>
        );
      })}
    </ul>
  );
}

/** 용량 예측 경보 대상의 예측(용량 계획 › 예측 탭의 그 범위 — 노드·풀, 아니면 클러스터) */
function forecastHref(subject: AlertView["subject"]): string {
  if (subject.kind !== "node" && subject.kind !== "pool") return "/capacity-planning";
  return `/capacity-planning?${new URLSearchParams({ scope: `${subject.kind}:${subject.id}` })}`;
}
