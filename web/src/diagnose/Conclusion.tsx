// 진단 화면의 첫머리: 무엇이 문제이고, 왜 생겼고, 어떻게 조치하는지. 울리는 경보는 조건별 원인·조치 사전(`alertRunbook`)과 지금 값·
// 파일로, 실패한 작업은 실패 사전(`taskErrors`)으로, 나머지 점검은 `diagnoseUi.fix`로 풀고, 고칠 화면으로 바로 가는 단추를 붙인다.
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import { SeverityBadge } from "@/alerts/AlertList";
import { type AlertView, subjectText } from "@/alerts/alerts";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { alertRuleTitle, runwayDays } from "@/dashboard/attentionItems";
import { useFill } from "@/diagnose/fill";
import { alertKey } from "@/diagnose/link";
import { useCanOpen } from "@/layout/useCanOpen";
import { EXEC_WATCH_LINK, useNodeTrust } from "@/nodes/trust";
import { failureText } from "@/tasks/failures/failure";
import { useFailureStrings } from "@/tasks/failures/strings";
import { alertHref } from "@/tasks/target";

type Diagnosis = components["schemas"]["Diagnosis"];
type Check = components["schemas"]["DiagnoseCheck"];

/** 보일 파일 수(나머지는 수로 — 모두는 노드 화면에) */
const SHOWN_FILES = 5;

/** 사전의 조치 글을 단계로: 줄바꿈이나 문장마다 하나 */
export function fixSteps(text: string): string[] {
  return text
    .split(/\n|(?<=[다요]\.) |(?<=[a-z0-9)]\.) (?=[A-Z])/)
    .map((s) => s.trim())
    .filter(Boolean);
}

/** 문제 하나: 제목, 근거(지금 값), 발생 원인, 조치 방법, 조치할 화면 */
function Finding({
  title,
  meta,
  evidence,
  cause,
  fix,
  href,
  action,
}: {
  title: ReactNode;
  meta?: ReactNode;
  evidence?: ReactNode;
  cause?: string;
  fix: string[];
  href?: string;
  action?: string;
}) {
  const { t } = useTranslation();
  return (
    <li className="flex flex-col gap-3 rounded-lg border bg-card p-4 text-sm">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
        {title}
        {meta && <span className="text-xs text-muted-foreground">{meta}</span>}
      </div>
      <div className="flex flex-col gap-1">
        <h3 className="text-xs font-medium text-muted-foreground">{t("diagnoseUi.cause")}</h3>
        {evidence}
        {cause && <p className="break-keep">{cause}</p>}
      </div>
      {fix.length > 0 && (
        <div className="flex flex-col gap-1">
          <h3 className="text-xs font-medium text-muted-foreground">{t("diagnoseUi.fixTitle")}</h3>
          <ol className="flex list-decimal flex-col gap-1 pl-5">
            {fix.map((step) => (
              <li key={step} className="break-keep">
                {step}
              </li>
            ))}
          </ol>
        </div>
      )}
      {href && (
        <div>
          <Button asChild size="sm">
            <Link to={href}>{action ?? t("diagnoseUi.go")}</Link>
          </Button>
        </div>
      )}
    </li>
  );
}

/** 승인되지 않은 실행 파일 경보의 근거: 몇 개이고 어느 파일인지 */
function UnknownFiles({ name }: { name: string }) {
  const nodes = useList("node");
  const node = nodes.data?.find((n) => n.name === name);
  return node ? <UnknownFilesOf node={node} /> : null;
}

function UnknownFilesOf({ node }: { node: Parameters<typeof useNodeTrust>[0] }) {
  const { t } = useTranslation();
  const trust = useNodeTrust(node, true);
  const watch = trust.data?.exec_watch ?? node.status.exec_watch;
  if (!watch) return null;
  if (watch.reason) return <p className="break-words">{watch.reason}</p>;
  const paths = [...new Set((watch.unknown ?? []).map((f) => f.path))].slice(0, SHOWN_FILES);
  if (paths.length === 0) return null;
  return (
    <>
      <p className="font-medium break-keep">
        {t("diagnoseUi.unknownFiles", { node: node.name, count: watch.unknown_total })}
      </p>
      <ul aria-label={t("diagnoseUi.unknownFilesList")} className="flex flex-col">
        {paths.map((p) => (
          <li key={p} className="font-mono text-xs break-all text-muted-foreground">
            {p}
          </li>
        ))}
      </ul>
      {watch.unknown_total > paths.length && (
        <p className="text-xs text-muted-foreground">
          {t("diagnoseUi.unknownFilesMore", { count: watch.unknown_total - paths.length })}
        </p>
      )}
    </>
  );
}

const num = (v: number) => String(Math.round(v * 100) / 100);

/** 경보의 지금 값: 문턱과 값, 맞은 조건, 조건별 근거 */
function AlertEvidence({ alert }: { alert: AlertView }) {
  const { t } = useTranslation();
  const days = runwayDays(alert);
  return (
    <>
      {alert.value !== undefined && (
        <p className="font-medium tabular-nums">
          {days !== undefined
            ? t("home.attentionList.daysLeft", { count: days })
            : alert.threshold !== undefined
              ? t("alerts.valueThreshold", {
                  value: num(alert.value),
                  threshold: num(alert.threshold),
                })
              : t("alerts.value", { value: num(alert.value) })}
        </p>
      )}
      {(alert.matched ?? []).length > 0 && (
        <p className="break-words">
          {t("alerts.matched", { list: alert.matched!.map((m) => m.text).join("; ") })}
        </p>
      )}
      {alert.condition === "node_unknown_executable" && <UnknownFiles name={alert.subject.name} />}
    </>
  );
}

/** 경보를 조치할 화면. 대상 화면 안에 그 일을 하는 구획이 있으면 거기로 */
function actionHref(alert: AlertView, canOpen: (to: string) => boolean): string {
  if (alert.condition === "os_security_updates" && canOpen("/patches")) return "/patches";
  const href = alertHref(alert.subject);
  return alert.condition === "node_unknown_executable" ? `${href}${EXEC_WATCH_LINK}` : href;
}

function AlertFinding({ alert }: { alert: AlertView }) {
  const { t } = useTranslation();
  const canOpen = useCanOpen();
  const text = (part: string) => t(`alertRunbook.${alert.condition}.${part}`, { defaultValue: "" });
  return (
    <Finding
      title={
        <>
          <SeverityBadge severity={alert.severity} />
          <span className="text-[15px] font-semibold break-keep" title={alert.rule_name}>
            {alertRuleTitle(t, alert.rule_name, alert.condition)}
          </span>
          <span className="font-mono text-xs">{subjectText(alert.subject)}</span>
        </>
      }
      meta={
        <>
          {t("diagnoseUi.since")} <Stamp time={new Date(alert.since)} />
        </>
      }
      evidence={<AlertEvidence alert={alert} />}
      cause={text("cause")}
      fix={fixSteps(text("fix"))}
      href={actionHref(alert, canOpen)}
      action={t("diagnoseUi.goTo", { name: subjectText(alert.subject) })}
    />
  );
}

/** 문제인 점검 하나(울리는 경보는 {@link AlertFinding}) */
function CheckFinding({ check }: { check: Check }) {
  const { t } = useTranslation();
  const fill = useFill();
  const tasks = useList("task");
  const id = check.id === "task_failure" && check.href?.split("task=")[1];
  const task = id ? tasks.data?.find((x) => x.id === id) : undefined;
  const failure = task && failureText(task, t);
  const fix = `diagnoseUi.fix.${check.detail_code}`;
  return (
    <Finding
      title={
        <>
          <StatusChip tone="danger">{t("diagnoseUi.state.problem")}</StatusChip>
          <span className="text-[15px] font-semibold break-keep">
            {failure ? failure.title : t(`diagnoseUi.check.${check.title_code}`)}
          </span>
          {check.at !== undefined && (
            <span className="text-xs text-muted-foreground">
              {t("diagnoseUi.occurred")} <Stamp time={new Date(check.at)} />
            </span>
          )}
        </>
      }
      evidence={
        <>
          <p className="break-keep">
            {fill(`diagnoseUi.detail.${check.detail_code}`, check.params)}
          </p>
          {check.text && (
            <p className="font-mono text-xs break-words whitespace-pre-wrap text-muted-foreground">
              {check.text}
            </p>
          )}
        </>
      }
      cause={failure?.cause}
      fix={failure ? failure.fix : fixSteps(t(fix, { defaultValue: "" }))}
      href={check.href}
    />
  );
}

/** "원인과 조치": 문제마다 하나씩. 문제가 없으면 그렇다고 말하고 다음에 할 일을 적는다. */
export function Conclusion({ data }: { data: Diagnosis }) {
  const { t } = useTranslation();
  const alerts = data.alerts ?? [];
  const ready = useFailureStrings(true);
  // 경보를 진단하는데 그 경보가 이미 풀렸으면 원인·조치 글만 보인다.
  const ended =
    data.condition !== undefined && !alerts.some((a) => alertKey(a) === data.target.id)
      ? data.condition
      : null;
  // 조건은 이미 맞고 지속 시간이 차기를 기다리는 경보는 풀린 것이 아니다(경보 대상의 이름은 "규칙 · 대상").
  const waiting = data.timeline.some(
    (e) =>
      e.title_code === "alert_pending" &&
      `${e.params?.rule} · ${e.params?.subject}` === data.target.name,
  );
  // 울리는 경보는 위의 경보로 이미 말한다(옛 서버는 `alerts`가 없으니 점검으로).
  const problems = data.checks.filter(
    (c) => c.state === "problem" && !(c.id === "firing_alerts" && alerts.length > 0),
  );
  const count = alerts.length + problems.length;
  if (!ready) return null;
  return (
    <section aria-labelledby="diagnose-conclusion" className="flex flex-col gap-2">
      <h2 id="diagnose-conclusion" className="text-base font-semibold">
        {t("diagnoseUi.conclusion")}
      </h2>
      {ended && (
        <p className="text-sm break-keep text-muted-foreground">
          {t(waiting ? "diagnoseUi.waiting" : "diagnoseUi.ended")}
        </p>
      )}
      {count === 0 && !ended ? (
        <p className="rounded-md border bg-muted/40 p-3 text-sm break-keep">
          {t("diagnoseUi.allOk")}
        </p>
      ) : (
        <ul className="flex flex-col gap-3">
          {alerts.map((a) => (
            <AlertFinding key={alertKey(a)} alert={a} />
          ))}
          {ended && (
            <Finding
              title={
                <span className="text-[15px] font-semibold break-keep">
                  {alertRuleTitle(t, data.target.name, ended)}
                </span>
              }
              cause={t(`alertRunbook.${ended}.cause`, { defaultValue: "" })}
              fix={fixSteps(t(`alertRunbook.${ended}.fix`, { defaultValue: "" }))}
            />
          )}
          {problems.map((c) => (
            <CheckFinding key={c.id} check={c} />
          ))}
        </ul>
      )}
    </section>
  );
}
