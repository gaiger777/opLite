import { cn } from "cn";
import { useTranslation } from "react-i18next";

import { formatStamp, formatTime } from "@/lib/format";

/**
 * 정확한 시각 한 칸(`2026-12-02 20:41:07`, 해는 늘) — 제품 전체의 하나뿐인 시각 칸이다(목록·카드·홈·알림 서랍). 고정폭
 * 숫자·한 줄, 올리면 긴 날짜(시간대). 상대 낱말("방금"·"3분 전")을 쓰지 않아 시간이 흘러도 글이 바뀌지 않는다. 꼴의 자릿수가
 * 늘 같아 시각 열이 나란하다. 읽을 수 없는 시각은 "—".
 */
export function Stamp({
  time,
  className,
  hint,
}: {
  time: Date;
  className?: string;
  /** 풍선 글(기본은 긴 날짜) — 다음 실행의 "4시간 후"처럼 */
  hint?: string;
}) {
  const { i18n } = useTranslation();
  if (Number.isNaN(time.getTime())) {
    return <span className={className}>—</span>;
  }
  return (
    <time
      dateTime={time.toISOString()}
      title={hint ?? formatTime(time, i18n.language)}
      className={cn("whitespace-nowrap tabular-nums", className)}
    >
      {formatStamp(time)}
    </time>
  );
}
