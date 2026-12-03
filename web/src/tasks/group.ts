// 같은 작업 묶기와 작업 거르기(계획 85-3, 진단 §3.3): 반복 시험·일괄 작업·백업 일정이 만든 수백 줄을 한 줄로 접는다. 웹에서만
// 묶는다(서버는 그대로 낱 작업을 준다).
import type { TFunction } from "i18next";

import type { Task } from "@/api/types";
import { uuidTime } from "@/lib/format";
import { TASK_LABELS } from "@/tasks/target";

/** 같은 종류·같은 요청자의 작업이 이 간격 안에 이어지면 한 줄로 묶는다 */
export const GROUP_GAP_MS = 60_000;

/**
 * 표의 한 줄: 작업 하나, 또는 묶인 작업들(`tasks`가 둘 이상 — 새것부터). `child`는 펼친 묶음 아래의 낱줄이다.
 * 묶일 수 있는 작업의 줄 id는 묶음의 가장 오래된 작업으로 정한다(`g:<id>`) — 새 작업이 묶음에 들어와도 줄이 바뀌지 않는다.
 */
export interface TaskRow {
  id: string;
  tasks: readonly Task[];
  child?: boolean;
}

/** 작업의 시각(id가 UUIDv7 — 만든 때) */
export const taskTime = (task: Task) => uuidTime(task.id).getTime();

/** 요청자 열쇠: 사용자 id, 사람이 시키지 않았으면 "" */
export const requesterKey = (task: Task) => task.labels?.[TASK_LABELS.requestedBy] ?? "";

/**
 * 묶어도 되는 작업: 경고 없이 끝난 성공만. 실패는 원인을 한 줄씩 보여야 하고, 진행 중인 작업은 진행률을, 경고가 남은 성공은
 * 그 경고를 보여야 하므로 늘 낱줄이다.
 */
export function groupable(task: Task): boolean {
  return task.status.state === "succeeded" && !task.status.error;
}

/**
 * 새것부터 정렬된 작업을 줄로 묶는다. 같은 종류(`op.kind`)·같은 요청자의 묶을 수 있는 작업이 앞 작업과 `GROUP_GAP_MS` 안에
 * 이어지면 그 묶음에 든다 — 사이에 다른 종류(시작·정지가 번갈아 도는 반복 시험)나 실패가 끼어도 이어진다. 줄의 차례는 묶음의
 * 가장 새 작업 자리다. 하나뿐인 묶음은 낱줄로 그린다(줄 id는 그대로 `g:`).
 */
export function groupTasks(tasks: readonly Task[]): TaskRow[] {
  const rows: { id: string; tasks: Task[] }[] = [];
  /** 열린 묶음: 열쇠 → 그 줄과 마지막(가장 오래된) 작업의 시각 */
  const open = new Map<string, { row: { id: string; tasks: Task[] }; last: number }>();
  for (const task of tasks) {
    if (!groupable(task)) {
      rows.push({ id: task.id, tasks: [task] });
      continue;
    }
    const key = `${task.spec.op.kind}\n${requesterKey(task)}`;
    const at = taskTime(task);
    const current = open.get(key);
    if (current && current.last - at <= GROUP_GAP_MS) {
      current.row.tasks.push(task);
      current.last = at;
      continue;
    }
    const row = { id: "", tasks: [task] };
    rows.push(row);
    open.set(key, { row, last: at });
  }
  for (const row of rows) {
    if (row.id === "") {
      row.id = `g:${row.tasks.at(-1)!.id}`;
    }
  }
  return rows;
}

/** 줄로 펼친다: 묶기를 끄면 낱줄, 켜면 묶음 + 펼친 묶음 아래의 낱줄 */
export function taskRows(
  tasks: readonly Task[],
  grouped: boolean,
  expanded: ReadonlySet<string>,
): TaskRow[] {
  if (!grouped) {
    return tasks.map((task) => ({ id: task.id, tasks: [task] }));
  }
  const out: TaskRow[] = [];
  for (const row of groupTasks(tasks)) {
    out.push(row);
    if (row.tasks.length > 1 && expanded.has(row.id)) {
      for (const task of row.tasks) {
        out.push({ id: task.id, tasks: [task], child: true });
      }
    }
  }
  return out;
}

/** 기간 거름의 값(지금부터 거꾸로) */
export const TASK_PERIODS = { "1h": 3_600_000, "24h": 86_400_000, "7d": 604_800_000 } as const;
export type TaskPeriod = keyof typeof TASK_PERIODS;

/** 작업 화면의 거름(주소 쿼리 — `status`·`q`·`kind`·`node`·`requester`·`period`) */
export interface TaskFilter {
  /** "" 모두, "running" 진행 중(기다림 포함), "failed", "mine" 내가 시킨 것 */
  status: string;
  /** 찾기(작업 이름·대상 — 부르는 쪽이 만든 글과 견준다) */
  q: string;
  kind: string;
  node: string;
  /** 요청자 열쇠(`requesterKey` — 자동은 "auto") */
  requester: string;
  period: string;
}

/** 주소 쿼리의 거름 키(`useTableState`) */
export const TASK_FILTER_KEYS = ["status", "kind", "node", "requester", "period", "group"] as const;

/** 요청자 거름의 "자동"(사람이 시키지 않은 작업) 값 */
export const AUTOMATIC = "auto";

/**
 * 상태를 뺀 거름(상태 칩의 수는 이것으로 센다). `text`는 작업의 찾을 글(이름·대상), `user`는 이 사용자의 id, `now`는 기간을 잴 때.
 */
export function matchesFilter(
  task: Task,
  filter: Omit<TaskFilter, "status">,
  text: (task: Task) => string,
  now: number,
): boolean {
  if (filter.kind && task.spec.op.kind !== filter.kind) {
    return false;
  }
  if (filter.node && task.spec.node !== filter.node) {
    return false;
  }
  if (filter.requester && (requesterKey(task) || AUTOMATIC) !== filter.requester) {
    return false;
  }
  const period = TASK_PERIODS[filter.period as TaskPeriod];
  if (period !== undefined && now - taskTime(task) > period) {
    return false;
  }
  const q = filter.q.trim().toLowerCase();
  return q === "" || text(task).toLowerCase().includes(q);
}

/** 상태 칩 하나에 드는가 */
export function matchesStatus(task: Task, status: string, user: string): boolean {
  switch (status) {
    case "running":
      return task.status.state === "running" || task.status.state === "pending";
    case "failed":
      return task.status.state === "failed";
    case "mine":
      return user !== "" && requesterKey(task) === user;
    default:
      return true;
  }
}

/** 끝난 작업이 걸린 시간(ms). 시작·끝 시각을 모르면(옛 노드) 없다. */
export function taskDuration(task: Task): number | undefined {
  const { started_at: started, finished_at: finished } = task.status;
  if (started === undefined || finished === undefined || finished < started) {
    return undefined;
  }
  return finished - started;
}

/** 밀리초를 "12초"·"3분 5초"·"2시간 3분"으로 */
export function formatElapsed(ms: number, t: TFunction): string {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) {
    return t("tasks.drawer.secs", { s });
  }
  if (s < 3600) {
    return t("tasks.drawer.mins", { m: Math.floor(s / 60), s: s % 60 });
  }
  return t("tasks.drawer.hours", { h: Math.floor(s / 3600), m: Math.floor((s % 3600) / 60) });
}
