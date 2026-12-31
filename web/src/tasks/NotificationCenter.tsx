import { Check } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { AlertList, SeverityBadge } from "@/alerts/AlertList";
import { subjectText, useAlerts } from "@/alerts/alerts";
import { SEVERITIES } from "@/alerts/severity";
import { useList } from "@/api/live";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import type { Task } from "@/api/types";
import { ACTION_ICONS } from "@/components/icons";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { alertRuleTitle } from "@/dashboard/attentionItems";
import { errorMessage } from "@/i18n/errors";
import {
  chunkedSupported,
  loadServerUploads,
  type UploadItem,
  useUploads,
} from "@/storage/chunked";
import { useCalmRows } from "@/components/data-table/calm";
import { UploadProgress } from "@/storage/UploadProgress";
import { uuidTime } from "@/lib/format";
import { useNow } from "@/lib/useNow";
import { isActive, isRinging, setCenterOpen } from "@/tasks/center";
import { failureTitle } from "@/tasks/failures/failure";
import { useFailureStrings } from "@/tasks/failures/strings";
import { TaskErrorText } from "@/tasks/TaskErrorText";
import { AUTOMATIC, requesterKey, TASK_PERIODS, type TaskRow, useTaskRows } from "@/tasks/group";
import { useTaskHref } from "@/tasks/taskLink";
import { alertHref } from "@/tasks/target";
import { describeProgress, describeTask, trackTask } from "@/tasks/tasks";
import { newestFirst, TaskStateSlot, useTaskTarget } from "@/tasks/TaskTable";
import { type Notice, useNotices } from "@/tasks/unread";
import { retryLabel } from "@/tasks/retry";
import { useRetry } from "@/tasks/useRetry";

/** 최근(끝난) 작업을 몇 줄 보일지 — 같은 작업은 묶어 한 줄(계획 85-3) */
export const RECENT_LIMIT = 5;
/** 실패한 작업을 몇 줄 보일지(지난 24시간) */
export const FAILED_LIMIT = 5;
/** "실패" 칸이 보는 기간 */
export const FAILED_WINDOW_MS = 86_400_000;
/** 알림(눈여겨볼 일)을 몇 개 보일지 — 읽지 않은 것은 모두, 읽은 것은 이 수를 채울 때까지 */
export const NOTICE_LIMIT = 12;

const NO_ALERTS: never[] = [];

/** 진행률(바이트를 아는 단계만, 0–100) */
function percent(task: Task): number | null {
  const progress = task.status.progress;
  if (!progress || progress.total_bytes <= 0) {
    return null;
  }
  return Math.floor(
    (Math.min(progress.done_bytes, progress.total_bytes) * 100) / progress.total_bytes,
  );
}

/**
 * 작업·알림 센터의 본문(설계 §5.4): 맨 위에 **알림**(종의 숫자가 세는 눈여겨볼 일 — 실패한 작업·울리는 경보·내가 시킨 오래
 * 걸린 작업의 끝; 읽지 않은 것에 점, 줄마다 "읽음", 머리에 "모두 읽음" — 대시보드 2차), 그 아래 도는 Task(진행률), 최근에 끝난
 * Task(실패는 다시 하기), 활성 경보. 줄의 꼴은 고정이다: 고정 폭 자리의 상태 칩, 이름, 오른쪽 고정 열의 정확한 시각. 데이터는
 * 이미 받는 `useList("task")`와 `useAlerts()`다. 서랍이 열려 있을 때만 그린다.
 */
export function NotificationCenter() {
  const { t } = useTranslation();
  const tasks = useList("task");
  const alerts = useAlerts();
  const all = useMemo(() => newestFirst(tasks.data ?? []), [tasks.data]);
  const running = all.filter(isActive);
  // 조각 업로드(계획 77-8): 올리는 것과 끝난 것(닫을 때까지)
  const uploads = useUploads();
  const nodes = useList("node");
  const principal = useOptionalPrincipal();
  const serving = principal?.node?.id;
  const notices = useNotices(
    tasks.data ?? NO_ALERTS,
    alerts.data?.alerts ?? NO_ALERTS,
    principal?.user ?? "",
    tasks.isSuccess,
  );
  // 읽지 않은 것은 모두, 읽은 것은 남는 자리만큼(새것부터)
  const shownNotices = [
    ...notices.unread,
    ...notices.all
      .filter((n) => !notices.isUnread(n))
      .slice(0, Math.max(0, NOTICE_LIMIT - notices.unread.length)),
  ].sort((a, b) => b.at - a.at);
  const chunked = chunkedSupported(nodes.data, serving);
  // 탭을 닫았다 왔으면 서버에 남은 내 업로드를 "같은 파일 골라 이어 올리기"로 보인다.
  useEffect(() => {
    if (chunked) {
      void loadServerUploads();
    }
  }, [chunked]);
  const onTask = (task: Task, up: UploadItem) =>
    trackTask(task, t("tasks.op.volume-import", { target: up.name }));
  // 작업이 1초마다 드나들어도 서랍이 떨리지 않게(계획 85 — `data-table/calm.ts`): 줄의 드나듦은 차분한 간격으로, 서랍을
  // 읽는 동안은 끼우지 않고 "새 작업 n개 보기"로 알린다. 줄은 늘 새 작업 자료로 그린다 — 끝난 작업은 "진행 중" 목록에
  // 잠깐 남아도 제 끝 상태(성공·실패)로 보이고, 그동안 "최근"에는 두 번 나오지 않는다.
  const [box, setBox] = useState<HTMLDivElement | null>(null);
  const taskId = (task: Task) => task.id;
  const byId = useMemo(() => new Map(all.map((task) => [task.id, task])), [all]);
  // 서랍은 포커스를 안에 가둔다 — 포커스가 아니라 만진 지 얼마 안 됐는지만 "읽는 중"으로 본다
  const calmOptions = { root: box, resolve: (id: string) => byId.get(id), focus: false };
  const runningRows = useCalmRows(running, taskId, "", box, calmOptions);
  // "실패(24시간)"의 지금(서랍을 열어 둔 동안 1분마다)
  const now = useNow(60_000);
  const inRunning = new Set(runningRows.rows.map(taskId));
  // 차례: 진행 중 → 실패(24시간) → 최근(묶어 5줄, 계획 85-3) — 성공 줄 여럿이 실패보다 먼저 나오지 않는다
  const failedAll = all.filter(
    (task) =>
      task.status.state === "failed" &&
      !inRunning.has(task.id) &&
      now - (task.status.finished_at ?? uuidTime(task.id).getTime()) <= FAILED_WINDOW_MS,
  );
  const failedRows = useCalmRows(failedAll.slice(0, FAILED_LIMIT), taskId, "", box, calmOptions);
  // "최근"에는 실패 칸의 작업(24시간 안의 실패 — 칸에 다 보이지 않아도)이 다시 나오지 않는다. 그보다 오래된 실패는 최근에 남는다.
  const inFailed = new Set([...failedAll, ...failedRows.rows].map(taskId));
  // 묶음 줄의 id는 그리기마다 같다(`useTaskRows` — 묶음이 자라거나 꼬리를 잃어도)
  const recentAll = useTaskRows(
    all.filter((task) => !isActive(task) && !inRunning.has(task.id) && !inFailed.has(task.id)),
    true,
    NO_EXPANDED,
  );
  const recentRows = useCalmRows(recentAll.slice(0, RECENT_LIMIT), rowId, "", box, {
    ...calmOptions,
    resolve: (id: string) => {
      const task = byId.get(id);
      return task ? { id, tasks: [task] } : undefined;
    },
  });
  // 수와 빈 문장은 그려진 목록에서 센다(끝난 작업을 진행 중으로 세지 않는다)
  const runningCount = runningRows.rows.filter(isActive).length;
  const pending =
    runningRows.pending.length + failedRows.pending.length + recentRows.pending.length;
  const showPending = () => {
    runningRows.flush();
    failedRows.flush();
    recentRows.flush();
  };
  const active = useMemo(
    () =>
      [...(alerts.data?.alerts ?? [])].sort(
        (a, b) => SEVERITIES.indexOf(a.severity) - SEVERITIES.indexOf(b.severity),
      ),
    [alerts.data],
  );
  return (
    // 안의 링크를 누르면 서랍을 닫고 그 화면으로 간다.
    <div
      ref={setBox}
      className="flex min-h-0 flex-1 flex-col gap-5 overflow-y-auto px-4 pb-4 [scrollbar-gutter:stable]"
      onClick={(e) => {
        if (e.target instanceof Element && e.target.closest("a")) {
          setCenterOpen(false);
        }
      }}
    >
      {uploads.length > 0 && (
        <Section id="center-uploads" title={t("center.uploads", { n: uploads.length })}>
          <ul aria-labelledby="center-uploads" className="flex flex-col divide-y">
            {uploads.map((up) => (
              <li key={up.key} className="py-2">
                <UploadProgress item={up} onTask={onTask} compact />
              </li>
            ))}
          </ul>
        </Section>
      )}
      <Section
        id="center-notices"
        title={t("center.notices", { n: notices.unread.length })}
        aside={
          <button
            type="button"
            disabled={notices.unread.length === 0}
            onClick={notices.markAllRead}
            className="rounded text-xs font-medium text-brand underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring disabled:text-muted-foreground disabled:no-underline"
          >
            {t("center.markAllRead")}
          </button>
        }
      >
        {shownNotices.length === 0 ? (
          <Empty>{t("center.noNotices")}</Empty>
        ) : (
          <NoticeItems
            notices={shownNotices}
            isUnread={notices.isUnread}
            onRead={notices.markRead}
          />
        )}
      </Section>
      <Section
        id="center-running"
        title={t("center.running", { n: runningCount })}
        aside={
          pending > 0 && (
            <button
              type="button"
              onClick={showPending}
              className="rounded text-xs font-medium text-brand underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
            >
              {t("center.pending", { count: pending })}
            </button>
          )
        }
      >
        {runningRows.rows.length === 0 ? (
          <Empty>{t("center.noRunning")}</Empty>
        ) : (
          <TaskItems rows={runningRows.rows.map(single)} labelledBy="center-running" />
        )}
      </Section>
      <Section
        id="center-failed"
        title={t("center.failedRecent", { n: failedAll.length })}
        aside={
          failedAll.length > 0 && (
            <Link
              to="/tasks?status=failed&period=24h"
              className="rounded text-xs font-medium text-brand underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
            >
              {t("center.allFailed")}
            </Link>
          )
        }
      >
        {failedRows.rows.length === 0 ? (
          <Empty>{t("center.noFailed")}</Empty>
        ) : (
          <TaskItems rows={failedRows.rows.map(single)} labelledBy="center-failed" />
        )}
      </Section>
      <Section id="center-recent" title={t("center.recent")}>
        {recentRows.rows.length === 0 ? (
          <Empty>{t("center.noRecent")}</Empty>
        ) : (
          <TaskItems rows={recentRows.rows} labelledBy="center-recent" />
        )}
        <Link to="/tasks" className="text-sm text-brand underline-offset-4 hover:underline">
          {t("center.allTasks")}
        </Link>
      </Section>
      <Section
        id="center-alerts"
        title={t("center.alerts", { n: active.filter(isRinging).length })}
      >
        {alerts.isError ? (
          <Empty>{errorMessage(t, alerts.error)}</Empty>
        ) : alerts.data ? (
          <AlertList alerts={active} compact label={t("alerts.active")} subjectHref={alertHref} />
        ) : (
          <Empty>{t("common.loading")}</Empty>
        )}
        <Link to="/alerts" className="text-sm text-brand underline-offset-4 hover:underline">
          {t("alerts.viewAll")}
        </Link>
      </Section>
    </div>
  );
}

function Section({
  id,
  title,
  aside,
  children,
}: {
  id: string;
  title: string;
  /** 제목 줄 오른쪽(자리를 따로 차지하지 않는다) */
  aside?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section aria-labelledby={id} className="flex flex-col gap-2">
      <div className="flex h-4 items-center justify-between gap-2">
        <h3 id={id} className="text-xs font-medium text-muted-foreground tabular-nums">
          {title}
        </h3>
        {aside}
      </div>
      {children}
    </section>
  );
}

function Empty({ children }: { children: React.ReactNode }) {
  return <p className="text-sm text-muted-foreground">{children}</p>;
}

/**
 * 알림 목록(종의 숫자가 세는 것): 읽지 않은 것은 앞에 점과 굵은 글. 줄을 누르면(그 작업의 상세 서랍·경보 대상 화면) 읽은 것이
 * 되고, 가지 않고 읽음만 표시하려면 줄 끝의 ✓. 자리는 고정이다 — 점 자리 · 종류 칩 · 글 · 시각 · ✓ 자리.
 */
function NoticeItems({
  notices,
  isUnread,
  onRead,
}: {
  notices: Notice[];
  isUnread(notice: Notice): boolean;
  onRead(notice: Notice): void;
}) {
  const { t } = useTranslation();
  const target = useTaskTarget();
  const taskHref = useTaskHref();
  const nodes = useList("node");
  const nodeName = (id: string) => nodes.data?.find((n) => n.id === id)?.name;
  return (
    <ul aria-labelledby="center-notices" className="flex flex-col divide-y">
      {notices.map((notice) => {
        const unread = isUnread(notice);
        const label = notice.task
          ? describeTask(notice.task, t, target(notice.task).name, nodeName)
          : `${alertRuleTitle(t, notice.alert!.rule_name, notice.alert!.condition)} · ${subjectText(notice.alert!.subject)}`;
        const to = notice.task ? taskHref(notice.task.id) : alertHref(notice.alert!.subject);
        return (
          <li
            key={notice.id}
            data-notice={notice.kind}
            data-unread={unread ? "" : undefined}
            className="grid grid-cols-[0.5rem_auto_minmax(0,1fr)_auto_1.5rem] items-center gap-x-2 py-2"
          >
            <span aria-hidden className={unread ? "size-2 rounded-full bg-brand" : "size-2"} />
            {notice.kind === "alert" ? (
              <SeverityBadge severity={notice.alert!.severity} />
            ) : (
              <StatusChip tone={notice.kind === "task-failed" ? "danger" : "success"}>
                {t(notice.kind === "task-failed" ? "tasks.state.failed" : "center.finished")}
              </StatusChip>
            )}
            <Link
              to={to}
              title={label}
              onClick={() => onRead(notice)}
              className={
                "min-w-0 truncate text-sm underline-offset-4 hover:underline " +
                (unread ? "font-semibold" : "text-muted-foreground")
              }
            >
              {unread && <span className="sr-only">{t("center.unreadMark")} </span>}
              {label}
            </Link>
            <Stamp time={new Date(notice.at)} className="text-xs text-muted-foreground" />
            {unread ? (
              <button
                type="button"
                aria-label={t("center.markReadNamed", { label })}
                title={t("center.markRead")}
                onClick={() => onRead(notice)}
                className="flex size-6 items-center justify-center rounded text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
              >
                <Check aria-hidden className="size-3.5" />
              </button>
            ) : (
              <span />
            )}
          </li>
        );
      })}
    </ul>
  );
}

const NO_EXPANDED: ReadonlySet<string> = new Set();
const single = (task: Task): TaskRow => ({ id: task.id, tasks: [task] });
const rowId = (row: TaskRow) => row.id;

/**
 * Task 목록: 상태 칩, 상세 서랍을 여는 설명, 진행률, 시각과 오류(2줄 + 펼침), 실패한 전원·백업 작업의 다시 하기. 묶인 줄(같은
 * 종류·요청자가 1분 안에 이어진 성공 — `group.ts`)은 "VM 시작 ×12 · 대상" 한 줄이고 누르면 작업 화면이 그 종류로 걸러 열린다.
 */
function TaskItems({ rows, labelledBy }: { rows: TaskRow[]; labelledBy: string }) {
  const now = useNow(60_000);
  const tasks = rows.map((row) => row.tasks[0]!);
  const { t } = useTranslation();
  const target = useTaskTarget();
  const taskHref = useTaskHref();
  const nodes = useList("node");
  const { of, retry, busy } = useRetry();
  // 실패 원인 사전(계획 77-2): 원인 코드가 있는 실패가 보일 때만 받는다.
  useFailureStrings(tasks.some((task) => task.status.failure));
  const nodeName = (id: string) => nodes.data?.find((n) => n.id === id)?.name;

  return (
    <ul aria-labelledby={labelledBy} className="flex flex-col divide-y">
      {rows.map((row) => {
        const task = row.tasks[0]!;
        const { name } = target(task);
        if (row.tasks.length > 1) {
          const kind = t(`tasks.kind.${task.spec.op.kind}`, { defaultValue: task.spec.op.kind });
          const names = [...new Set(row.tasks.map((one) => target(one).name))];
          const label = `${t("tasks.group.label", { kind, count: row.tasks.length })} · ${
            names.length === 1
              ? names[0]
              : t("tasks.group.targets", { first: names[0], count: names.length - 1 })
          }`;
          // 그 묶음만 열리게: 종류·요청자, 그리고 묶음의 가장 오래된 작업까지 드는 가장 짧은 기간
          const oldest = uuidTime(row.tasks.at(-1)!.id).getTime();
          const period = (Object.keys(TASK_PERIODS) as (keyof typeof TASK_PERIODS)[]).find(
            (p) => now - oldest <= TASK_PERIODS[p],
          );
          const query = new URLSearchParams({
            kind: task.spec.op.kind,
            requester: requesterKey(task) || AUTOMATIC,
            ...(period && { period }),
          });
          return (
            <li key={row.id} data-group="" className="py-2">
              <div className="grid grid-cols-[auto_minmax(0,1fr)_auto] items-start gap-x-2">
                <TaskStateSlot task={task} />
                <Link
                  to={`/tasks?${query.toString()}`}
                  className="min-w-0 font-medium break-words underline-offset-4 hover:underline"
                >
                  {label}
                </Link>
                <Stamp time={uuidTime(task.id)} className="pt-0.5 text-xs text-muted-foreground" />
              </div>
            </li>
          );
        }
        const label = describeTask(task, t, name, nodeName);
        const progress = describeProgress(task, t);
        const pct = percent(task);
        const again = of(task);
        const time = uuidTime(task.id);
        return (
          <li key={task.id} className="flex flex-col gap-1 py-2">
            {/* 고정 꼴: 상태 칩 자리(가장 긴 상태 글의 폭) · 이름 · 정확한 시각(고정 열) — 상태가 바뀌어도 밀리지 않는다 */}
            <div className="grid grid-cols-[auto_minmax(0,1fr)_auto] items-start gap-x-2">
              <TaskStateSlot task={task} />
              {/* 누르면 그 Task의 상세 서랍(계획 77). 이름은 자르지 않고 줄바꿈한다. */}
              <Link
                to={taskHref(task.id)}
                className="min-w-0 font-medium break-words underline-offset-4 hover:underline"
              >
                {label}
              </Link>
              <Stamp time={time} className="pt-0.5 text-xs text-muted-foreground" />
            </div>
            {pct !== null && (
              <div
                role="progressbar"
                aria-label={label}
                aria-valuemin={0}
                aria-valuemax={100}
                aria-valuenow={pct}
                className="h-1.5 overflow-hidden rounded-full bg-muted"
              >
                <div className="h-full bg-brand" style={{ width: `${pct}%` }} />
              </div>
            )}
            {progress && <span className="text-xs text-muted-foreground">{progress}</span>}
            {task.status.error && (
              <TaskErrorText
                text={task.status.error}
                summary={failureTitle(task, t)}
                warning={task.status.state === "succeeded"}
                subject={label}
              />
            )}
            {again && (
              <div className="flex items-center gap-2">
                <Button
                  variant="outline"
                  size="sm"
                  disabled={again.reason !== undefined || busy.has(task.id)}
                  aria-label={
                    again.fixFirst
                      ? t("center.retryAfterFixNamed", { label })
                      : t("center.retryNamed", { label })
                  }
                  onClick={(e) => void retry(task, again, e.currentTarget)}
                >
                  <ACTION_ICONS.retry />
                  {retryLabel(again, t)}
                </Button>
                {again.reason && (
                  <span className="text-xs text-muted-foreground">{t(again.reason)}</span>
                )}
              </div>
            )}
          </li>
        );
      })}
    </ul>
  );
}
