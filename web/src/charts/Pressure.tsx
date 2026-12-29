// 계획 111-3: 기다림 지표 — 노드의 CPU steal·I/O 대기·디스크 지연, VM의 CPU 대기(vSphere "CPU ready")·디스크 지연. 실시간 표본(지난
// 1분의 마지막 점)에만 있고 기록(차트)에는 없으므로 차트 위 한 줄로 지금 값을 보인다. 값을 모르면(옛 노드·macOS·I/O 없음) 그 칸을
// 빼고, 모두 모르면 줄이 없다.
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { formatMib } from "@/lib/format";
import { useNodeSample } from "@/physical/api";

const REFRESH_MS = 5_000;

interface Item {
  id: string;
  value: number | undefined;
  unit: "percent" | "ms" | "mib" | "rate";
}

function PressureLine({ items }: { items: Item[] }) {
  const { t } = useTranslation();
  const known = items.filter((i) => i.value !== undefined && Number.isFinite(i.value));
  if (known.length === 0) {
    return null;
  }
  return (
    <p className="flex flex-wrap gap-x-4 gap-y-1 text-sm" data-pressure="">
      <span className="text-muted-foreground">{t("metrics.pressure.now")}</span>
      {known.map((i) => (
        <span key={i.id} title={t(`metrics.pressure.help.${i.id}`)}>
          {t(`metrics.pressure.${i.id}`)}{" "}
          <span className="font-medium tabular-nums">
            {i.unit === "percent"
              ? `${i.value!.toFixed(1)} %`
              : i.unit === "mib"
                ? formatMib(i.value!)
                : i.unit === "rate"
                  ? `${formatMib(Math.round(i.value! / 1048576))}/s`
                  : `${i.value!.toFixed(i.value! < 10 ? 2 : 0)} ms`}
          </span>
        </span>
      ))}
    </p>
  );
}

/** 노드의 기다림 지표 */
export function NodePressure({ node }: { node: string }) {
  const sample = useNodeSample(node);
  const s = sample.data;
  return (
    <PressureLine
      items={[
        { id: "steal", value: s?.cpu_steal ?? undefined, unit: "percent" },
        { id: "iowait", value: s?.cpu_iowait ?? undefined, unit: "percent" },
        { id: "diskLatency", value: s?.disk_latency_ms ?? undefined, unit: "ms" },
      ]}
    />
  );
}

/** VM의 기다림 지표 */
export function VmPressure({ vm }: { vm: string }) {
  const api = useApi();
  const sample = useQuery({
    queryKey: ["metrics", "vm", vm, "latest"],
    queryFn: () =>
      call(
        api.GET("/vms/{key}/metrics", {
          params: { path: { key: vm }, query: { since: Date.now() - 60_000 } },
        }),
      ),
    select: (series) => series.samples.at(-1),
    refetchInterval: REFRESH_MS,
    retry: false,
  });
  const s = sample.data;
  return (
    <PressureLine
      items={[
        { id: "cpuWait", value: s?.cpu_wait ?? undefined, unit: "percent" },
        { id: "diskLatency", value: s?.disk_latency_ms ?? undefined, unit: "ms" },
        // 되찾은 메모리(계획 188)는 있을 때만 보인다.
        { id: "compressed", value: s?.memory?.compressed_mib || undefined, unit: "mib" },
        { id: "swapped", value: s?.memory?.swapped_mib || undefined, unit: "mib" },
        { id: "balloon", value: s?.memory?.balloon_mib || undefined, unit: "mib" },
        { id: "refault", value: s?.memory?.refault_bps || undefined, unit: "rate" },
      ]}
    />
  );
}
