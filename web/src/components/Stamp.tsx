import { cn } from "cn";
import { useTranslation } from "react-i18next";

import { formatStamp, formatTime } from "@/lib/format";

/**
 * 정확한 시각 한 칸(`12-02 20:41:07`, 올해가 아니면 해도) — 고정폭 숫자·한 줄, 올리면 긴 날짜. 목록·카드의 시각은 이것으로
 * 보인다(상대 낱말을 쓰지 않는다). 읽을 수 없는 시각은 "—".
 */
export function Stamp({ time, className }: { time: Date; className?: string }) {
  const { i18n } = useTranslation();
  if (Number.isNaN(time.getTime())) {
    return <span className={className}>—</span>;
  }
  return (
    <time
      dateTime={time.toISOString()}
      title={formatTime(time, i18n.language)}
      className={cn("whitespace-nowrap tabular-nums", className)}
    >
      {formatStamp(time)}
    </time>
  );
}
