// 네트워크 값 글(받기·보내기): 눈에는 화살표(↓ 받기 · ↑ 보내기), 화면 읽기에는 낱말. 노드 카드·노드 표·VM 표가 함께 쓴다.
import { cn } from "cn";
import { useTranslation } from "react-i18next";

import { rateText } from "@/dashboard/usage";

/** `stacked`: 좁은 값 칸에 두 줄(VM 표), 아니면 한 줄 "↓ 1 MiB/s · ↑ 2 MiB/s" */
export function NetText({
  rx,
  tx,
  stacked = false,
  className,
}: {
  rx: number | null;
  tx: number | null;
  stacked?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  if (rx === null && tx === null) return <span className={className}>—</span>;
  const part = (arrow: string, word: string, v: number | null) => (
    <span>
      <span aria-hidden>{arrow} </span>
      <span className="sr-only">{word} </span>
      {v === null ? "—" : rateText(v)}
    </span>
  );
  return (
    <span className={cn(stacked ? "flex flex-col text-[11px] leading-3.5" : "", className)}>
      {part("↓", t("home.netRx"), rx)}
      {!stacked && <span aria-hidden> · </span>}
      {!stacked && <span className="sr-only">, </span>}
      {part("↑", t("home.netTx"), tx)}
    </span>
  );
}
