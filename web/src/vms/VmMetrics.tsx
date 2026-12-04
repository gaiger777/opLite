import { useTranslation } from "react-i18next";

import type { Vm } from "@/api/types";
import { MetricCharts } from "@/charts/MetricChart";
import { useVmHistory, VM_CHARTS } from "@/charts/metrics";
import { RangePicker } from "@/charts/RangePicker";
import { useTimeRange } from "@/charts/useTimeRange";

/** VM 상세의 "모니터" 탭: 차트 넷(범위 고르기). 기록은 VM의 주인 노드가 답한다. */
export function VmMetrics({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const [range, setRange] = useTimeRange();
  const history = useVmHistory(vm.id, range);
  return (
    <section aria-labelledby="vm-metrics" className="flex flex-col gap-4 pt-2">
      {/* 차트 제목(h3) 위의 제목 — 탭 이름이 이미 보이므로 읽어 주기만(axe heading-order) */}
      <h2 id="vm-metrics" className="sr-only">
        {t("vms.tab.monitor")}
      </h2>
      <div className="flex justify-end">
        <RangePicker value={range} onChange={setRange} />
      </div>
      <MetricCharts specs={VM_CHARTS} series={history.data} range={range} query={history} />
    </section>
  );
}
