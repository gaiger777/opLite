// 작성기 되돌리기 기록(만들기 개편 설계 §4.5 — VM 빌더에서 옮김): 값 바뀜을 쌓고(최대 `UNDO_LIMIT`) ⌘Z·Ctrl+Z로 하나씩 되돌린다.
// 입력 칸 안의 ⌘Z는 브라우저 것이다.
import { useEffect, useRef } from "react";

export const UNDO_LIMIT = 20;

export interface History<S> {
  past: S[];
  present: S;
}

/** `next`를 지금 값으로 하고 앞의 값을 쌓는다(같은 값이면 그대로). */
export function record<S>(h: History<S>, next: S): History<S> {
  return next === h.present
    ? h
    : { past: [...h.past, h.present].slice(-UNDO_LIMIT), present: next };
}

export function undo<S>(h: History<S>): History<S> {
  const prev = h.past.at(-1);
  return prev ? { past: h.past.slice(0, -1), present: prev } : h;
}

/** 입력 칸 밖의 ⌘Z·Ctrl+Z(Shift 없이)에 `back`을 부른다(늘 마지막에 그린 `back`). */
export function useUndoKey(back: () => void): void {
  const ref = useRef(back);
  useEffect(() => {
    ref.current = back;
  });
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (
        (e.metaKey || e.ctrlKey) &&
        !e.shiftKey &&
        e.key.toLowerCase() === "z" &&
        !(e.target as Element | null)?.closest?.("input, textarea, select, [contenteditable]")
      ) {
        e.preventDefault();
        ref.current();
      }
    };
    document.addEventListener("keydown", key);
    return () => document.removeEventListener("keydown", key);
  }, []);
}
