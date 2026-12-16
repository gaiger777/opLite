import { cn } from "cn";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useClusterHistory } from "@/charts/metrics";
import { meterLevel, METER_TOKEN, percentText } from "@/components/UsageMeter";
import { Sparkline } from "@/dashboard/Sparkline";
import { useCapacity } from "@/physical/api";
import { clusterDisks } from "@/physical/disks";

/** 막대를 그리는 노드 수(나머지는 "+N" — 노드 화면) */
const NODES_SHOWN = 6;

/** 열의 시각(시작 + 칸 × 간격) */
const timesOf = (start: number, step: number, n: number) =>
  Array.from({ length: n }, (_, i) => start + i * step);

/** 사용률 하나: 이름·지금 값(사용 수준 색)·24시간 스파크라인(있으면) */
function Figure({
  id,
  name,
  value,
  total,
  spark,
}: {
  id: "cpu" | "mem" | "io";
  name: string;
  value: number | undefined;
  total: number;
  spark?: { values: (number | null)[]; times: number[] };
}) {
  const { t } = useTranslation();
  const known = value !== undefined && total > 0;
  const level = known ? meterLevel({ value, total }) : "ok";
  const text = known ? percentText(value, total) : "—";
  return (
    <div data-res={id} className="flex min-w-0 items-center gap-2">
      <span className="flex flex-col">
        <span className="text-xs text-muted-foreground">{name}</span>
        <span
          className={cn(
            "text-base leading-tight font-[650] tabular-nums",
            level !== "ok" && (level === "danger" ? "text-danger-fg" : "text-warning-fg"),
          )}
        >
          {text}
        </span>
      </span>
      {spark && spark.values.length > 1 && (
        <Sparkline
          values={spark.values}
          times={spark.times}
          resource={id}
          max={100}
          label={t("home.resLine.spark", { name, now: text })}
          format={(v) => `${Math.round(v)} %`}
          className="w-24 shrink-0"
        />
      )}
    </div>
  );
}

/**
 * 홈 자원 줄(계획 115, 설계 §1): CPU·메모리·저장소의 지금 사용률(`/capacity` — 큰 자원 카드와 같은 값)과 CPU·메모리의 24시간
 * 스파크라인(`/metrics/cluster?range=day`), 노드별 CPU 막대(가장 바쁜 노드가 왼쪽). 한 줄 높이라 상태 띠·두 칸과 함께 1440×900
 * 첫 화면에 든다. 자세한 것은 아래 자원 카드(자원 줄 위젯)와 노드별 현황.
 */
export function ResourceLine() {
  const { t } = useTranslation();
  const capacity = useCapacity();
  const history = useClusterHistory("day");
  const totals = capacity.data?.totals;
  const disks = capacity.data ? clusterDisks(capacity.data) : undefined;
  const h = history.data;
  const n = h?.columns?.cpu?.avg.length ?? 0;
  const times = h ? timesOf(h.start, h.step_ms, n) : [];
  const memPct = h?.columns?.mem_used?.avg.map((used, i) => {
    const total = h.columns?.mem_total?.avg[i];
    return used == null || !total ? null : (used / total) * 100;
  });
  const nodes = (capacity.data?.nodes ?? [])
    .filter((node) => node.online)
    .sort((a, b) => (b.cpu.use_pct ?? -1) - (a.cpu.use_pct ?? -1));

  return (
    <section
      aria-label={t("home.resLine.title")}
      data-resource-line-row
      className="flex flex-wrap items-center gap-x-6 gap-y-2 rounded-xl border bg-card px-4 py-2.5 shadow-xs"
    >
      <Figure
        id="cpu"
        name={t("home.cpu")}
        value={totals?.cpu.use_pct}
        total={100}
        spark={h?.columns?.cpu ? { values: h.columns.cpu.avg, times } : undefined}
      />
      <Figure
        id="mem"
        name={t("home.memory")}
        value={totals?.memory.used_mib}
        total={totals?.memory.total_mib ?? 0}
        spark={memPct ? { values: memPct, times } : undefined}
      />
      <Figure id="io" name={t("home.storage")} value={disks?.used} total={disks?.total ?? 0} />
      {nodes.length > 0 && (
        <div className="flex min-w-0 flex-1 items-center gap-3 border-l pl-4 max-md:basis-full max-md:border-l-0 max-md:pl-0">
          <span className="text-xs text-muted-foreground">{t("home.resLine.nodes")}</span>
          <ul className="flex min-w-0 flex-wrap items-center gap-x-4 gap-y-1">
            {nodes.slice(0, NODES_SHOWN).map((node) => {
              const pct = node.cpu.use_pct;
              const level = pct === undefined ? "ok" : meterLevel({ value: pct, total: 100 });
              const text = pct === undefined ? "—" : percentText(pct, 100);
              return (
                <li key={node.id} data-node-bar={node.node}>
                  <Link
                    to={`/nodes/${encodeURIComponent(node.node)}`}
                    aria-label={t("home.resLine.nodeCpu", { node: node.node, value: text })}
                    className="flex items-center gap-1.5 text-xs underline-offset-4 hover:underline"
                  >
                    <span className="max-w-24 truncate font-medium">{node.node}</span>
                    <span aria-hidden className="h-1.5 w-12 overflow-hidden rounded-full bg-muted">
                      <span
                        className="block h-full rounded-full"
                        style={{
                          width: `${Math.min(100, pct ?? 0)}%`,
                          background: `var(${METER_TOKEN[level]})`,
                        }}
                      />
                    </span>
                    <span aria-hidden className="text-muted-foreground tabular-nums">
                      {text}
                    </span>
                  </Link>
                </li>
              );
            })}
            {nodes.length > NODES_SHOWN && (
              <li>
                <Link
                  to="/nodes"
                  className="text-xs text-muted-foreground underline-offset-4 hover:underline"
                >
                  +{nodes.length - NODES_SHOWN}
                </Link>
              </li>
            )}
          </ul>
        </div>
      )}
    </section>
  );
}
