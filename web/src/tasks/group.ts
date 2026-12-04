// 같은 작업 묶기와 작업 거르기(계획 85-3, 진단 §3.3): 반복 시험·일괄 작업·백업 일정이 만든 수백 줄을 한 줄로 접는다. 웹에서만
// 묶는다(서버는 그대로 낱 작업을 준다).
import type { TFunction } from "i18next";
import { useMemo, useState } from "react";

import type { Task } from "@/api/types";
import { uuidTime } from "@/lib/format";
import { TASK_LABELS } from "@/tasks/target";

/** 같은 종류·같은 요청자의 작업이 이 간격 안에 이어지면 한 줄로 묶는다 */
export const GROUP_GAP_MS = 60_000;

/**
 * 표의 한 줄: 작업 하나, 또는 묶인 작업들(`tasks`가 둘 이상 — 새것부터). `child`는 펼친 묶음 아래의 낱줄이다.
 * 줄 id는 상태가 바뀌어도 그대로다(리뷰 1): 낱 작업은 늘 제 id(도는 중·실패·성공 모두), 묶음은 구성원 하나의 id(앞 그리기에서
 * 그 구성원이 들었던 줄의 id를 이어받는다 — `groupTasks`의 `memory`), 펼친 낱줄은 `c:<id>`.
 */
export interface TaskRow {
  id: string;
  tasks: readonly Task[];
  child?: boolean;
  /** 펼친 낱줄이 든 묶음 줄 */
  of?: TaskRow;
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
 * 가장 새 작업 자리다.
 *
 * 줄 id: `memory`(앞 그리기의 작업 id → 줄 id, `rowMemory`)에 구성원이 든 줄이 있으면 그 id를 이어받는다 — 낱줄이 묶음이 되어도,
 * 묶음의 가장 오래된 작업이 기간·서버 정리로 빠져도 줄이 그대로다(펼친 것도 남는다). 처음 보는 묶음은 가장 새 구성원의 id.
 */
export function groupTasks(
  tasks: readonly Task[],
  memory: ReadonlyMap<string, string> = NO_MEMORY,
): TaskRow[] {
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
  // 묶음의 id: 낱줄(묶을 수 없는 작업)의 id는 이미 쓰였다. 묶음은 이어받을 id → 없으면 가장 새 구성원.
  const used = new Set(rows.filter((row) => row.id !== "").map((row) => row.id));
  // 이어받기(리뷰 2): 앞 그리기에서 구성원이 가장 많이 들었던 줄의 id — 도는 동안 낱줄이던 작업이 끝나 묶음에 들어와도 묶음이
  // 그 낱줄의 id로 바뀌지 않는다. 같으면 더 오래된 구성원의 줄(먼저 있던 줄). 많이 이어받는 묶음부터 정한다.
  const claims: { row: (typeof rows)[number]; id: string; count: number; age: number }[] = [];
  for (const row of rows) {
    if (row.id !== "") {
      continue;
    }
    const counts = new Map<string, { count: number; age: number }>();
    row.tasks.forEach((task, age) => {
      const id = memory.get(task.id);
      if (id !== undefined && !id.startsWith("c:")) {
        const seen = counts.get(id);
        counts.set(id, { count: (seen?.count ?? 0) + 1, age: Math.max(seen?.age ?? 0, age) });
      }
    });
    for (const [id, { count, age }] of counts) {
      claims.push({ row, id, count, age });
    }
  }
  claims.sort((x, y) => y.count - x.count || y.age - x.age);
  for (const { row, id } of claims) {
    if (row.id === "" && !used.has(id)) {
      row.id = id;
      used.add(id);
    }
  }
  for (const row of rows) {
    if (row.id === "") {
      // 이어받을 것이 없으면 아직 쓰이지 않은 가장 새 구성원의 id(다른 줄이 이어받은 id와 겹치지 않게)
      row.id =
        row.tasks.map((task) => task.id).find((id) => !used.has(id)) ?? `g:${row.tasks[0]!.id}`;
      used.add(row.id);
    }
  }
  return rows;
}

const NO_MEMORY: ReadonlyMap<string, string> = new Map();

/** 다음 그리기가 이어받을 기억: 작업 id → 그 작업이 든 줄의 id(펼친 낱줄은 빼고) */
export function rowMemory(rows: readonly TaskRow[]): Map<string, string> {
  const out = new Map<string, string>();
  for (const row of rows) {
    if (!row.child) {
      for (const task of row.tasks) {
        out.set(task.id, row.id);
      }
    }
  }
  return out;
}

/** 줄로 펼친다: 묶기를 끄면 낱줄, 켜면 묶음 + 펼친 묶음 아래의 낱줄(`c:<id>`) */
export function taskRows(
  tasks: readonly Task[],
  grouped: boolean,
  expanded: ReadonlySet<string>,
  memory: ReadonlyMap<string, string> = NO_MEMORY,
): TaskRow[] {
  if (!grouped) {
    return tasks.map((task) => ({ id: task.id, tasks: [task] }));
  }
  const out: TaskRow[] = [];
  for (const row of groupTasks(tasks, memory)) {
    out.push(row);
    if (row.tasks.length > 1 && expanded.has(row.id)) {
      for (const task of row.tasks) {
        out.push({ id: `c:${task.id}`, tasks: [task], child: true, of: row });
      }
    }
  }
  return out;
}

/**
 * `taskRows`에 앞 그리기의 줄 id 기억을 이어 준다(줄 id가 그리기마다 같게). 같은 줄이면 기억을 바꾸지 않는다.
 */
export function useTaskRows(
  tasks: readonly Task[],
  grouped: boolean,
  expanded: ReadonlySet<string>,
): TaskRow[] {
  const [memory, setMemory] = useState<ReadonlyMap<string, string>>(NO_MEMORY);
  const rows = useMemo(
    () => taskRows(tasks, grouped, expanded, memory),
    [tasks, grouped, expanded, memory],
  );
  // 그리는 중에 맞춘다(React가 곧바로 다시 그린다 — 줄 id가 같으면 기억도 같아 한 번에 멈춘다)
  const next = useMemo(() => rowMemory(rows), [rows]);
  if (!sameMemory(memory, next)) {
    setMemory(next);
  }
  return rows;
}

function sameMemory(a: ReadonlyMap<string, string>, b: ReadonlyMap<string, string>): boolean {
  if (a.size !== b.size) {
    return false;
  }
  for (const [key, value] of a) {
    if (b.get(key) !== value) {
      return false;
    }
  }
  return true;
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
