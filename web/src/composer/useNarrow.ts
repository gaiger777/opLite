// 작성기 폭 갈래(만들기 개편 설계 §4.5 — VM 빌더에서 옮김): 1280px 밑은 한 칸으로 쌓고, 640px 밑(휴대폰)은 고르기 창이 아래
// 서랍이 된다.
import { useEffect, useState } from "react";

/** 1280px 밑(한 칸으로 쌓음 — 계획 77-5) */
export const NARROW = "(max-width: 1279px)";
/** 휴대폰 폭(고르기 창이 아래 서랍이 됨) */
export const PHONE = "(max-width: 639px)";

/** 미디어 질의가 맞는지(바뀌면 다시 그림) */
export function useMedia(query: string): boolean {
  const [on, setOn] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const media = window.matchMedia(query);
    const change = () => setOn(media.matches);
    media.addEventListener?.("change", change);
    return () => media.removeEventListener?.("change", change);
  }, [query]);
  return on;
}

export function useNarrow(): boolean {
  return useMedia(NARROW);
}

export function usePhone(): boolean {
  return useMedia(PHONE);
}
