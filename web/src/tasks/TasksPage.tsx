import { hashKey, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { ChevronRight, ListChecks } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";

import { listKey, useList } from "@/api/live";
import type { Task } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import { useCalmRows } from "@/components/data-table/calm";
import { type Column, DataTable, useIsPhone } from "@/components/data-table/DataTable";
import { LogFilters, type LogStatus } from "@/components/data-table/LogFilters";
import { useTableState } from "@/components/data-table/state";
import { PendingRows } from "@/components/data-table/PendingRows";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { Stamp } from "@/components/Stamp";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { formatStamp, uuidTime } from "@/lib/format";
import { useDebounced } from "@/lib/useDebounced";
import { useNow } from "@/lib/useNow";
import { failureTitle } from "@/tasks/failures/failure";
import { useFailureStrings } from "@/tasks/failures/strings";
import {
  AUTOMATIC,
  formatElapsed,
  matchesFilter,
  matchesStatus,
  requesterKey,
  TASK_FILTER_KEYS,
  TASK_PERIODS,
  type TaskPeriod,
  type TaskRow,
  taskDuration,
  useTaskRows,
} from "@/tasks/group";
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
          // 글은 CSS로만 그린다(`attr`) — 자리 폭만 만들고 줄의 글(`textContent`)·읽어 주기에는 들지 않는다.
          // `min-w-max`: 넘침을 숨긴 격자 칸은 최소 폭이 0이라, 표가 열을 가장 좁게 잡으면(`w-px`) 자리가 실제 칩 폭으로 줄었다 —
          // 첫 "진행 중" 줄이 들어올 때 상태 열이 14px 넓어지던 것(리뷰 3)
          data-label={t(`tasks.state.${state}`)}
          className="invisible col-start-1 row-start-1 inline-flex h-0 min-w-max gap-1.5 overflow-hidden px-2 text-xs font-medium whitespace-nowrap before:size-1.5 before:shrink-0 after:content-[attr(data-label)]"
        />
      ))}
      <span className="col-start-1 row-start-1">
        <TaskStateBadge task={task} />
      </span>
    </span>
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
  const { t } = useTranslation();
  const lookup = useTargetLookup();
  const target = (task: Task) => taskTarget(task, lookup);
  const taskHref = useTaskHref();
  const nodes = useList("node");
  const nodeById = useMemo(() => new Map(nodes.data?.map((n) => [n.id, n])), [nodes.data]);
  // 실패 원인 사전(계획 77-2): 원인 코드가 있는 실패가 보일 때만 받는다.
  useFailureStrings(tasks.some((task) => task.status.failure));
  // 시각은 정확한 값으로(`2026-12-02 20:41:07` — 상대 낱말을 쓰지 않는다), 자릿수가 같아 열 폭이 흔들리지 않는다.
  // 표의 시각 열은 폭이 정해져 있다(자리를 따로 잡지 않는다)
  const timeOf = (task: Task) => <Stamp time={uuidTime(task.id)} />;
  const all: Column<Task>[] = [
    {
      id: "time",
      header: t("tasks.time"),
      className: "w-[8.5rem] whitespace-nowrap",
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

/** 작업 화면의 표 이름(저장 보기·열 설정) */
const TASKS_TABLE = "tasks";
/** 작업 화면 한 줄의 어림 높이(실패 줄은 원인 한 줄이 더 있다) — 창 높이에 맞춘 쪽(`pageSize="fit"`)이 넘치지 않게 */
/** 찾기 칸을 거르기 전에 기다리는 시간 */
const SEARCH_WAIT_MS = 250;
export const TASK_FIT = { rowHeight: 40, chrome: 400 };
/** 휴대폰 카드(두 줄)의 어림 높이 */
const TASK_FIT_PHONE = { rowHeight: 92, chrome: 520 };

/**
 * 작업(계획 85-3, 진단 §3.3 — 틀 T5 기록): 상태 칩(모두·진행 중·실패 n·내 것) + 거르기 줄(찾기·종류·노드·요청자·기간, "같은
 * 작업 묶기") + 상태가 맨 앞인 표(작업·노드·요청자·걸림·시각). 같은 종류·같은 요청자의 성공이 1분 안에 이어지면 한 줄로
 * 묶는다(`group.ts` — 웹에서만). 한 쪽 줄 수는 창 높이에 맞춘다. 거름은 모두 주소에 남는다(홈의 "실패한 작업"이
 * `?status=failed`로 온다 — 예전 `?failed=1`도 받는다).
 */
export function TasksPage() {
  const { t } = useTranslation();
  const principal = usePrincipal();
  const tasks = useList("task");
  const nodes = useList("node");
  const lookup = useTargetLookup();
  const taskHref = useTaskHref();
  const phone = useIsPhone();
  const state = useTableState(TASKS_TABLE, TASK_FILTER_KEYS);
  const [params, setParams] = useSearchParams();
  const legacyFailed = params.get("failed") === "1";
  // 예전 주소(`?failed=1`)는 새 상태 칩으로 옮긴다
  useEffect(() => {
    if (legacyFailed) {
      setParams(
        (prev) => {
          const next = new URLSearchParams(prev);
          next.delete("failed");
          next.set("status", "failed");
          return next;
        },
        { replace: true },
      );
    }
  }, [legacyFailed, setParams]);
  const status = state.get("status") || (legacyFailed ? "failed" : "");
  const grouped = state.get("group") !== "0";
  // 찾기는 치기를 멈춘 뒤에 거른다(글자마다 1300줄을 다시 거르고 표를 처음 쪽으로 되돌리지 않게)
  const q = useDebounced(state.q, SEARCH_WAIT_MS);
  const filter = {
    q,
    kind: state.get("kind"),
    node: state.get("node"),
    requester: state.get("requester"),
    period: state.get("period"),
  };
  const nodeById = useMemo(() => new Map(nodes.data?.map((n) => [n.id, n])), [nodes.data]);
  const nodeName = useCallback((id: string) => nodeById.get(id)?.name, [nodeById]);
  // 줄마다 한 번만 짓는 이름(찾기·표가 같이 쓴다)
  const labels = useMemo(() => {
    const out = new Map<string, { label: string; target: string }>();
    for (const task of tasks.data ?? []) {
      const target = taskTarget(task, lookup).name;
      out.set(task.id, { label: describeTask(task, t, target, nodeName), target });
    }
    return out;
  }, [tasks.data, lookup, t, nodeName]);
  const all = useMemo(() => newestFirst(tasks.data ?? []), [tasks.data]);
  const filterKey = JSON.stringify(filter);
  // 기간 거름의 "지금"(화면을 열어 둔 동안 1분마다)
  const now = useNow(60_000);
  // 상태를 뺀 거름(상태 칩의 수는 이것으로 센다)
  const base = useMemo(() => {
    const text = (task: Task) => {
      const named = labels.get(task.id);
      return named ? `${named.label}\n${named.target}` : "";
    };
    return all.filter((task) => matchesFilter(task, filter, text, now));
    // `filter`는 `filterKey`가 대신한다
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [all, labels, filterKey, now]);
  const counts = useMemo(
    () => ({
      running: base.filter((task) => matchesStatus(task, "running", principal.user)).length,
      failed: base.filter((task) => matchesStatus(task, "failed", principal.user)).length,
    }),
    [base, principal.user],
  );
  const shown = useMemo(
    () => base.filter((task) => matchesStatus(task, status, principal.user)),
    [base, status, principal.user],
  );
  // 펼친 묶음(줄 id). 보기가 바뀌면 접는다.
  const view = JSON.stringify([status, grouped, filterKey]);
  const [expanded, setExpanded] = useState<{ view: string; ids: ReadonlySet<string> }>({
    view,
    ids: new Set(),
  });
  const open = expanded.view === view ? expanded.ids : NO_IDS;
  const toggle = (id: string) =>
    setExpanded(() => {
      const ids = new Set(open);
      if (!ids.delete(id)) {
        ids.add(id);
      }
      return { view, ids };
    });
  // 줄 id는 상태가 바뀌어도, 묶음이 자라거나 꼬리를 잃어도 그대로다(`useTaskRows` — 리뷰 1)
  const rows = useTaskRows(shown, grouped, open);
  // 새 작업이 몇 초마다 맨 위에 생기고 묶음이 자라도 읽던 줄이 밀리지 않게(계획 85 — `data-table/calm.ts`): 쪽을 나누기 전의
  // 줄(묶음·펼친 낱줄 포함)을 차분하게 만든다. 펼치고 접는 것은 사용자가 바꾼 보기라 곧바로 따른다.
  const [area, setArea] = useState<HTMLDivElement | null>(null);
  const calm = useCalmRows(rows, rowIdOf, `${view}|${[...open].join(",")}`, area, { root: area });
  useFailureStrings(shown.some((task) => task.status.failure));

  const nameOf = (task: Task) => labels.get(task.id) ?? { label: task.spec.op.kind, target: "" };
  // 상태 칩은 가장 긴 상태 글 폭의 고정 자리(리뷰 2 — "진행 중" 줄이 처음 들어올 때 상태·작업 열이 넓어지지 않게). 묶음은 늘 성공이다.
  const stateCell = (row: TaskRow) => (
    <span className="flex items-center">
      <TaskStateSlot task={row.tasks[0]!} />
    </span>
  );
  const groupLabel = (row: TaskRow) => {
    const kind = row.tasks[0]!.spec.op.kind;
    return t("tasks.group.label", {
      kind: t(`tasks.kind.${kind}`, { defaultValue: kind }),
      count: row.tasks.length,
    });
  };
  const operationCell = (row: TaskRow) => {
    if (row.tasks.length > 1) {
      const first = row.tasks[0]!;
      const label = groupLabel(row);
      const targets = [...new Set(row.tasks.map((task) => nameOf(task).target))];
      const on = open.has(row.id);
      return (
        <button
          type="button"
          aria-expanded={on}
          aria-label={t(on ? "tasks.group.collapse" : "tasks.group.expand", { label })}
          title={t("tasks.group.span", {
            from: formatStamp(uuidTime(row.tasks.at(-1)!.id)),
            to: formatStamp(uuidTime(first.id)),
          })}
          onClick={() => toggle(row.id)}
          className="inline-flex max-w-[40vw] min-w-0 items-center gap-1 rounded-sm text-left outline-none focus-visible:ring-2 focus-visible:ring-ring max-md:max-w-full"
        >
          <ChevronRight
            aria-hidden
            className={cn("size-4 shrink-0 transition-transform", on && "rotate-90")}
          />
          <span className="font-medium whitespace-nowrap">{label}</span>
          <span className="min-w-0 truncate text-muted-foreground">
            {targets.length === 1
              ? targets[0]
              : t("tasks.group.targets", { first: targets[0], count: targets.length - 1 })}
          </span>
        </button>
      );
    }
    const task = row.tasks[0]!;
    const { label } = nameOf(task);
    // 이름 뒤 같은 줄에 한 줄만(넘치면 말줄임, 올리면 전부): 실패·경고는 원인, 도는 작업은 진행, 기록 작업은 설명. 전문은 서랍에.
    const error = task.status.error;
    const note = error
      ? (failureTitle(task, t) ?? error)
      : (describeProgress(task, t) ?? describeDetail(task, t));
    return (
      <div
        className={cn(
          "flex max-w-[40vw] min-w-0 items-baseline gap-2 max-md:max-w-full",
          row.child && "border-l-2 pl-4",
        )}
      >
        <Link
          to={taskHref(task.id)}
          title={label}
          // 펼친 낱줄은 어느 묶음의 것인지 읽어 준다
          aria-label={
            row.of
              ? `${t("tasks.group.member", { label: groupLabel(row.of) })} ${label}`
              : undefined
          }
          className="min-w-0 shrink truncate font-medium underline-offset-4 hover:underline"
        >
          {label}
        </Link>
        {note && (
          <span
            title={error ?? note}
            className={cn(
              "min-w-0 flex-[1_1_40%] truncate text-xs",
              !error
                ? "text-muted-foreground"
                : task.status.state === "succeeded"
                  ? "text-warning-fg"
                  : "text-danger-fg",
            )}
          >
            {note}
          </span>
        )}
      </div>
    );
  };
  const nodeCell = (row: TaskRow) => {
    const ids = [...new Set(row.tasks.map((task) => task.spec.node))];
    return ids.length === 1
      ? (nodeName(ids[0]!) ?? "—")
      : t("tasks.group.nodes", { count: ids.length });
  };
  const tookCell = (row: TaskRow) => {
    const took = row.tasks.map(taskDuration).filter((ms) => ms !== undefined);
    if (took.length === 0) {
      return <span className="inline-block min-w-[4.5rem] text-muted-foreground">—</span>;
    }
    const avg = took.reduce((a, b) => a + b, 0) / took.length;
    // 자리를 미리 잡는다("—" → "평균 1초"로 바뀌어도 열이 넓어지지 않게)
    return (
      <span className="inline-block min-w-[4.5rem]">
        {row.tasks.length > 1
          ? t("tasks.group.avg", { time: formatElapsed(avg, t) })
          : formatElapsed(avg, t)}
      </span>
    );
  };
  const timeCell = (row: TaskRow) => <Stamp time={uuidTime(row.tasks[0]!.id)} />;
  const operation: Column<TaskRow> = {
    id: "operation",
    header: t("tasks.operation"),
    // 늘 한 줄(넘치면 말줄임 — 창 높이에 맞춘 쪽이 넘치지 않게)
    className: "whitespace-nowrap",
    cell: operationCell,
  };
  const stateColumn: Column<TaskRow> = {
    id: "state",
    header: t("common.state"),
    className: "w-px whitespace-nowrap",
    cell: stateCell,
  };
  const columns: Column<TaskRow>[] = [
    // 상태가 맨 앞(실패를 찾으려고 오른쪽 끝을 훑지 않게). 휴대폰 카드는 작업 이름이 첫 줄, 상태·시각이 둘째 줄이다.
    ...(phone ? [operation, stateColumn] : [stateColumn, operation]),
    {
      id: "node",
      header: t("common.node"),
      priority: 2,
      className: "w-px whitespace-nowrap",
      cell: nodeCell,
    },
    {
      id: "requester",
      header: t("tasks.requester"),
      priority: 3,
      className: "w-px whitespace-nowrap",
      cell: (row) => requesterName(row.tasks[0]!, t, lookup.named),
    },
    { id: "took", header: t("tasks.took"), className: "w-px whitespace-nowrap", cell: tookCell },
    {
      id: "time",
      header: t("tasks.time"),
      className: "w-px whitespace-nowrap",
      cell: timeCell,
    },
  ];

  // 거르기 칩의 값: 지금 있는 작업에서(없는 값은 고를 일이 없다). 고른 값은 늘 남는다.
  const options = useMemo(() => {
    const kinds = new Map<string, string>();
    const nodeIds = new Set<string>();
    const requesters = new Map<string, string>();
    for (const task of all) {
      kinds.set(
        task.spec.op.kind,
        t(`tasks.kind.${task.spec.op.kind}`, { defaultValue: task.spec.op.kind }),
      );
      nodeIds.add(task.spec.node);
      requesters.set(requesterKey(task) || AUTOMATIC, requesterName(task, t, lookup.named));
    }
    const sorted = (entries: Iterable<[string, string]>) =>
      [...entries]
        .map(([value, label]) => ({ value, label }))
        .sort((a, b) => a.label.localeCompare(b.label));
    return {
      kind: sorted(kinds),
      node: sorted(
        [...nodeIds].map((id) => [id, nodeName(id) ?? id.slice(-8)] as [string, string]),
      ),
      requester: sorted(requesters),
    };
  }, [all, t, lookup.named, nodeName]);
  const failed = counts.failed;
  const statuses: LogStatus[] = [
    { value: "", label: t("tasks.filter.all"), count: base.length },
    { value: "running", label: t("tasks.filter.running"), count: counts.running },
    failed > 0
      ? { value: "failed", label: t("tasks.filter.failed"), count: failed, tone: "danger" }
      : { value: "failed", label: t("tasks.filter.noFailures"), tone: "success" },
    { value: "mine", label: t("tasks.filter.mine") },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader id="tasks-title" nav="/tasks" help="tasks" intro={t("help.tasks.intro")} />
      {tasks.isSuccess && tasks.data.length === 0 ? (
        <EmptyState
          icon={ListChecks}
          title={t("tasks.empty")}
          description={t("help.tasks.empty")}
          help="tasks.page"
        />
      ) : (
        <>
          <LogFilters
            label={t("tasks.filter.label")}
            state={{ ...state, get: (key) => (key === "status" ? status : state.get(key)) }}
            statuses={statuses}
            searchLabel={t("tasks.filter.search")}
            searchPlaceholder={t("tasks.filter.searchPlaceholder")}
            filters={[
              { id: "kind", label: t("tasks.filter.kind"), options: options.kind },
              { id: "node", label: t("common.node"), options: options.node },
              { id: "requester", label: t("tasks.requester"), options: options.requester },
              {
                id: "period",
                label: t("tasks.filter.period"),
                options: (Object.keys(TASK_PERIODS) as TaskPeriod[]).map((p) => ({
                  value: p,
                  label: t(`tasks.filter.periods.${p}`),
                })),
              },
            ]}
          >
            <div className="flex items-center gap-2">
              <Checkbox
                id="tasks-group"
                checked={grouped}
                onCheckedChange={(v) => state.set("group", v === true ? "" : "0")}
              />
              <Label htmlFor="tasks-group" className="whitespace-nowrap">
                {t("tasks.filter.group")}
              </Label>
            </div>
          </LogFilters>
          <div ref={setArea} className="flex min-w-0 flex-col gap-2">
            <PendingRows
              label={
                calm.pending.length > 0 ? t("center.pending", { count: calm.pending.length }) : null
              }
              onShow={calm.flush}
            />
            <DataTable
              // 거름이 바뀌면 첫 쪽부터(펼치고 접는 것은 그대로)
              key={view}
              id={TASKS_TABLE}
              rows={calm.rows}
              columns={columns}
              rowId={rowIdOf}
              departed={calm.departed}
              rowName={(row) => nameOf(row.tasks[0]!).label}
              query={tasks}
              empty={
                status === "failed" && base.length > 0
                  ? t("tasks.emptyFailed")
                  : t("tasks.filter.emptyMatch")
              }
              labelledBy="tasks-title"
              keys
              live={false}
              expand={false}
              pageSize="fit"
              fit={phone ? TASK_FIT_PHONE : TASK_FIT}
              rowProps={(row) => (row.child ? { className: "bg-surface-1/60" } : {})}
              phoneCard={(row) => (
                <div className="flex items-center justify-between gap-2 text-xs">
                  {stateCell(row)}
                  <span className="text-muted-foreground">{timeCell(row)}</span>
                </div>
              )}
            />
          </div>
        </>
      )}
    </div>
  );
}

const NO_IDS: ReadonlySet<string> = new Set();
const rowIdOf = (row: TaskRow) => row.id;
