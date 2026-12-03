// 차트 하나의 기간 고르기(대시보드 2차 — 사용자: "1시간·1일·1주·1개월·1년을 각 차트별로"): 카드 머리에 드는 작은 다섯 칸.
// 짧은 글("1달")이 보이고 올리면 온 이름("1개월")이다. 화살표 키로 옮겨 다닌다(radix ToggleGroup — 탭 한 번에 지나간다).
import { cn } from "cn";
import { ToggleGroup } from "radix-ui";
import { useTranslation } from "react-i18next";

import { RANGES, type Range } from "@/charts/metrics";

export function ChartRange({
  name,
  value,
  onChange,
  className,
}: {
  /** 무엇의 기간인지(읽어 주기 이름 — "CPU 차트 기간") */
  name: string;
  value: Range;
  onChange(range: Range): void;
  className?: string;
}) {
  const { t } = useTranslation();
  return (
    <ToggleGroup.Root
      type="single"
      value={value}
      // 누른 것을 다시 누르면 빈 값이 온다. 기간은 늘 하나다.
      onValueChange={(v) => v && onChange(v as Range)}
      aria-label={t("home.rangeOf", { name })}
      data-chart-range
      className={cn("inline-flex w-fit shrink-0 rounded-md bg-muted/70 p-0.5", className)}
    >
      {RANGES.map((range) => (
        <ToggleGroup.Item
          key={range}
          value={range}
          title={t(`home.range.${range}`)}
          className="rounded-[5px] px-1.5 py-0.5 text-[11px] leading-4 whitespace-nowrap text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring data-[state=on]:bg-card data-[state=on]:font-medium data-[state=on]:text-foreground data-[state=on]:shadow-xs"
        >
          {t(`home.rangeShort.${range}`)}
        </ToggleGroup.Item>
      ))}
    </ToggleGroup.Root>
  );
}

/**
 * "5초마다 갱신"·"1분마다 갱신": 차트가 새 점을 받는 간격을 말한다(사용자가 실시간인지 짐작하지 않게). 새 점이 오지 않고 있으면
 * (`stalled` — 읽기 실패·모든 노드가 답하지 않음) 갱신한다고 말하지 않고 "갱신 멈춤"이다.
 */
export function RefreshNote({
  secs,
  stalled = false,
  className,
}: {
  secs: number;
  stalled?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  return (
    <span
      data-refresh={stalled ? "stalled" : secs}
      className={cn(
        "whitespace-nowrap",
        stalled ? "text-warning-fg" : "text-muted-foreground",
        className,
      )}
    >
      {stalled
        ? t("home.stalled")
        : secs < 60
          ? t("home.everySecs", { count: secs })
          : t("home.everyMins", { count: Math.round(secs / 60) })}
    </span>
  );
}
