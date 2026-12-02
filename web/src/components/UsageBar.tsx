import { cn } from "cn";
import { useTranslation } from "react-i18next";

import { Bar, meterLevel, percentText, Tag, valueText } from "@/components/UsageMeter";

/**
 * 목록 칸·상세 개요의 사용량 **한 줄**(계획 85 진단 C11): 막대 + 숫자("6.0 / 38.6 GiB · 16 %"). 홈 자원 카드(`UsageMeter`)와
 * 같은 막대·수준 색(주의 80 %·위험 95 % — 늘 글과 함께)·읽어 주기를 쓴다. `kind="use"`는 지금 쓰는 양(색 막대),
 * `"alloc"`은 할당(고정 — 정상이면 중립 회색 막대)이다. 줄 이름("사용"·"할당")은 열 머리가 말하므로 읽어 주기에만 있다.
 */
export function UsageBar({
  label,
  kind = "use",
  value,
  total,
  text,
  className,
}: {
  /** 무엇의 사용량인지(읽어 주기 이름 — "메모리", "svc01 풀 local") */
  label: string;
  kind?: "use" | "alloc";
  value: number;
  /** 100 %가 되는 값. 0 이하면 "—" */
  total: number;
  /** 절대값 글("6.0 / 38.6 GiB") — 주면 백분율 앞에 보인다 */
  text?: string;
  className?: string;
}) {
  const { t } = useTranslation();
  const row = { name: t(kind === "use" ? "meter.used" : "meter.allocated"), value, total, text };
  const level = meterLevel(row);
  const percent = percentText(value, total);
  return (
    <div
      role="meter"
      aria-label={`${label} ${row.name}`}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={total > 0 ? Math.min(100, Math.round((value / total) * 100)) : 0}
      aria-valuetext={valueText(t, row, level)}
      data-slot="usage-bar"
      data-kind={kind}
      data-level={level}
      className={cn("flex min-w-0 items-center gap-2 whitespace-nowrap", className)}
    >
      <div className="w-20 shrink-0">
        <Bar row={row} level={level} size={kind === "use" ? "sm" : "inline"} />
      </div>
      <span className="min-w-0 truncate text-xs text-muted-foreground tabular-nums">
        {text ? `${text} · ${percent}` : percent}
      </span>
      <Tag row={row} level={level} short />
    </div>
  );
}
