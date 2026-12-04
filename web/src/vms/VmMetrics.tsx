import { Suspense } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import type { Vm } from "@/api/types";
import { MetricCharts } from "@/charts/MetricChart";
import { useVmHistory, VM_CHARTS } from "@/charts/metrics";
import { RangePicker } from "@/charts/RangePicker";
import { useTimeRange } from "@/charts/useTimeRange";
import { Skeleton } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { isUnavailable, periodOfRange, useUsageVm } from "@/usage/api";
import { VmUsageView } from "@/usage/lazy";
import { defaultStep } from "@/usage/model";
import { NetworkTotals } from "@/usage/NetworkTotals";

const VIEWS = ["metrics", "usage"] as const;
type View = (typeof VIEWS)[number];

/**
 * VM 상세의 "모니터" 탭: 보기 전환 `[지표 | 사용량]`(`?view=usage` — 탭 수 7 그대로, 계획 87-6 설계 §10.4)과 범위 고르기(두 보기가
 * 나눠 씀). 지표는 차트 넷(기록은 VM의 주인 노드가 답한다) — 네트워크 차트 머리에 이 기간의 받은/보낸 패킷·바이트(사용량 장부).
 * 사용량은 할당 계단·막대(늦게 받는 조각). 계량이 없는 서버(404)면 전환과 기간 합이 없다.
 */
export function VmMetrics({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const [range, setRange] = useTimeRange();
  const [params, setParams] = useSearchParams();
  const view: View = params.get("view") === "usage" ? "usage" : "metrics";
  const history = useVmHistory(vm.id, range, view === "metrics");
  // 네트워크 차트 머리의 기간 합과 사용량 보기가 같은 답을 나눠 쓴다(같은 기간·단위)
  const period = periodOfRange(range);
  const usage = useUsageVm(vm.id, period, defaultStep(period));
  const metered = !isUnavailable(usage.error);
  // 보기 바꾸기는 기록을 하나 더한다(뒤로 가기가 앞 보기로)
  const setView = (next: View) =>
    setParams((p) => {
      if (next === "usage") {
        p.set("view", "usage");
      } else {
        p.delete("view");
      }
      return p;
    });
  const totals =
    usage.data && usage.data.started_ms !== undefined ? <NetworkTotals data={usage.data} /> : null;
  return (
    <section aria-labelledby="vm-metrics" className="flex flex-col gap-4 pt-2">
      {/* 차트 제목(h3) 위의 제목 — 탭 이름이 이미 보이므로 읽어 주기만(axe heading-order) */}
      <h2 id="vm-metrics" className="sr-only">
        {t("vms.tab.monitor")}
      </h2>
      <div className="flex flex-wrap items-center justify-end gap-2">
        {(metered || view === "usage") && (
          <ToggleGroup
            type="single"
            variant="outline"
            size="sm"
            spacing={0}
            value={view}
            onValueChange={(v) => v && setView(v as View)}
            aria-label={t("metrics.view.label")}
            className="mr-auto"
          >
            {VIEWS.map((v) => (
              <ToggleGroupItem key={v} value={v} className="px-3 text-xs">
                {t(`metrics.view.${v}`)}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
        )}
        <RangePicker value={range} onChange={setRange} />
      </div>
      {view === "usage" ? (
        <Suspense fallback={<Skeleton className="h-40 w-full" />}>
          <VmUsageView vmKey={vm.id} period={period} />
        </Suspense>
      ) : (
        <MetricCharts
          specs={VM_CHARTS}
          series={history.data}
          range={range}
          query={history}
          extras={{ network: totals }}
        />
      )}
    </section>
  );
}
