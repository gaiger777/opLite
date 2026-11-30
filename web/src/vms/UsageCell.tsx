// VM 목록의 사용 칸(계획 80-6): 56px 미니 차트 + 지금 값. 꺼진 VM은 "—", 노드가 닿지 않거나 옛 노드면 그 까닭.
import { cn } from "cn";
import { useTranslation } from "react-i18next";

import type { Vm } from "@/api/types";
import { formatValue } from "@/charts/format";
import { Sparkline } from "@/dashboard/Sparkline";
import { lastValue, type VmUsage, vmTrend } from "@/dashboard/usage";
import { rateText } from "@/dashboard/VmUsageWidget";

const pctText = (v: number) => `${Math.round(v)} %`;
const memText = (v: number) => formatValue(v, "mib").replace(/^(\d{2,})\.\d /, "$1 ");

export function UsageCell({
  vm,
  usage,
  resource,
  stacked = false,
}: {
  vm: Vm;
  usage: VmUsage | undefined;
  resource: "cpu" | "mem" | "io";
  /** 휴대폰 카드: 차트 아래에 이름·값 */
  stacked?: boolean;
}) {
  const { t } = useTranslation();
  if (vm.status.phase !== "running" || !usage || usage.usage === "stopped") {
    return <span className="text-muted-foreground">—</span>;
  }
  if (usage.usage !== "ok") {
    return <span className="text-xs text-muted-foreground">{t(`home.usage.${usage.usage}`)}</span>;
  }
  const trend = vmTrend(usage.samples);
  const values = trend[resource];
  const format = resource === "cpu" ? pctText : resource === "mem" ? memText : rateText;
  const now = lastValue(values);
  const text = now === null ? "—" : format(now);
  const name = t(`vms.use.${resource}`);
  const chart = (
    <Sparkline
      values={values}
      times={trend.t}
      resource={resource}
      max={resource === "cpu" ? 100 : resource === "mem" ? vm.spec.memory_mib : undefined}
      format={format}
      className={cn("h-6 shrink-0", stacked ? "w-full" : "w-14")}
      label={t("vms.sparkOf", { name, vm: vm.name, value: text })}
    />
  );
  if (stacked) {
    return (
      <div className="flex min-w-0 flex-col gap-0.5">
        {chart}
        <span className="truncate text-xs tabular-nums">
          {name} {text}
        </span>
      </div>
    );
  }
  return (
    <span className="flex items-center gap-2">
      {chart}
      <span className="min-w-14 text-right text-[13px] font-medium tabular-nums">{text}</span>
    </span>
  );
}
