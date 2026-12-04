import { type RefObject, useEffect, useState } from "react";

/**
 * 칸(`ref`)이 `rem`보다 좁은지(홈의 노드 표·VM별 사용량 표 — 들지 않으면 카드로, 카드 안 가로 스크롤 대신). 폭을 모르면(그리기
 * 전·시험의 jsdom) 좁지 않다고 본다. `off`이면 재지 않는다(휴대폰은 이미 카드).
 */
export function useNarrow(ref: RefObject<HTMLElement | null>, rem: number, off = false) {
  const [narrow, setNarrow] = useState(false);
  useEffect(() => {
    const el = ref.current;
    if (!el || off) return;
    const update = () =>
      setNarrow(
        el.clientWidth > 0 &&
          el.clientWidth < rem * parseFloat(getComputedStyle(document.documentElement).fontSize),
      );
    update();
    const observer = new ResizeObserver(update);
    observer.observe(el);
    return () => observer.disconnect();
  }, [ref, rem, off]);
  return narrow;
}
