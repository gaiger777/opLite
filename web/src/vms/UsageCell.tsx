// VM 목록의 사용 칸(계획 80-6): 56px 미니 차트 + 지금 값. 꺼진 VM은 "—", 노드가 닿지 않거나 옛 노드면 그 까닭.
import { cn } from "cn";
import { useTranslation } from "react-i18next";

import type { Vm } from "@/api/types";
import { NetText } from "@/dashboard/NetText";
import { Sparkline } from "@/dashboard/Sparkline";
import { lastValue, memText, pctText, rateText, type VmUsage, vmTrend } from "@/dashboard/usage";

export function UsageCell({
  vm,
  usage,
  resource,
  stacked = false,
}: {
  vm: Vm;
  usage: VmUsage | undefined;
  resource: "cpu" | "mem" | "io" | "net";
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
  // 네트워크는 받기·보내기(차트는 둘의 합) — 홈 VM 위젯과 같은 글
  const rx = lastValue(trend.rx);
  const tx = lastValue(trend.tx);
  const net = resource === "net";
  const text =
    now === null
      ? "—"
      : net
        ? t("home.netNow", { rx: rateText(rx ?? 0), tx: rateText(tx ?? 0) })
        : format(now);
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
      <div className={cn("flex min-w-0 flex-col gap-0.5", net && "col-span-2")}>
        {chart}
        <span className="truncate text-xs tabular-nums">
          {name} {net ? <NetText rx={rx} tx={tx} /> : text}
        </span>
      </div>
    );
  }
  return (
    <span className="flex items-center gap-2">
      {chart}
      <span className="min-w-[4.5rem] text-right text-[13px] font-medium tabular-nums">
        {net ? <NetText rx={rx} tx={tx} stacked /> : text}
      </span>
    </span>
  );
}
