// VM 목록의 사용 칸(계획 80-6): 48px 미니 차트 + 지금 값. 꺼진 VM은 "—", 노드가 닿지 않거나 옛 노드면 그 까닭.
import { cn } from "cn";
import { useTranslation } from "react-i18next";

import type { Vm } from "@/api/types";
import { percentText } from "@/components/UsageMeter";
import { NetText } from "@/dashboard/NetText";
import { Sparkline } from "@/dashboard/Sparkline";
import { lastValue, memText, pctText, rateText, type VmUsage, vmTrend } from "@/dashboard/usage";
import { guestMemory } from "@/vms/facts";
import type { GuestInfoResponse } from "@/vms/guest";

export function UsageCell({
  vm,
  usage,
  guest,
  resource,
  stacked = false,
}: {
  vm: Vm;
  usage: VmUsage | undefined;
  /** 게스트 정보의 답 — 메모리 %는 게스트가 알린 값으로만 낸다 */
  guest: GuestInfoResponse | undefined;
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
  const nodeMem = resource === "mem" && now !== null && t("home.memNode", { size: memText(now) });
  const mem = nodeMem ? guestMemory(vm, guest) : null;
  const memPct = mem && percentText(mem.used, mem.total);
  const text =
    now === null
      ? "—"
      : net
        ? t("home.netNow", { rx: rateText(rx ?? 0), tx: rateText(tx ?? 0) })
        : nodeMem
          ? [memPct, nodeMem].filter(Boolean).join(" · ")
          : format(now);
  const name = t(`vms.use.${resource}`);
  const chart = (
    <Sparkline
      values={values}
      times={trend.t}
      resource={resource}
      max={resource === "cpu" ? 100 : resource === "mem" ? vm.spec.memory_mib : undefined}
      format={format}
      className={cn("h-6 shrink-0", stacked ? "w-full" : "w-12")}
      label={t("vms.sparkOf", { name, vm: vm.name, value: text })}
    />
  );
  if (stacked) {
    return (
      <div className={cn("flex min-w-0 flex-col gap-0.5", net && "col-span-2")}>
        {chart}
        <span
          className={cn("text-xs tabular-nums", nodeMem ? "break-keep" : "truncate")}
          title={nodeMem ? t("home.memNodeTip") : undefined}
        >
          {name}{" "}
          {net ? (
            <NetText rx={rx} tx={tx} />
          ) : nodeMem ? (
            <>
              {memPct && `${memPct} · `}
              <span className="whitespace-nowrap">{nodeMem}</span>
            </>
          ) : (
            text
          )}
        </span>
      </div>
    );
  }
  return (
    <span className="flex items-center gap-2">
      {chart}
      <span
        className="min-w-[4.5rem] text-right text-[13px] font-medium tabular-nums"
        title={nodeMem ? t("home.memNodeTip") : undefined}
      >
        {net ? (
          <NetText rx={rx} tx={tx} stacked />
        ) : memPct ? (
          <>
            <span className="block">{memPct}</span>
            <span className="block text-xs font-normal whitespace-nowrap text-muted-foreground">
              {nodeMem}
            </span>
          </>
        ) : (
          text
        )}
      </span>
    </span>
  );
}
