import { hashKey, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { ListChecks } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";

import { listKey, useList } from "@/api/live";
import type { Task } from "@/api/types";
import { useCalmRows } from "@/components/data-table/calm";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { PendingRows } from "@/components/data-table/PendingRows";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Checkbox } from "@/components/ui/checkbox";
import { Pager, usePage } from "@/components/Pager";
import { Label } from "@/components/ui/label";
import { formatStamp, formatTime, uuidTime } from "@/lib/format";
import { failureTitle } from "@/tasks/failures/failure";
import { useFailureStrings } from "@/tasks/failures/strings";
import { TaskErrorText } from "@/tasks/TaskErrorText";
import { requesterName, useTaskHref } from "@/tasks/taskLink";
import { type Named, type TargetLookup, taskTarget } from "@/tasks/target";
import { describeDetail, describeProgress, describeTask } from "@/tasks/tasks";

/** 한 페이지에 보일 Task 수. API에 페이지 나누기가 없어 모두 받아 화면에서 나눈다. */
export const TASK_PAGE_SIZE = 50;

/** Task 상태의 색. 도는 Task는 점이 깜박인다. */
export const TASK_TONE: Record<Task["status"]["state"], StatusTone> = {
  pending: "neutral",
  running: "info",
  succeeded: "success",
  failed: "danger",
};

export function TaskStateBadge({ task }: { task: Task }) {
  const { t } = useTranslation();
  const state = task.status.state;
  return (
    <StatusChip tone={TASK_TONE[state]} busy={state === "running"}>
      {t(`tasks.state.${state}`)}
    </StatusChip>
  );
}

const STATES: Task["status"]["state"][] = ["pending", "running", "succeeded", "failed"];

/**
 * 상태 칩의 고정 자리(대시보드 2차 — 사용자: "성공 ↔ 진행 중으로 바뀌면 옆 글이 밀려 어지럽다"): 자리의 폭은 가장 긴 상태 글
 * ("진행 중"·"Succeeded")의 폭이다 — 네 글을 같은 칸에 보이지 않게 겹쳐 두어 언어·글꼴과 상관없이 맞는다. 상태가 바뀌어도 옆의
 * 시각·이름은 움직이지 않는다.
 */
export function TaskStateSlot({ task }: { task: Task }) {
  const { t } = useTranslation();
  return (
    <span data-state-slot className="inline-grid shrink-0 justify-items-start">
      {STATES.map((state) => (
        <span
          key={state}
          aria-hidden
          // 글은 CSS로만 그린다(`attr`) — 자리 폭만 만들고 줄의 글(`textContent`)·읽어 주기에는 들지 않는다
          data-label={t(`tasks.state.${state}`)}
          className="invisible col-start-1 row-start-1 inline-flex h-0 gap-1.5 overflow-hidden px-2 text-xs font-medium whitespace-nowrap before:size-1.5 before:shrink-0 after:content-[attr(data-label)]"
        />
      ))}
      <span className="col-start-1 row-start-1">
        <TaskStateBadge task={task} />
      </span>
    </span>
  );
}

/**
 * 정확한 시각(대시보드 2차 — "방금" 대신): `12-02 20:41:07`, 숫자 폭이 같아 줄마다 나란하다. 올리면 해·시간대까지. 시간이
 * 흘러도 글이 바뀌지 않는다.
 */
export function Stamp({ time, className }: { time: Date; className?: string }) {
  const { i18n } = useTranslation();
  return (
    <time
      dateTime={time.toISOString()}
      title={formatTime(time, i18n.language)}
      className={cn("inline-grid justify-items-end whitespace-nowrap tabular-nums", className)}
    >
      {/* 열 폭은 해가 붙은 꼴(`2025-12-31 23:59:59`)에 맞춘다 — 새해 앞뒤로 줄마다 꼴이 달라도 시각 열이 나란하다 */}
      <span
        aria-hidden
        data-label="0000-00-00 00:00:00"
        className="invisible col-start-1 row-start-1 h-0 overflow-hidden after:content-[attr(data-label)]"
      />
      <span className="col-start-1 row-start-1">{formatStamp(time)}</span>
    </time>
  );
}

/**
 * 대상 이름을 찾을 그 밖의 목록(계획 77): 이미 받은 것만 쓴다(이 때문에 새로 읽지 않는다 — 없으면 서버가 단 이름 레이블).
 * 감시 목록(`listKey`)과 화면이 읽는 보기 목록 모두 `{ items }`다.
 */
const CACHED_LISTS: { key: readonly unknown[]; kind: string }[] = [
  { key: listKey("network"), kind: "network" },
  { key: listKey("storage-pool"), kind: "storage-pool" },
  { key: listKey("backup-job"), kind: "backup-job" },
  { key: listKey("ha-group"), kind: "ha-group" },
  { key: ["backup-stores"], kind: "backup-store" },
  { key: ["apply-sets"], kind: "apply-set" },
  { key: ["vm-exports"], kind: "vm-export" },
  { key: ["certificates"], kind: "certificate" },
  { key: ["vmware-migrations"], kind: "vmware-migration" },
  { key: ["dr-plans"], kind: "recovery-plan" },
  { key: ["remotes"], kind: "remote" },
  // 옛 Task(요청자 이름 레이블 없음)의 요청자
  { key: ["users"], kind: "user" },
];
const CACHED_HASHES = new Set(CACHED_LISTS.map((c) => hashKey(c.key)));

/** 이미 받은 그 밖의 목록에서 id → 이름·종류. 그 목록이 바뀌면 다시 만든다. */
function useCachedNames(): Map<string, Named> {
  const queryClient = useQueryClient();
  const [tick, setTick] = useState(0);
  useEffect(
    () =>
      queryClient.getQueryCache().subscribe((event) => {
        if (event.type === "updated" && CACHED_HASHES.has(event.query.queryHash)) {
          setTick((n) => n + 1);
        }
      }),
    [queryClient],
  );
  return useMemo(() => {
    void tick;
    const names = new Map<string, Named>();
    for (const { key, kind } of CACHED_LISTS) {
      const items = queryClient.getQueryData<{ items?: unknown }>(key)?.items;
      if (!Array.isArray(items)) {
        continue;
      }
      for (const item of items as { id?: unknown; name?: unknown }[]) {
        if (typeof item?.id === "string" && typeof item.name === "string") {
          names.set(item.id, { name: item.name, kind });
        }
      }
    }
    return names;
  }, [queryClient, tick]);
}

/** Task 대상을 찾을 목록(`taskTarget`·`relatedLinks`). 이미 받은 목록으로 찾는다. */
export function useTargetLookup(): TargetLookup {
  const vms = useList("vm");
  const nodes = useList("node");
  const volumes = useList("volume");
  const backups = useList("backup");
  const imports = useList("vm-import");
  const named = useCachedNames();
  return useMemo(
    () => ({
      vm: new Map(vms.data?.map((v) => [v.id, v])),
      volume: new Map(volumes.data?.map((v) => [v.id, v])),
      backup: new Map(backups.data?.map((b) => [b.id, b])),
      import: new Map(imports.data?.map((i) => [i.id, i])),
      node: new Map(nodes.data?.map((n) => [n.id, n])),
      named,
    }),
    [vms.data, volumes.data, backups.data, imports.data, nodes.data, named],
  );
}

/** Task 대상의 이름과 화면(`taskTarget`). 이미 받은 목록으로 찾는다. */
export function useTaskTarget() {
  const lookup = useTargetLookup();
  return useMemo(() => (task: Task) => taskTarget(task, lookup), [lookup]);
}

/**
 * Task 표. VM 화면의 작업 탭도 쓴다. `labelledBy`는 표의 이름이 될 제목의 id, `empty`는 보일 Task가
 * 없을 때의 문장이다.
 */
export function TaskTable({
  tasks,
  labelledBy,
  empty,
  keys = false,
  compact = false,
  live,
}: {
  /** 거짓이면 표가 줄을 받은 그대로 그린다(바깥에서 차분하게 만든 줄 — 작업 화면) */
  live?: boolean;
  tasks: Task[];
  labelledBy?: string;
  empty?: string;
  /** 화면의 주 목록이면 목록 단축키를 받는다. */
  keys?: boolean;
  /**
   * 좁은 카드(홈 위젯): 표 대신 짧은 목록 — 줄마다 모양이 같다(대시보드 2차): 첫 줄은 작업 이름 한 줄(길면 말줄임, 올리면
   * 전체), 둘째 줄은 고정 폭 자리의 상태 칩 · 오류 한 줄(있으면) · 오른쪽 고정 열의 정확한 시각. 상태가 바뀌어도 아무것도
   * 밀리지 않는다. 노드·요청자·오류 전문은 상세 서랍에.
   */
  compact?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const lookup = useTargetLookup();
  const target = (task: Task) => taskTarget(task, lookup);
  const taskHref = useTaskHref();
  const nodes = useList("node");
  const nodeById = useMemo(() => new Map(nodes.data?.map((n) => [n.id, n])), [nodes.data]);
  // 실패 원인 사전(계획 77-2): 원인 코드가 있는 실패가 보일 때만 받는다.
  useFailureStrings(tasks.some((task) => task.status.failure));
  const timeOf = (task: Task) => {
    const time = uuidTime(task.id);
    return <time dateTime={time.toISOString()}>{formatTime(time, i18n.language)}</time>;
  };
  const all: Column<Task>[] = [
    {
      id: "time",
      header: t("tasks.time"),
      className: "whitespace-nowrap",
      cell: timeOf,
    },
    {
      // 작업 이름(누르면 상세 서랍), 기록 설명, 오류(2줄 + 펼침 — 좁은 폭·휴대폰 카드에도 보인다, 계획 77)
      id: "operation",
      header: t("tasks.operation"),
      // 긴 작업 이름·설명은 줄을 바꾼다(표 칸 기본은 한 줄 — 좁은 홈 카드에서 상태 열을 밀어내던 것, 계획 77-6)
      className: "whitespace-normal",
      cell: (task) => {
        const { name } = target(task);
        const label = describeTask(task, t, name, (id) => nodeById.get(id)?.name);
        const detail = describeDetail(task, t);
        const error = task.status.error;
        return (
          <div className="min-w-0 max-w-2xl">
            <Link
              to={taskHref(task.id)}
              className="font-medium break-words underline-offset-4 hover:underline"
            >
              {label}
            </Link>
            {compact && <span className="block text-xs text-muted-foreground">{timeOf(task)}</span>}
            {detail && <span className="block text-xs text-muted-foreground">{detail}</span>}
            {error && (
              <TaskErrorText
                text={error}
                summary={failureTitle(task, t)}
                warning={task.status.state === "succeeded"}
                subject={label}
                className="mt-0.5"
              />
            )}
          </div>
        );
      },
    },
    {
      id: "node",
      header: t("common.node"),
      priority: 2,
      cell: (task) => nodeById.get(task.spec.node)?.name ?? "—",
    },
    {
      id: "requester",
      header: t("tasks.requester"),
      priority: 3,
      className: "whitespace-nowrap",
      cell: (task) => requesterName(task, t, lookup.named),
    },
    {
      id: "state",
      header: t("common.state"),
      cell: (task) => {
        const progress = describeProgress(task, t);
        return (
          <>
            <TaskStateBadge task={task} />
            {progress && (
              <span className="ml-2 text-xs whitespace-nowrap text-muted-foreground">
                {progress}
              </span>
            )}
          </>
        );
      },
    },
  ];
  if (compact) {
    return tasks.length === 0 ? (
      <p className="text-sm text-muted-foreground">{empty ?? t("tasks.empty")}</p>
    ) : (
      <ul aria-labelledby={labelledBy} className="flex flex-col divide-y">
        {tasks.map((task) => {
          const label = describeTask(task, t, target(task).name, (id) => nodeById.get(id)?.name);
          const error = task.status.error;
          return (
            <li
              key={task.id}
              data-task-row
              className="grid min-w-0 grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-2 gap-y-1 py-2 first:pt-0 last:pb-0"
            >
              {/* 이름이 줄 전체를 쓴다(상태 칩·시각과 한 줄이면 좁은 기둥에서 이름이 몇 글자로 줄었다) — 늘 한 줄 */}
              <Link
                to={taskHref(task.id)}
                title={label}
                className="col-span-3 truncate text-sm font-medium underline-offset-4 hover:underline"
              >
                {label}
              </Link>
              <TaskStateSlot task={task} />
              {error ? (
                <span
                  title={error}
                  className={cn(
                    "truncate text-xs",
                    task.status.state === "succeeded" ? "text-warning-fg" : "text-danger-fg",
                  )}
                >
                  {failureTitle(task, t) ?? error}
                </span>
              ) : (
                <span />
              )}
              <Stamp time={uuidTime(task.id)} className="text-xs text-muted-foreground" />
            </li>
          );
        })}
      </ul>
    );
  }
  return (
    <DataTable
      id="tasks"
      rows={tasks}
      columns={all}
      rowId={(task) => task.id}
      empty={empty ?? t("tasks.empty")}
      labelledBy={labelledBy}
      keys={keys}
      live={live}
    />
  );
}

/** 최근 순으로 정렬한다(id가 UUIDv7이라 문자열 순서가 시간 순서다). */
export function newestFirst(tasks: Task[]): Task[] {
  return [...tasks].sort((a, b) => (a.id < b.id ? 1 : -1));
}

export function TasksPage() {
  const { t } = useTranslation();
  const tasks = useList("task");
  // 거르기는 주소(`?failed=1`)에 둔다 — 홈 건강 띠의 "실패한 작업" 칸이 이리로 온다.
  const [params, setParams] = useSearchParams();
  const failedOnly = params.get("failed") === "1";
  const shown = useMemo(
    () =>
      newestFirst(tasks.data ?? []).filter((task) => !failedOnly || task.status.state === "failed"),
    [tasks.data, failedOnly],
  );
  // 새 작업이 몇 초마다 맨 위에 생겨도 읽던 줄이 밀리지 않게(계획 85 — `data-table/calm.ts`): 쪽을 나누기 전의 목록을 차분하게
  // 만든다(쪽에서 밀려난 줄은 지워진 줄이 아니다). 표를 읽는 동안 온 작업은 "새 작업 n개 보기"로 알린다.
  const [area, setArea] = useState<HTMLDivElement | null>(null);
  const calm = useCalmRows(shown, (task) => task.id, String(failedOnly), area, { root: area });
  const pager = usePage(calm.rows, TASK_PAGE_SIZE, String(failedOnly));
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="tasks-title"
        nav="/tasks"
        help="tasks"
        intro={t("help.tasks.intro")}
        actions={
          <div className="flex items-center gap-2">
            <Checkbox
              id="failed-only"
              checked={failedOnly}
              onCheckedChange={(v) =>
                setParams(
                  (prev) => {
                    const next = new URLSearchParams(prev);
                    if (v === true) {
                      next.set("failed", "1");
                    } else {
                      next.delete("failed");
                    }
                    return next;
                  },
                  { replace: true },
                )
              }
            />
            <Label htmlFor="failed-only">{t("tasks.failedOnly")}</Label>
          </div>
        }
      />
      {tasks.isSuccess && tasks.data.length === 0 ? (
        <EmptyState
          icon={ListChecks}
          title={t("tasks.empty")}
          description={t("help.tasks.empty")}
          help="tasks.page"
        />
      ) : (
        <div ref={setArea} className="flex min-w-0 flex-col gap-2">
          <PendingRows
            label={
              calm.pending.length > 0 ? t("center.pending", { count: calm.pending.length }) : null
            }
            onShow={calm.flush}
          />
          <TaskTable
            tasks={pager.pageItems}
            labelledBy="tasks-title"
            keys
            live={false}
            empty={failedOnly ? t("tasks.emptyFailed") : undefined}
          />
        </div>
      )}
      <Pager {...pager} pageSize={TASK_PAGE_SIZE} total={calm.rows.length} />
    </div>
  );
}
