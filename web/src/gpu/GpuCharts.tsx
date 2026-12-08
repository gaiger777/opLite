import { useCallback } from "react";
import { useTranslation } from "react-i18next";

import { MetricChart } from "@/charts/MetricChart";
import type { ChartSpec, HistoryReply, Range } from "@/charts/metrics";

/** GPU 차트 하나(제목 `gpu.chart.<id>`·칸 이름 `gpu.field.<field>`) */
type GpuChartSpec = Omit<ChartSpec, "id"> & { id: string };

/** 노드 GPU 하나의 차트 넷(설계 §10.5): 사용률·메모리·온도·전력 */
export const GPU_CHARTS: GpuChartSpec[] = [
  { id: "gpuUtil", unit: "percent", fields: ["util", "mem_util"] },
  { id: "gpuMemory", unit: "mib", fields: ["fb_used_mib", "fb_total_mib"] },
  { id: "gpuTemp", unit: "celsius", fields: ["temp_c"] },
  { id: "gpuPower", unit: "watts", fields: ["power_w"] },
];

/** VM GPU(모든 GPU 합)의 차트 셋: 사용률·메모리·인코더/디코더 */
export const VM_GPU_CHARTS: GpuChartSpec[] = [
  { id: "gpuUtil", unit: "percent", fields: ["util", "mem_util"] },
  { id: "gpuMemory", unit: "mib", fields: ["fb_used_mib"] },
  { id: "gpuCodec", unit: "percent", fields: ["enc_util", "dec_util"] },
];

/** GPU 지표 차트 묶음(두 칸 격자). 제목·칸 이름은 GPU 문구(`gpu.chart.*`·`gpu.field.*`)다. */
export function GpuCharts({
  specs,
  series,
  range,
  query,
}: {
  specs: GpuChartSpec[];
  series: HistoryReply | undefined;
  range: Range;
  query: { isError: boolean; error: unknown };
}) {
  const { t } = useTranslation();
  const fieldLabel = useCallback((field: string) => t(`gpu.field.${field}`), [t]);
  return (
    <div className="grid grid-cols-1 gap-6 lg:grid-cols-2">
      {specs.map((spec) => (
        <MetricChart
          key={spec.id}
          spec={spec}
          series={series}
          range={range}
          query={query}
          title={t(`gpu.chart.${spec.id}`)}
          fieldLabel={fieldLabel}
        />
      ))}
    </div>
  );
}
