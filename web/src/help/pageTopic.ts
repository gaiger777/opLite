import { useEffect, useSyncExternalStore } from "react";

/**
 * 지금 화면 머리(ⓘ · "이 화면" 안내의 "자세한 안내")가 여는 도움말 주제. 빈 상태의 "자세히"가 같은 주제를 또 열지 않게 본다.
 */
const topics = new Map<string, number>();
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((l) => l());

/** 화면 머리가 떠 있는 동안 그 주제를 알린다 */
export function useRegisterPageTopic(topic: string | undefined) {
  useEffect(() => {
    if (!topic) return;
    topics.set(topic, (topics.get(topic) ?? 0) + 1);
    notify();
    return () => {
      const n = (topics.get(topic) ?? 1) - 1;
      if (n > 0) topics.set(topic, n);
      else topics.delete(topic);
      notify();
    };
  }, [topic]);
}

/** 이 주제를 화면 머리가 이미 열 수 있나 */
export function useIsPageTopic(topic: string | undefined): boolean {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => topic !== undefined && topics.has(topic),
  );
}

/** 지금 화면 머리의 도움말 주제(마지막에 그린 머리 — 설정 틀의 오른쪽 칸이 화면을 바꿀 때 그 화면 도움말을 보인다) */
export function useCurrentPageTopic(): string | undefined {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => [...topics.keys()].at(-1),
  );
}
