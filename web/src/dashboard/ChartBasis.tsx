// 확대한 클러스터 차트의 산출 방법: 무엇을 재는지, 노드 하나와 클러스터의 계산식, 노드별 값(더하면 차트의 값이 된다). 글은 서버의
// 측정기(`orbivisord/src/metrics`)와 모으기(`usage.ts`의 `clusterLive`, 서버의 `cluster_sum`)를 그대로 옮긴 것이라 함께 고친다.
import { useId } from "react";
import { useTranslation } from "react-i18next";

import { formatValue, type ChartSpec, type Range } from "@/charts/metrics";
import {
  Table,
  TableBody,
  TableCell,
  TableFooter,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";

/** 노드 하나의 값(칸마다: 1시간이면 끝 점, 더 길면 기간의 평균) */
export interface NodePart {
  name: string;
  cpus: number;
  values: Record<string, number | null | undefined>;
}

const MINUTE = 60_000;

const known = (v: number | null | undefined): v is number => v !== null && v !== undefined;

export function ChartBasis({
  spec,
  range,
  stepMs,
  parts,
  nodes,
}: {
  spec: ChartSpec;
  range: Range;
  /** 점 하나의 길이 */
  stepMs: number;
  parts: NodePart[];
  /** 합친 노드 수(`parts`보다 많으면 서버가 상위 노드만 준 것) */
  nodes: number;
}) {
  const { t } = useTranslation();
  const title = useId();
  const own = (key: string) => t(`home.basis.${spec.id}.${key}`);
  const live = range === "hour";
  const step =
    stepMs < 60 * MINUTE
      ? t("home.basis.minutes", { n: Math.round(stepMs / MINUTE) })
      : t("home.basis.hours", { n: +(stepMs / MINUTE / 60).toFixed(1) });
  const rows: [string, React.ReactNode][] = [
    ["measured", own("measured")],
    ["node", <Formula key="node">{own("node")}</Formula>],
    ["cluster", <Formula key="cluster">{own("cluster")}</Formula>],
    ["points", live ? t("home.basis.pointsLive") : t("home.basis.pointsOf", { step })],
    ["stats", `${t("home.basis.statsNote")} ${own("card")}`],
  ];
  return (
    <section aria-labelledby={title} className="flex flex-col gap-3 border-t pt-4 text-sm">
      <h3 id={title} className="font-medium">
        {t("home.basis.title")}
      </h3>
      <div className="grid items-start gap-x-8 gap-y-4 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
        <dl className="grid gap-x-4 gap-y-1 sm:grid-cols-[max-content_minmax(0,1fr)] sm:gap-y-2.5">
          {rows.map(([key, body]) => (
            <div key={key} className="contents">
              <dt className="text-muted-foreground max-sm:mt-2">{t(`home.basis.${key}`)}</dt>
              <dd className="min-w-0 leading-relaxed">{body}</dd>
            </div>
          ))}
        </dl>
        {parts.length > 0 && <Parts {...{ spec, live, parts, nodes }} />}
      </div>
    </section>
  );
}

const Formula = ({ children }: { children: React.ReactNode }) => (
  <span className="inline-block rounded-md bg-muted px-2 py-0.5 font-medium">{children}</span>
);

/** 노드별 값과 그것을 모은 값 */
function Parts({
  spec,
  live,
  parts,
  nodes,
}: {
  spec: ChartSpec;
  live: boolean;
  parts: NodePart[];
  nodes: number;
}) {
  const { t } = useTranslation();
  const name = t(live ? "home.basis.partsNow" : "home.basis.partsAvg");
  const cpu = spec.id === "cpu";
  const sum = (pick: (p: NodePart) => number | null | undefined) =>
    parts.some((p) => known(pick(p))) ? parts.reduce((a, p) => a + (pick(p) ?? 0), 0) : null;
  /** 쓰는 코어: 사용률 × 코어 수 */
  const busy = (p: NodePart) => (known(p.values.cpu) ? (p.values.cpu * p.cpus) / 100 : null);
  const cores = sum((p) => (known(p.values.cpu) ? p.cpus : null));
  const busyCores = sum(busy);
  const cells = (p: NodePart) =>
    cpu
      ? [formatValue(p.values.cpu, "percent"), String(p.cpus), fixed(busy(p))]
      : spec.fields.map((f) => formatValue(p.values[f], spec.unit));
  const total = cpu
    ? [
        formatValue(cores && busyCores !== null ? (busyCores * 100) / cores : null, "percent"),
        String(cores ?? "—"),
        fixed(busyCores),
      ]
    : spec.fields.map((f) =>
        formatValue(
          sum((p) => p.values[f]),
          spec.unit,
        ),
      );
  const heads = cpu
    ? [t("home.basis.use"), t("home.basis.cores"), t("home.basis.busyCores")]
    : spec.fields.map((f) => t(`metrics.field.${f}`));
  // 서버가 상위 노드만 주면 더한 값은 클러스터의 값이 아니다.
  const all = nodes <= parts.length;
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <div className="max-h-72 overflow-y-auto">
        <Table aria-label={name}>
          <TableHeader>
            <TableRow>
              <TableHead>{name}</TableHead>
              {heads.map((h) => (
                <TableHead key={h} className="text-right">
                  {h}
                </TableHead>
              ))}
            </TableRow>
          </TableHeader>
          <TableBody>
            {parts.map((p) => (
              <TableRow key={p.name}>
                <TableCell>{p.name}</TableCell>
                {cells(p).map((v, i) => (
                  <TableCell key={i} className="text-right tabular-nums">
                    {v}
                  </TableCell>
                ))}
              </TableRow>
            ))}
          </TableBody>
          {all && (
            <TableFooter>
              <TableRow>
                <TableCell>{t("home.basis.total")}</TableCell>
                {total.map((v, i) => (
                  <TableCell key={i} className="text-right tabular-nums">
                    {v}
                  </TableCell>
                ))}
              </TableRow>
            </TableFooter>
          )}
        </Table>
      </div>
      <p className="text-xs text-muted-foreground">
        {all
          ? t(live ? "home.basis.rounded" : "home.basis.roundedAvg")
          : t("home.basis.topNodes", { shown: parts.length, nodes })}
      </p>
    </div>
  );
}

const fixed = (v: number | null) => (v === null ? "—" : v.toFixed(2));
