// 종의 "읽지 않은 알림"(대시보드 2차 — 사용자: "계속 1로 깜빡이고 숫자가 올라가지 않는다. 없애려면 '모두 읽음'을"). 종의 숫자는
// 도는 작업 수가 아니라 **마지막으로 본 뒤 생긴 눈여겨볼 일**의 수다:
//   ① 실패한 작업 ② 울리는 경보(위험·경고) ③ 이 사용자가 시킨 오래 걸린 작업이 끝남(30초 이상 — 백업·마이그레이션).
// 몇 초 만에 끝나는 성공(VM 시작·정지 같은 일상 작업 — 실습 환경의 반복 시험은 1초마다 만든다)은 세지 않는다. 숫자는 사용자가
// 읽을 때만 줄어든다 — 알림을 누르거나 "읽음"·"모두 읽음"을 누를 때(서랍을 여는 것만으로는 아니다). 읽음은 사용자별로 이 브라우저에
// 남고(`{user}.center.read` — 다시 열어도 그대로) 같은 브라우저의 다른 탭과 합친다. 도는 작업은 숫자와 따로 조용한 표시다.
//
// 읽음을 기억하는 법(리뷰 1):
// - **작업**은 시각으로: `seenAt`(서버가 적은 끝난 시각 — 이 브라우저의 시계가 아니다)까지는 읽은 것, 그 뒤의 것은 낱개(`read`).
// - **경보**는 시각이 아니라 **id로**(`alerts`): 경보의 `since`는 조건이 참이 된 때라, 대기(`for`) 뒤에 울리는 경보는 울릴 때
//   이미 `since`가 옛 시각이다 — 시각으로 견주면 "모두 읽음" 뒤에 울린 경보가 영영 읽은 것으로 숨는다.
import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";

import { type AlertView, subjectText } from "@/alerts/alerts";
import type { Task } from "@/api/types";
import { uuidTime } from "@/lib/format";
import { PREFS_LOADED, readUserPref, writeUserPref } from "@/lib/prefs";
import { isActive, isRinging } from "@/tasks/center";
import { TASK_LABELS } from "@/tasks/target";

/** 이보다 오래 걸린 작업이 끝나면 시킨 사람에게 알린다 */
export const LONG_TASK_MS = 30_000;
/** 이보다 오래 도는 작업만 종의 "진행 중" 표시에 센다(1초 만에 끝나는 작업으로 표시가 깜박이지 않게) */
export const RUNNING_SHOW_MS = 3_000;
/** 기억하는 낱개 읽음(작업)의 최대 수 — 넘치면 오래된 것을 `seenAt`으로 접는다 */
export const READ_CAP = 200;

export interface Notice {
  /** 읽음을 기억하는 열쇠(작업 id·경보의 규칙·대상·시작 시각) */
  id: string;
  kind: "task-failed" | "task-done" | "alert";
  /** 일어난 때(유닉스 ms): 작업이 끝난 때, 경보의 조건이 참이 된 때 */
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

/**
 * 읽음. 작업: `seenAt`까지의 일은 모두 읽었고 그 뒤의 것은 낱개로(`read`: 알림 id → 그 일의 시각). 경보: 읽은 경보의 id
 * (`alerts`) — 시각과 상관없다.
 */
export interface ReadState {
  seenAt: number;
  read: Record<string, number>;
  alerts: string[];
}

export const READ_KEY = "center.read";

export function parseRead(raw: string | null): ReadState | null {
  if (!raw) return null;
  try {
    const v = JSON.parse(raw) as { seenAt?: unknown; read?: unknown; alerts?: unknown };
    if (typeof v.seenAt !== "number" || !Number.isFinite(v.seenAt)) return null;
    const read: Record<string, number> = {};
    if (v.read && typeof v.read === "object" && !Array.isArray(v.read)) {
      for (const [id, at] of Object.entries(v.read)) {
        if (typeof at === "number") read[id] = at;
      }
    }
    return {
      seenAt: v.seenAt,
      read,
      alerts: Array.isArray(v.alerts)
        ? v.alerts.filter((x): x is string => typeof x === "string")
        : [],
    };
  } catch {
    return null;
  }
}

export const isUnread = (notice: Notice, state: ReadState) =>
  notice.kind === "alert"
    ? !state.alerts.includes(notice.id)
    : notice.at > state.seenAt && !(notice.id in state.read);

/** 읽지 않은 것만 */
export function unreadOf(notices: readonly Notice[], state: ReadState): Notice[] {
  return notices.filter((n) => isUnread(n, state));
}

/** 작업 알림 가운데 가장 새 일의 시각(서버가 적은 값). 없으면 0 */
const newestTask = (notices: readonly Notice[]) =>
  Math.max(0, ...notices.filter((n) => n.kind !== "alert").map((n) => n.at));

/**
 * 처음 보는 사용자의 읽음: "지금부터" 센다 — 지난 실패들이 한꺼번에 읽지 않음으로 쏟아지지 않게. "지금"은 이 브라우저의 시계가
 * 아니라 받은 작업 가운데 가장 새 일의 시각이다(시계가 어긋난 브라우저에서도 맞다). 울리는 경보는 지금 있는 문제라 읽지 않은 것으로 둔다.
 */
export function firstRead(notices: readonly Notice[]): ReadState {
  return { seenAt: newestTask(notices), read: {}, alerts: [] };
}

/**
 * "모두 읽음": 지금 있는 작업 알림은 시각으로(가장 새 일까지), 지금 울리는 경보는 그 id들로. 아직 울리지 않은(대기 중) 경보는
 * 여기 없으므로 나중에 울리면 읽지 않은 알림이 된다.
 */
export function markAllRead(state: ReadState, notices: readonly Notice[]): ReadState {
  return {
    seenAt: Math.max(state.seenAt, newestTask(notices)),
    read: {},
    alerts: notices.filter((n) => n.kind === "alert").map((n) => n.id),
  };
}

/** 하나를 읽음으로. 낱개 읽음이 `READ_CAP`을 넘으면 가장 오래된 것들을 `seenAt`으로 접는다(다시 읽지 않음으로 나오지 않게). */
export function markRead(state: ReadState, notice: Pick<Notice, "id" | "kind" | "at">): ReadState {
  if (notice.kind === "alert") {
    return state.alerts.includes(notice.id)
      ? state
      : { ...state, alerts: [...state.alerts, notice.id].slice(-READ_CAP) };
  }
  if (notice.id in state.read || notice.at <= state.seenAt) return state;
  const entries = [...Object.entries(state.read), [notice.id, notice.at] as const].sort(
    (a, b) => a[1] - b[1],
  );
  const dropped = entries.slice(0, Math.max(0, entries.length - READ_CAP));
  return {
    ...state,
    seenAt: Math.max(state.seenAt, ...dropped.map(([, at]) => at)),
    read: Object.fromEntries(entries.slice(dropped.length)),
  };
}

/**
 * 두 읽음을 합친다(같은 브라우저의 다른 탭): 읽은 것은 어느 쪽에서 읽었든 읽은 것이다 — `seenAt`은 큰 쪽, 낱개·경보는 합집합.
 * 낡은 탭이 제 옛 읽음을 쓰더라도 다른 탭의 "모두 읽음"을 되돌리지 못한다.
 */
export function mergeRead(a: ReadState, b: ReadState): ReadState {
  const seenAt = Math.max(a.seenAt, b.seenAt);
  const read = Object.fromEntries(
    Object.entries({ ...a.read, ...b.read }).filter(([, at]) => at > seenAt),
  );
  return { seenAt, read, alerts: [...new Set([...a.alerts, ...b.alerts])].slice(-READ_CAP) };
}

const same = (a: ReadState, b: ReadState) => JSON.stringify(a) === JSON.stringify(b);

// 종과 서랍이 같은 읽음을 본다(사용자별 모듈 상태 + 저장). 작업 목록을 받기 전에는 읽음이 없다(`null` — 아직 셀 수 없다).
const states = new Map<string, ReadState | null>();
const listeners = new Set<() => void>();
const prefKey = (user: string) => `opl.${user}.${READ_KEY}`;

function stateOf(user: string): ReadState | null {
  if (!states.has(user)) {
    states.set(user, parseRead(readUserPref(user, READ_KEY)));
  }
  return states.get(user) ?? null;
}

function setState(user: string, next: ReadState) {
  // 저장된 것(다른 탭이 썼을 수 있다)과 합쳐서 쓴다
  const stored = parseRead(readUserPref(user, READ_KEY));
  const merged = stored ? mergeRead(stored, next) : next;
  const prev = states.get(user);
  if (prev && same(prev, merged)) return;
  states.set(user, merged);
  if (!stored || !same(stored, merged)) {
    writeUserPref(user, READ_KEY, JSON.stringify(merged));
  }
  for (const listener of listeners) listener();
}

/** 다른 탭이 읽음을 바꿨다: 합쳐서 이 탭의 종·서랍에 알린다 */
function onStorage(event: StorageEvent) {
  for (const user of states.keys()) {
    if (event.key !== prefKey(user)) continue;
    const theirs = parseRead(event.newValue);
    const mine = states.get(user);
    if (!theirs) continue;
    const merged = mine ? mergeRead(mine, theirs) : theirs;
    if (mine && same(mine, merged)) continue;
    states.set(user, merged);
    for (const listener of listeners) listener();
  }
}

function subscribe(listener: () => void) {
  if (listeners.size === 0) window.addEventListener("storage", onStorage);
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) window.removeEventListener("storage", onStorage);
  };
}

/** 기억한 읽음을 비운다(저장은 그대로 — 다음에 저장에서 다시 읽는다). 서버의 설정이 들어온 때(계획 161)와 시험이 부른다. */
export function forgetReadStates() {
  states.clear();
}
window.addEventListener(PREFS_LOADED, forgetReadStates);

/**
 * 이 사용자의 알림과 읽음. 종(숫자)과 서랍(목록·읽음 단추)이 함께 쓴다. `ready`는 작업 목록을 받았는지 — 받기 전에는 읽지 않은
 * 것을 세지 않는다(처음 보는 사용자의 "지금부터"를 정할 수 없다).
 */
export function useNotices(
  tasks: readonly Task[],
  alerts: readonly AlertView[],
  user: string,
  ready = true,
) {
  const state = useSyncExternalStore(subscribe, () => stateOf(user));
  const all = useMemo(() => noticesOf(tasks, alerts, user), [tasks, alerts, user]);
  // 처음 보는 사용자: 작업 목록을 받은 때 "지금부터"를 정해 남긴다
  useEffect(() => {
    if (ready && stateOf(user) === null) setState(user, firstRead(all));
  }, [ready, user, all]);
  const unread = useMemo(() => (state ? unreadOf(all, state) : []), [all, state]);
  return {
    all,
    unread,
    isUnread: (notice: Notice) => !!state && isUnread(notice, state),
    markRead: (notice: Notice) => {
      const now = stateOf(user);
      if (now) setState(user, markRead(now, notice));
    },
    markAllRead: () => setState(user, markAllRead(stateOf(user) ?? firstRead(all), all)),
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
