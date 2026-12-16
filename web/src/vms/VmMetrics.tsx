import { Suspense } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import type { Vm } from "@/api/types";
import { MetricCharts } from "@/charts/MetricChart";
import { VmPressure } from "@/charts/Pressure";
import { useVmHistory, VM_CHARTS } from "@/charts/metrics";
import { RangePicker } from "@/charts/RangePicker";
import { useTimeRange } from "@/charts/useTimeRange";
import { Skeleton } from "@/components/ui/skeleton";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { usePermissions } from "@/auth/usePermissions";
import { FLOW_OBSERVE, useClusterFeature } from "@/flows/feature";
import { VmFlowsView } from "@/flows/lazy";
import { useFlowStrings } from "@/flows/strings";
import { isUnavailable, periodOfRange, useUsageVm } from "@/usage/api";
import { VmUsageView } from "@/usage/lazy";
import { defaultStep } from "@/usage/model";
import { NetworkTotals } from "@/usage/NetworkTotals";

const VIEWS = ["metrics", "usage", "flows"] as const;
type View = (typeof VIEWS)[number];

/**
 * VM 상세의 "모니터" 탭: 보기 전환 `[지표 | 사용량]`(`?view=usage` — 탭 수 7 그대로, 계획 87-6 설계 §10.4)과 범위 고르기(두 보기가
 * 나눠 씀). 지표는 차트 넷(기록은 VM의 주인 노드가 답한다) — 네트워크 차트 머리에 이 기간의 받은/보낸 패킷·바이트(사용량 장부).
 * 사용량은 할당 계단·막대(늦게 받는 조각). 계량이 없는 서버(404)면 전환과 기간 합이 없다.
 * 흐름(계획 89-8 — `?view=flows`)은 이 VM의 흐름 표(늦게 받는 조각·문구): 모든 노드가 `flow-observe`를 알고 `network.flows`가
 * 어디엔가 있을 때만 보기에 있다.
 */
export function VmMetrics({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const [range, setRange] = useTimeRange();
  const [params, setParams] = useSearchParams();
  const perms = usePermissions();
  const observe = useClusterFeature(FLOW_OBSERVE);
  const flowsOk = perms.anywhere("network.flows") && (observe === "yes" || observe === "unknown");
  const flowStrings = useFlowStrings(flowsOk);
  const raw = params.get("view");
  const view: View = raw === "usage" ? "usage" : raw === "flows" && flowsOk ? "flows" : "metrics";
  const history = useVmHistory(vm.id, range, view === "metrics");
  // 네트워크 차트 머리의 기간 합과 사용량 보기가 같은 답을 나눠 쓴다(같은 기간·단위)
  const period = periodOfRange(range);
  const usage = useUsageVm(vm.id, period, defaultStep(period));
  const metered = !isUnavailable(usage.error);
  // 보기 바꾸기는 기록을 하나 더한다(뒤로 가기가 앞 보기로)
  const setView = (next: View) =>
    setParams((p) => {
      if (next !== "metrics") {
        p.set("view", next);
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
        {(metered || (flowsOk && flowStrings) || view !== "metrics") && (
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
            {VIEWS.filter(
              (v) =>
                v === "metrics" ||
                (v === "usage" ? metered || view === "usage" : flowsOk && flowStrings),
            ).map((v) => (
              <ToggleGroupItem key={v} value={v} className="px-3 text-xs">
                {/* 흐름 보기 이름은 늦게 받는 문구(첫 화면 묶음 예산) */}
                {t(v === "flows" ? "flows.vm.view" : `metrics.view.${v}`)}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
        )}
        <RangePicker value={range} onChange={setRange} />
      </div>
      {view === "flows" ? (
        <Suspense fallback={<Skeleton className="h-40 w-full" />}>
          <VmFlowsView vm={vm} range={range} />
        </Suspense>
      ) : view === "usage" ? (
        <Suspense fallback={<Skeleton className="h-40 w-full" />}>
          <VmUsageView vmKey={vm.id} period={period} />
        </Suspense>
      ) : (
        <>
          <VmPressure vm={vm.id} />
          <MetricCharts
            specs={VM_CHARTS}
            series={history.data}
            range={range}
            query={history}
            extras={{ network: totals }}
          />
        </>
      )}
    </section>
  );
}
