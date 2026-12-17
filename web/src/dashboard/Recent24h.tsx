import { cn } from "cn";
import { AlertTriangle, CheckCircle2, CircleAlert, Info } from "lucide-react";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useAlertHistory, useAlerts } from "@/alerts/alerts";
import { useList } from "@/api/live";
import { alertRuleTitle, shortReason } from "@/dashboard/attentionItems";
import { type RecentRow, recentRows } from "@/dashboard/recent";
import { formatStamp } from "@/lib/format";
import { failureTitle } from "@/tasks/failures/failure";
import { useFailureStrings } from "@/tasks/failures/strings";
import { useTaskHref } from "@/tasks/taskLink";
import { useTargetLookup } from "@/tasks/TaskTable";
import { taskTarget } from "@/tasks/target";
import { describeTask } from "@/tasks/tasks";

/** 보이는 줄 수(나머지는 활동 화면) — 왼쪽 "지금 처리할 것"과 높이가 비슷하게 */
const SHOWN = 5;

const ICON: Record<RecentRow["tone"], typeof Info> = {
  danger: CircleAlert,
  warning: AlertTriangle,
  info: Info,
};
const COLOR: Record<RecentRow["tone"], string> = {
  danger: "text-danger-fg",
  warning: "text-warning-fg",
  info: "text-muted-foreground",
};

/** 같은 24시간을 보는 활동 시간줄 */
const ACTIVITY = "/activity?period=24h";

/**
 * 홈 "지난 24시간"(계획 115, 설계 §1): 밤사이 일어난 일 — 실패 작업(대상이 지워진 것도), HA 복구, 본딩 포트 이상, 울렸다 풀린
 * 경보와 사건 — 을 새 것부터 한 줄씩. 저절로 풀린 것은 "→ 복구"를 붙이고 흐리게. 자료는 활동 화면(계획 110-8)과 같은 작업 목록과
 * 보낸 알림 기록(`/alerts/history`), 지금 울리는 경보다. 더 보기는 활동 화면의 같은 24시간.
 *
 * "마지막 접속 이후" 고르기는 아직 없다 — 서버가 사용자별 지난 로그인 시각을 갖지 않는다(계획 115 문서).
 */
export function Recent24h({ className }: { className?: string }) {
  const { t } = useTranslation();
  const tasks = useList("task");
  const nodes = useList("node");
  const alerts = useAlerts();
  const history = useAlertHistory("day");
  const lookup = useTargetLookup();
  const taskHref = useTaskHref();
  useFailureStrings((tasks.data ?? []).some((task) => task.status.failure));
  const now = Math.max(tasks.dataUpdatedAt, history.dataUpdatedAt, alerts.dataUpdatedAt);
  const rows = useMemo(
    () =>
      tasks.data
        ? recentRows({
            tasks: tasks.data,
            records: history.data?.records ?? [],
            active: alerts.data?.alerts ?? [],
            now,
            ruleTitle: (name, condition) => alertRuleTitle(t, name, condition),
          })
        : null,
    [tasks.data, history.data, alerts.data, now, t],
  );
  const byId = useMemo(() => new Map((tasks.data ?? []).map((x) => [x.id, x])), [tasks.data]);
  const nodeName = (id: string) => nodes.data?.find((n) => n.id === id)?.name;

  /** 줄의 글: 작업은 무엇을(실패면 짧은 원인까지), 경보는 규칙 · 대상 */
  const textOf = (row: RecentRow): { title: string; reason?: string } => {
    const task = row.task ? byId.get(row.task) : undefined;
    if (!task) return { title: row.title ?? "" };
    const title = describeTask(task, t, taskTarget(task, lookup).name, nodeName);
    const reason =
      task.status.state === "failed"
        ? (failureTitle(task, t) ?? shortReason(task.status.error ?? ""))
        : undefined;
    return { title, reason: reason || undefined };
  };

  return (
    <section
      aria-labelledby="home-recent"
      data-recent
      className={cn(
        "flex min-w-0 flex-col gap-1.5 rounded-xl border bg-card px-4 py-3 shadow-xs",
        className,
      )}
    >
      <div className="flex items-center gap-2">
        <h2 id="home-recent" className="text-sm font-semibold">
          {t("home.recent.title")}
        </h2>
        {rows && rows.length > 0 && (
          <span className="rounded-full bg-muted px-1.5 text-xs font-medium tabular-nums">
            {rows.length}
          </span>
        )}
        <Link
          to={ACTIVITY}
          className="ml-auto text-xs text-muted-foreground underline-offset-4 hover:underline"
        >
          {t("home.recent.all")}
        </Link>
      </div>
      {rows === null ? (
        <p className="text-sm text-muted-foreground">{t("common.loading")}</p>
      ) : rows.length === 0 ? (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <CheckCircle2 aria-hidden className="size-4 text-success-fg" />
          {t("home.recent.quiet")}
        </p>
      ) : (
        <ul className="flex flex-col">
          {rows.slice(0, SHOWN).map((row) => {
            const Icon = ICON[row.tone];
            const { title, reason } = textOf(row);
            const stamp = formatStamp(new Date(row.at));
            const full = [stamp, title, reason].filter(Boolean).join(" · ");
            return (
              <li
                key={row.id}
                data-recent-kind={row.kind}
                data-recovered={row.recovered || undefined}
                className={cn(
                  "flex min-h-8 items-center gap-2 text-sm",
                  row.recovered && "text-muted-foreground",
                )}
              >
                <time
                  dateTime={new Date(row.at).toISOString()}
                  title={stamp}
                  className="w-10 shrink-0 text-xs text-muted-foreground tabular-nums"
                >
                  {stamp.slice(11, 16)}
                </time>
                <Icon
                  aria-hidden
                  className={cn(
                    "size-3.5 shrink-0",
                    row.recovered ? "text-muted-foreground" : COLOR[row.tone],
                  )}
                />
                <Link
                  to={row.task ? taskHref(row.task) : "/alerts"}
                  title={full}
                  className="min-w-0 flex-1 truncate underline-offset-4 hover:underline"
                >
                  {title}
                  {reason && <span className="text-muted-foreground"> · {reason}</span>}
                </Link>
                {row.recovered && (
                  <span className="shrink-0 text-xs text-success-fg">
                    {t("home.recent.recovered")}
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {rows && rows.length > SHOWN && (
        <Link to={ACTIVITY} className="text-xs text-brand-fg underline-offset-4 hover:underline">
          {t("home.recent.more", { count: rows.length - SHOWN })}
        </Link>
      )}
    </section>
  );
}
