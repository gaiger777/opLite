import { cn } from "cn";
import { AlertTriangle, CheckCircle2, CircleAlert, Info } from "lucide-react";
import { ToggleGroup } from "radix-ui";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useAlertHistory, useAlerts } from "@/alerts/alerts";
import { useList } from "@/api/live";
import { usePrincipal } from "@/auth/AuthProvider";
import { alertRuleTitle, shortReason } from "@/dashboard/attentionItems";
import { RECENT_WINDOW_MS, type RecentRow, recentRows } from "@/dashboard/recent";
import { formatStamp } from "@/lib/format";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { useNow } from "@/lib/useNow";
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
/** 지난 접속이 하루보다 오래면 활동은 7일(활동·알림 기록이 고를 수 있는 가장 긴 기간) */
const ACTIVITY_WEEK = "/activity?period=7d";
const WEEK_MS = 7 * RECENT_WINDOW_MS;

/** 창 고르기: 지난 24시간 또는 마지막 접속(그 앞 로그인) 이후. 사용자마다 기억한다(`{user}.home.recent.since`). */
type Since = "24h" | "login";
const SINCE_PREF = "home.recent.since";

/**
 * 홈 "지난 24시간"(계획 115, 설계 §1): 밤사이 일어난 일 — 실패 작업(대상이 지워진 것도), HA 복구, 본딩 포트 이상, 울렸다 풀린
 * 경보와 사건 — 을 새 것부터 한 줄씩. 저절로 풀린 것은 "→ 복구"를 붙이고 흐리게. 자료는 활동 화면(계획 110-8)과 같은 작업 목록과
 * 보낸 알림 기록(`/alerts/history`), 지금 울리는 경보다. 더 보기는 활동 화면의 같은 24시간.
 *
 * 서버가 그 앞 로그인 때(`whoami.previous_login_at`)를 알려 주면 머리에 "24시간 | 접속 이후" 고르기가 나온다. 접속 이후는 그 때부터
 * 다(알림 기록과 활동이 7일까지라 7일보다 오래면 7일에서 자른다).
 */
export function Recent24h({ className }: { className?: string }) {
  const { t } = useTranslation();
  const me = usePrincipal();
  const [choice, setChoice] = useState<Since>(() =>
    readUserPref(me.user, SINCE_PREF) === "login" ? "login" : "24h",
  );
  const lastLogin = me.previous_login_at === undefined ? undefined : me.previous_login_at * 1000;
  const mode: Since = choice === "login" && lastLogin !== undefined ? "login" : "24h";
  const choose = (v: string) => {
    if (v !== "24h" && v !== "login") return;
    writeUserPref(me.user, SINCE_PREF, v);
    setChoice(v);
  };
  const tasks = useList("task");
  const nodes = useList("node");
  const alerts = useAlerts();
  const wall = useNow(60_000);
  const long = mode === "login" && lastLogin !== undefined && lastLogin < wall - RECENT_WINDOW_MS;
  const history = useAlertHistory(long ? "week" : "day");
  const lookup = useTargetLookup();
  const taskHref = useTaskHref();
  useFailureStrings((tasks.data ?? []).some((task) => task.status.failure));
  const now = Math.max(tasks.dataUpdatedAt, history.dataUpdatedAt, alerts.dataUpdatedAt);
  const since =
    mode === "login" && lastLogin !== undefined
      ? Math.max(lastLogin, now - WEEK_MS)
      : now - RECENT_WINDOW_MS;
  const activity = long ? ACTIVITY_WEEK : ACTIVITY;
  const rows = useMemo(
    () =>
      tasks.data
        ? recentRows({
            tasks: tasks.data,
            records: history.data?.records ?? [],
            active: alerts.data?.alerts ?? [],
            now,
            since,
            ruleTitle: (name, condition) => alertRuleTitle(t, name, condition),
          })
        : null,
    [tasks.data, history.data, alerts.data, now, since, t],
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
        <h2
          id="home-recent"
          className="text-sm font-semibold"
          title={
            mode === "login" && lastLogin !== undefined
              ? t("home.recent.lastLoginAt", { at: formatStamp(new Date(lastLogin)) })
              : undefined
          }
        >
          {t(mode === "login" ? "home.recent.titleLogin" : "home.recent.title")}
        </h2>
        {rows && rows.length > 0 && (
          <span className="rounded-full bg-muted px-1.5 text-xs font-medium tabular-nums">
            {rows.length}
          </span>
        )}
        {lastLogin !== undefined && (
          <ToggleGroup.Root
            type="single"
            value={mode}
            // 누른 것을 다시 누르면 빈 값이 온다. 창은 늘 하나다.
            onValueChange={choose}
            aria-label={t("home.recent.since")}
            className="ml-auto inline-flex w-fit shrink-0 rounded-md border p-0.5"
          >
            {(["24h", "login"] as const).map((v) => (
              <ToggleGroup.Item
                key={v}
                value={v}
                className="rounded-sm px-1.5 py-0.5 text-xs whitespace-nowrap text-muted-foreground outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring data-[state=on]:bg-muted data-[state=on]:font-medium data-[state=on]:text-foreground"
              >
                {t(`home.recent.sinceOptions.${v}`)}
              </ToggleGroup.Item>
            ))}
          </ToggleGroup.Root>
        )}
        <Link
          to={activity}
          className={cn(
            "shrink-0 text-xs text-muted-foreground underline-offset-4 hover:underline",
            lastLogin === undefined && "ml-auto",
          )}
        >
          {t("home.recent.all")}
        </Link>
      </div>
      {rows === null ? (
        <p className="text-sm text-muted-foreground">{t("common.loading")}</p>
      ) : rows.length === 0 ? (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <CheckCircle2 aria-hidden className="size-4 text-success-fg" />
          {t(mode === "login" ? "home.recent.quietLogin" : "home.recent.quiet")}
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
        <Link to={activity} className="text-xs text-brand-fg underline-offset-4 hover:underline">
          {t("home.recent.more", { count: rows.length - SHOWN })}
        </Link>
      )}
    </section>
  );
}
