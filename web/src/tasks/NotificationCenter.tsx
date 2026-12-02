import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { AlertList } from "@/alerts/AlertList";
import { useAlerts } from "@/alerts/alerts";
import { SEVERITIES } from "@/alerts/severity";
import { useList } from "@/api/live";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import type { Task } from "@/api/types";
import { ACTION_ICONS } from "@/components/icons";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";
import {
  chunkedSupported,
  loadServerUploads,
  type UploadItem,
  useUploads,
} from "@/storage/chunked";
import { useCalmRows } from "@/components/data-table/calm";
import { UploadProgress } from "@/storage/UploadProgress";
import { formatTime, uuidTime } from "@/lib/format";
import { isActive, isRinging, setCenterOpen } from "@/tasks/center";
import { failureTitle } from "@/tasks/failures/failure";
import { useFailureStrings } from "@/tasks/failures/strings";
import { TaskErrorText } from "@/tasks/TaskErrorText";
import { useTaskHref } from "@/tasks/taskLink";
import { alertHref } from "@/tasks/target";
import { describeProgress, describeTask, trackTask } from "@/tasks/tasks";
import { newestFirst, TaskStateBadge, useTaskTarget } from "@/tasks/TasksPage";
import { retryLabel } from "@/tasks/retry";
import { useRetry } from "@/tasks/useRetry";

/** 최근(끝난) Task를 몇 개 보일지 */
export const RECENT_LIMIT = 10;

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
 * 작업·알림 센터의 본문(설계 §5.4): 도는 Task(진행률), 최근에 끝난 Task(실패는 다시 하기), 활성 경보. 데이터는 이미
 * 받는 `useList("task")`와 `useAlerts()`다. 서랍이 열려 있을 때만 그린다.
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
  const serving = useOptionalPrincipal()?.node?.id;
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
  const inRunning = new Set(runningRows.rows.map(taskId));
  const recentRows = useCalmRows(
    all.filter((task) => !isActive(task) && !inRunning.has(task.id)).slice(0, RECENT_LIMIT),
    taskId,
    "",
    box,
    calmOptions,
  );
  // 수와 빈 문장은 그려진 목록에서 센다(끝난 작업을 진행 중으로 세지 않는다)
  const runningCount = runningRows.rows.filter(isActive).length;
  const pending = runningRows.pending.length + recentRows.pending.length;
  const showPending = () => {
    runningRows.flush();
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
          <TaskItems tasks={runningRows.rows} labelledBy="center-running" />
        )}
      </Section>
      <Section id="center-recent" title={t("center.recent")}>
        {recentRows.rows.length === 0 ? (
          <Empty>{t("center.noRecent")}</Empty>
        ) : (
          <TaskItems tasks={recentRows.rows} labelledBy="center-recent" />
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

/** Task 목록: 상태 칩, 상세 서랍을 여는 설명, 진행률, 시각과 오류(2줄 + 펼침), 실패한 전원·백업 작업의 다시 하기 */
function TaskItems({ tasks, labelledBy }: { tasks: Task[]; labelledBy: string }) {
  const { t, i18n } = useTranslation();
  const target = useTaskTarget();
  const taskHref = useTaskHref();
  const nodes = useList("node");
  const { of, retry, busy } = useRetry();
  // 실패 원인 사전(계획 77-2): 원인 코드가 있는 실패가 보일 때만 받는다.
  useFailureStrings(tasks.some((task) => task.status.failure));
  const nodeName = (id: string) => nodes.data?.find((n) => n.id === id)?.name;

  return (
    <ul aria-labelledby={labelledBy} className="flex flex-col divide-y">
      {tasks.map((task) => {
        const { name } = target(task);
        const label = describeTask(task, t, name, nodeName);
        const progress = describeProgress(task, t);
        const pct = percent(task);
        const again = of(task);
        const time = uuidTime(task.id);
        return (
          <li key={task.id} className="flex flex-col gap-1 py-2">
            <div className="flex items-start gap-2">
              <TaskStateBadge task={task} />
              {/* 누르면 그 Task의 상세 서랍(계획 77). 이름은 자르지 않고 줄바꿈한다. */}
              <Link
                to={taskHref(task.id)}
                className="min-w-0 font-medium break-words underline-offset-4 hover:underline"
              >
                {label}
              </Link>
              <time
                dateTime={time.toISOString()}
                className="ml-auto shrink-0 text-xs text-muted-foreground tabular-nums"
              >
                {formatTime(time, i18n.language)}
              </time>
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
