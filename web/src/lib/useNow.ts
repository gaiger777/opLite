import { useEffect, useState } from "react";

/** 지금 시각(ms) — `everyMs`마다 다시 그린다("3분 전"·"지난 24시간"처럼 시각에 기대는 글이 화면을 열어 둔 동안 낡지 않게) */
export function useNow(everyMs: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), everyMs);
    return () => clearInterval(timer);
  }, [everyMs]);
  return now;
}
