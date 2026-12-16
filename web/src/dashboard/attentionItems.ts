import type { Task } from "@/api/types";
import { uuidTime } from "@/lib/format";
import { readUserPref, writeUserPref } from "@/lib/prefs";

/**
 * "지금 볼 것"(계획 110-2): 홈 맨 위 한 목록에 손볼 것을 급한 순으로 모은다. 여기는 화면 없는 판단(묶기·순서·미루기)만 둔다.
 */
export type AttentionTone = "danger" | "warning" | "todo" | "info";

const TONE_ORDER: Record<AttentionTone, number> = { danger: 0, warning: 1, todo: 2, info: 3 };

export interface AttentionItem {
  /** 미루기 기억의 키. 같은 일이 새로 생기면 바뀌게 짓는다(실패 작업은 마지막 작업 id까지). */
  id: string;
  tone: AttentionTone;
  title: string;
  reason?: string;
  action?: { label: string; to: string };
  /** 생긴 때(ms) — 같은 급이면 최근 것이 위 */
  at: number;
  /** "나중에"로 미룰 수 있는지(경보는 경보 규칙이 다룬다) */
  snoozable: boolean;
  /** 화면 시험·사진이 찾는 표식(`data-attention-kind`) */
  kind: "alert" | "task" | "setup" | "subscription";
}

/** 급한 순 → 같은 급은 최근 것이 위 */
export function orderItems(items: readonly AttentionItem[]): AttentionItem[] {
  return [...items].sort((a, b) => TONE_ORDER[a.tone] - TONE_ORDER[b.tone] || b.at - a.at);
}

/** 지난 하루 */
export const FAILURE_WINDOW_MS = 24 * 60 * 60 * 1000;

export interface FailureGroup {
  key: string;
  latest: Task;
  count: number;
}

/**
 * 지난 `windowMs` 안의 실패 작업을 같은 일(`keyOf` — 작업 종류 + 대상)끼리 한 줄로 묶는다. 같은 일이 그 뒤에 성공했으면 손볼
 * 것이 아니므로 뺀다. 최근 실패 순.
 */
export function groupFailures(
  tasks: readonly Task[],
  now: number,
  keyOf: (task: Task) => string,
  windowMs = FAILURE_WINDOW_MS,
): FailureGroup[] {
  const groups = new Map<string, FailureGroup>();
  // 최근 것부터 본다(id가 UUIDv7이라 문자열 순서가 시간 순서)
  const recent = [...tasks]
    .filter((task) => now - uuidTime(task.id).getTime() <= windowMs)
    .sort((a, b) => (a.id < b.id ? 1 : -1));
  const settled = new Set<string>();
  for (const task of recent) {
    const key = keyOf(task);
    if (task.status.state === "succeeded") {
      // 이 성공보다 앞선 실패는 이미 풀렸다
      if (!groups.has(key)) {
        settled.add(key);
      }
      continue;
    }
    if (task.status.state !== "failed" || settled.has(key)) {
      continue;
    }
    const group = groups.get(key);
    if (group) {
      group.count += 1;
    } else {
      groups.set(key, { key, latest: task, count: 1 });
    }
  }
  return [...groups.values()];
}

/** "나중에" 한 번에 미루는 기간 */
export const SNOOZE_MS = 7 * 24 * 60 * 60 * 1000;

const snoozeKey = (id: string) => `attention.snooze.${id}`;

export function isSnoozed(user: string, id: string, now: number): boolean {
  return Number(readUserPref(user, snoozeKey(id)) ?? 0) > now;
}

export function snooze(user: string, id: string, now: number) {
  writeUserPref(user, snoozeKey(id), String(now + SNOOZE_MS));
}
