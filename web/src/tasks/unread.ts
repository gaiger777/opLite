// 종의 "읽지 않은 알림"(대시보드 2차 — 사용자: "계속 1로 깜빡이고 숫자가 올라가지 않는다. 없애려면 '모두 읽음'을"). 종의 숫자는
// 도는 작업 수가 아니라 **마지막으로 본 뒤 생긴 눈여겨볼 일**의 수다:
//   ① 실패한 작업 ② 울리기 시작한 경보(위험·경고) ③ 이 사용자가 시킨 오래 걸린 작업이 끝남(30초 이상 — 백업·마이그레이션).
// 몇 초 만에 끝나는 성공(VM 시작·정지 같은 일상 작업 — 실습 환경의 반복 시험은 1초마다 만든다)은 세지 않는다. 숫자는 사용자가
// 읽을 때만 줄어든다 — 알림을 누르거나 "읽음"·"모두 읽음"을 누를 때(서랍을 여는 것만으로는 아니다). 읽음은 사용자별로 이 브라우저에
// 남는다(`{user}.center.read` — 다시 열어도 그대로). 도는 작업은 숫자와 따로 조용한 표시("진행 중 n")다.
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import { type AlertView, subjectText } from "@/alerts/alerts";
import type { Task } from "@/api/types";
import { uuidTime } from "@/lib/format";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { isActive, isRinging } from "@/tasks/center";
import { TASK_LABELS } from "@/tasks/target";

/** 이보다 오래 걸린 작업이 끝나면 시킨 사람에게 알린다 */
export const LONG_TASK_MS = 30_000;
/** 이보다 오래 도는 작업만 종의 "진행 중" 표시에 센다(1초 만에 끝나는 작업으로 표시가 깜박이지 않게) */
export const RUNNING_SHOW_MS = 3_000;
/** 기억하는 낱개 읽음의 최대 수("모두 읽음" 앞의 것은 시각 하나로 접는다) */
const READ_CAP = 200;

export interface Notice {
  /** 읽음을 기억하는 열쇠(작업 id·경보의 규칙·대상·시작 시각) */
  id: string;
  kind: "task-failed" | "task-done" | "alert";
  /** 일어난 때(유닉스 ms): 작업이 끝난 때, 경보가 울리기 시작한 때 */
  at: number;
  task?: Task;
  alert?: AlertView;
}

const startedAt = (task: Task) => task.status.started_at ?? uuidTime(task.id).getTime();
const finishedAt = (task: Task) => task.status.finished_at ?? uuidTime(task.id).getTime();

/** 경보 하나의 열쇠: 같은 규칙·대상이 다시 울리면(시작 시각이 다르다) 새 알림이다 */
export const alertNoticeId = (alert: AlertView) =>
  `alert:${alert.rule}/${alert.subject.kind}/${alert.subject.id}/${subjectText(alert.subject)}@${alert.since}`;

/**
 * 눈여겨볼 일(새것부터). `user`는 이 사용자의 id — 오래 걸린 성공은 이 사용자가 시킨 것만 알린다(남이 시킨 백업이 끝난 것까지
 * 세면 숫자가 소음이 된다). 실패와 경보는 누가 시켰든 알린다.
 */
export function noticesOf(
  tasks: readonly Task[],
  alerts: readonly AlertView[],
  user: string,
): Notice[] {
  const out: Notice[] = [];
  for (const task of tasks) {
    if (task.status.state === "failed") {
      out.push({ id: `task:${task.id}`, kind: "task-failed", at: finishedAt(task), task });
    } else if (
      task.status.state === "succeeded" &&
      task.labels?.[TASK_LABELS.requestedBy] === user &&
      task.status.finished_at !== undefined &&
      task.status.finished_at - startedAt(task) >= LONG_TASK_MS
    ) {
      out.push({ id: `task:${task.id}`, kind: "task-done", at: task.status.finished_at, task });
    }
  }
  for (const alert of alerts) {
    if (isRinging(alert)) {
      out.push({ id: alertNoticeId(alert), kind: "alert", at: alert.since, alert });
    }
  }
  return out.sort((a, b) => b.at - a.at || (a.id < b.id ? 1 : -1));
}

/** 읽음: `seenAt`까지의 일은 모두 읽었고(“모두 읽음”을 누른 때), 그 뒤의 것은 낱개로(`read`) */
export interface ReadState {
  seenAt: number;
  read: string[];
}

export const READ_KEY = "center.read";

export function parseRead(raw: string | null): ReadState | null {
  if (!raw) return null;
  try {
    const v = JSON.parse(raw) as Partial<ReadState>;
    if (typeof v.seenAt !== "number" || !Number.isFinite(v.seenAt)) return null;
    return {
      seenAt: v.seenAt,
      read: Array.isArray(v.read) ? v.read.filter((x): x is string => typeof x === "string") : [],
    };
  } catch {
    return null;
  }
}

export const isUnread = (notice: Notice, state: ReadState) =>
  notice.at > state.seenAt && !state.read.includes(notice.id);

/** 읽지 않은 것만 */
export function unreadOf(notices: readonly Notice[], state: ReadState): Notice[] {
  return notices.filter((n) => isUnread(n, state));
}

/** "모두 읽음": 지금 있는 모든 일을 읽은 것으로(가장 새 일의 시각이 지금보다 앞서 있어도 — 노드 시계) */
export function markAllRead(notices: readonly Notice[], now: number): ReadState {
  return { seenAt: Math.max(now, ...notices.map((n) => n.at)), read: [] };
}

/** 하나를 읽음으로 */
export function markRead(state: ReadState, id: string): ReadState {
  if (state.read.includes(id)) return state;
  return { ...state, read: [...state.read, id].slice(-READ_CAP) };
}

// 종과 서랍이 같은 읽음을 본다(사용자별 모듈 상태 + 저장). 처음 보는 사용자는 "지금부터" 센다 — 지난 실패들이 한꺼번에
// 읽지 않음으로 쏟아지지 않게.
const states = new Map<string, ReadState>();
const listeners = new Set<() => void>();

function stateOf(user: string): ReadState {
  let state = states.get(user);
  if (!state) {
    state = parseRead(readUserPref(user, READ_KEY)) ?? { seenAt: Date.now(), read: [] };
    states.set(user, state);
    writeUserPref(user, READ_KEY, JSON.stringify(state));
  }
  return state;
}

function setState(user: string, next: ReadState) {
  if (states.get(user) === next) return;
  states.set(user, next);
  writeUserPref(user, READ_KEY, JSON.stringify(next));
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** 시험: 기억한 읽음을 비운다(저장은 그대로 — 다음에 저장에서 다시 읽는다) */
export function forgetReadStates() {
  states.clear();
}

/** 이 사용자의 알림과 읽음. 종(숫자)과 서랍(목록·읽음 단추)이 함께 쓴다. */
export function useNotices(tasks: readonly Task[], alerts: readonly AlertView[], user: string) {
  const state = useSyncExternalStore(subscribe, () => stateOf(user));
  const all = useMemo(() => noticesOf(tasks, alerts, user), [tasks, alerts, user]);
  const unread = useMemo(() => unreadOf(all, state), [all, state]);
  return {
    all,
    unread,
    isUnread: (notice: Notice) => isUnread(notice, state),
    markRead: (id: string) => setState(user, markRead(stateOf(user), id)),
    markAllRead: () => setState(user, markAllRead(all, Date.now())),
  };
}

/**
 * 종의 "진행 중" 수: `RUNNING_SHOW_MS`보다 오래 돈 작업만. 금방 끝나는 작업은 세지 않아 표시가 깜박이지 않는다. 시작 시각은
 * 서버가 적은 것이지만 이 브라우저 시계보다 앞서 있으면 처음 본 때로 센다.
 */
export function useLongRunning(tasks: readonly Task[]): number {
  const [count, setCount] = useState(0);
  // 작업 id → 돌기 시작한 때(이 브라우저 시계)
  const seen = useRef(new Map<string, number>());
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = () => {
      const now = Date.now();
      const active = tasks.filter(isActive);
      const first = seen.current;
      for (const id of [...first.keys()]) {
        if (!active.some((task) => task.id === id)) first.delete(id);
      }
      let long = 0;
      let next = Infinity;
      for (const task of active) {
        const since = first.get(task.id) ?? Math.min(now, startedAt(task));
        first.set(task.id, since);
        if (now - since >= RUNNING_SHOW_MS) long += 1;
        else next = Math.min(next, since + RUNNING_SHOW_MS);
      }
      setCount(long);
      // 아직 문턱을 넘지 않은 작업이 있으면 가장 이른 것이 넘을 때 다시 센다
      if (Number.isFinite(next)) timer = setTimeout(tick, Math.max(50, next - now));
    };
    tick();
    return () => clearTimeout(timer);
  }, [tasks]);
  return count;
}
