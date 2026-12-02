import { cn } from "cn";
import { useTranslation } from "react-i18next";

import { formatStamp, formatTime } from "@/lib/format";

/**
 * 정확한 시각 한 칸(`12-02 20:41:07`, 올해가 아니면 해도) — 제품 전체의 하나뿐인 시각 칸이다(목록·카드·홈·알림 서랍). 고정폭
 * 숫자·한 줄, 올리면 긴 날짜(해·시간대). 상대 낱말("방금"·"3분 전")을 쓰지 않아 시간이 흘러도 글이 바뀌지 않는다. 칸의 폭은
 * 해가 붙은 꼴(`2025-12-31 23:59:59`)에 맞춰 잡아 둔다 — 새해 앞뒤로 줄마다 꼴이 달라도 시각 열이 나란하다(자리만 만드는
 * 글은 CSS로 그려 줄의 글·읽어 주기에 들지 않는다). 폭이 이미 정해진 표의 열이나 문장 안에서는 `fit`으로 글 폭만큼만 쓴다.
 * 읽을 수 없는 시각은 "—".
 */
export function Stamp({
  time,
  fit = false,
  className,
}: {
  time: Date;
  /** 자리를 잡아 두지 않고 글 폭만큼만(고정 폭 표 열·문장 안) */
  fit?: boolean;
  className?: string;
}) {
  const { i18n } = useTranslation();
  if (Number.isNaN(time.getTime())) {
    return <span className={className}>—</span>;
  }
  return (
    <time
      dateTime={time.toISOString()}
      title={formatTime(time, i18n.language)}
      className={cn(
        "whitespace-nowrap tabular-nums",
        !fit && "inline-grid justify-items-end",
        className,
      )}
    >
      {fit ? (
        formatStamp(time)
      ) : (
        <>
          <span
            aria-hidden
            data-label="0000-00-00 00:00:00"
            className="invisible col-start-1 row-start-1 h-0 overflow-hidden after:content-[attr(data-label)]"
          />
          <span className="col-start-1 row-start-1">{formatStamp(time)}</span>
        </>
      )}
    </time>
  );
}
