// 바뀜 알림(만들기 개편 설계 §4.5): 화면 읽기에 읽히는 `aria-live` 줄 하나("풀: local로 바뀜", "문제 2개"). 초점은 옮기지 않는다.
import { useState } from "react";

/** 알릴 글과 알리기 */
export function useAnnounce(): [string, (text: string) => void] {
  return useState("");
}

/** 알림 줄(보이지 않음) — 작성기마다 하나 */
export function Announcer({ text }: { text: string }) {
  return (
    <div role="status" className="sr-only">
      {text}
    </div>
  );
}
