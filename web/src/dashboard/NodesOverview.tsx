// 노드별 현황(계획 80-5, 설계 §3 — 계획 75 운영자 대시보드를 옮김): 홈이 늦게 읽는 칸이다. 노드마다 CPU·메모리·디스크의
// 할당(고정 막대·숫자 — `UsageMeter` 한 줄)과 사용(실시간 스파크라인·현재 값)을 카드로, 13개 이상이면 기본이 노드 표(노드 한
// 줄 — 할당 고정 막대 셋 · 사용 스파크라인 셋, 리뷰 1 심각 3)다. 맵은 같은 자리의 인프라 맵(2.5D). "물리 장애 n" 배지·자세히 판 팝업(사용자 요청 — 넓은 화면은
// 가운데 대화상자, 휴대폰은 아래 서랍)은 그대로다: 카드·표·맵에서 노드를 고르거나 "클러스터 정보"를 누르면 열리고 닫으면 고름도
// 풀린다. 섞인 판(409)이면 홈이 이 칸을 읽지 않는다(`DashboardPage`).
import { useQuery } from "@tanstack/react-query";
import { cn } from "cn";
import { ChevronDown, Info, TriangleAlert } from "lucide-react";
import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Node, Vm } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import { formatValue } from "@/charts/format";
import { focusBack } from "@/components/focusBack";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Sheet, SheetContent, SheetTitle } from "@/components/ui/sheet";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { UsageMeter } from "@/components/UsageMeter";
import { usage } from "@/dashboard/CapacityWidget";
import { DetailPanel } from "@/dashboard/DetailPanel";
import { HomeMap } from "@/dashboard/HomeMap";
import { pickFault } from "@/dashboard/pick";
import { focusOf, type MapSelection } from "@/dashboard/selection";
import { Sparkline } from "@/dashboard/Sparkline";
import { cpuMeter, type MeterParts, memoryMeter, storageMeter } from "@/dashboard/texts";
import {
  type HomeRange,
  lastValue,
  nodeTrend,
  type Trend,
  useNodeLive,
  useNodeTrendHistory,
} from "@/dashboard/usage";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { type Capacity, useCapacity, usePhysicalTopology } from "@/physical/api";
import { type CapacityRow, capacityRows } from "@/physical/capacity";
import { faultList } from "@/physical/chain";

/** 이만큼 노드가 있으면 기본 보기가 표다(설계 §3). */
export const TABLE_FROM = 13;

const DOT = { success: "bg-success", warning: "bg-warning", danger: "bg-danger" } as const;

type View = "cards" | "table" | "map";
const VIEWS: View[] = ["cards", "table", "map"];

const pctText = (v: number) => `${Math.round(v)} %`;
/** 끝 값 글(없으면 "—") */
const nowOf = (values: readonly (number | null)[] | undefined, format: (v: number) => string) => {
  const v = lastValue(values ?? []);
  return v === null ? "—" : format(v);
};
const rateText = (v: number) => formatValue(v, "bytesRate");

/** 노드 한 줄의 사용: 1시간이면 실시간 점, 아니면 그 노드의 기록 */
function useTrend(
  row: CapacityRow,
  range: HomeRange,
  live: Record<string, Parameters<typeof nodeTrend>[0]> | undefined,
): Trend | undefined {
  const history = useNodeTrendHistory(row.node, range);
  if (range === "1h") {
    const samples = live?.[row.id];
    return samples ? nodeTrend(samples) : undefined;
  }
  return history.data;
}

/** 자원 한 줄: 이름 · 사용 스파크라인 · 현재 값 / 할당 막대(고정) */
function ResourceLine({
  name,
  resource,
  values,
  times,
  max,
  format,
  alloc,
  dim,
  range,
}: {
  name: string;
  resource: "cpu" | "mem" | "io";
  values: readonly (number | null)[];
  times?: readonly number[];
  max?: number;
  format: (v: number) => string;
  alloc: React.ReactNode;
  dim: boolean;
  range: HomeRange;
}) {
  const { t } = useTranslation();
  const now = lastValue(values);
  const nowText = now === null ? "—" : format(now);
  return (
    <div className="grid grid-cols-[3.5rem_minmax(0,1fr)_4.75rem] items-center gap-x-2 gap-y-1 border-t border-border/60 py-2 first:border-t-0">
      <span className="text-xs text-muted-foreground">{name}</span>
      <Sparkline
        values={values}
        times={times}
        resource={resource}
        max={max}
        format={format}
        dim={dim}
        className="h-6"
        label={t("home.spark", { name, range: t(`home.range.${range}`), value: nowText })}
      />
      <span className="text-right text-sm font-semibold tabular-nums">{nowText}</span>
      <div className="col-span-2 col-start-2">{alloc}</div>
    </div>
  );
}

function NodeCard({
  row,
  node,
  leader,
  vms,
  range,
  live,
  onOpen,
  current,
  compact = false,
}: {
  row: CapacityRow;
  node?: Node;
  leader: boolean;
  vms: Vm[];
  range: HomeRange;
  live: Record<string, Parameters<typeof nodeTrend>[0]> | undefined;
  onOpen(): void;
  current: boolean;
  /** 휴대폰: 한 줄(이름·상태·CPU·메모리 지금 값)로 시작해 눌러 펼친다(리뷰 1 중요 6 — 홈 길이) */
  compact?: boolean;
}) {
  const { t } = useTranslation();
  const trend = useTrend(row, range, live);
  const [expanded, setExpanded] = useState(false);
  const linesId = useId();
  const maintenance = !!node?.spec.maintenance;
  const dim = !row.online || maintenance;
  const tone = !row.online ? "danger" : row.problems.length > 0 ? "warning" : "success";
  const count = node ? usage(node, vms).vms : undefined;
  // 할당 줄만(사용은 스파크라인). 디스크는 "프로비전"(만든 볼륨 크기 합 / 로컬 풀 용량 — 리뷰 1 작음 8).
  const meter = (label: string, parts: MeterParts) => {
    const alloc = parts.rows[0];
    return alloc ? <UsageMeter size="inline" hideLabel label={label} rows={[alloc]} /> : null;
  };
  // 카드는 좁아 CPU 할당 글을 줄인다("64 vCPU / 32 스레드" — 막대·화면 읽기 글은 그대로)
  const cpuParts = cpuMeter(t, row);
  const cpu: MeterParts = {
    rows: cpuParts.rows.slice(0, 1).map((r) => ({
      ...r,
      name: t("meter.allocated"),
      text: t("home.cpuAlloc", { vcpus: row.cpu.allocated ?? 0, threads: row.cpu.total }),
    })),
  };
  const memory = memoryMeter(t, row.memory);
  const storage = storageMeter(t, row.storage);
  return (
    <Card
      role="group"
      aria-label={row.node}
      aria-current={current ? "true" : undefined}
      className="gap-0 px-4 py-3 aria-[current]:border-brand"
    >
      <div className="flex items-center gap-2 pb-1">
        <span aria-hidden className={cn("size-2 shrink-0 rounded-full", DOT[tone])} />
        <button
          type="button"
          className="truncate text-sm font-semibold underline-offset-4 hover:underline"
          onClick={onOpen}
        >
          {row.node}
        </button>
        {leader && <StatusChip tone="info">{t("dashboard.leader")}</StatusChip>}
        <span className="ml-auto flex items-center gap-1.5">
          {count !== undefined && (
            <span className="text-xs text-muted-foreground tabular-nums">
              {t("home.vmCount", { count })}
            </span>
          )}
          <NodeStateChip row={row} maintenance={maintenance} />
          {compact && (
            <button
              type="button"
              aria-expanded={expanded}
              aria-controls={linesId}
              onClick={() => setExpanded((e) => !e)}
              className="flex items-center gap-2 rounded-md px-1 text-xs tabular-nums outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <span className="sr-only">{t("home.nodeDetails", { node: row.node })}</span>
              {!expanded && (
                <span aria-hidden className="flex gap-2 whitespace-nowrap text-muted-foreground">
                  <span>
                    {t("home.cpu")}{" "}
                    <b className="font-semibold text-foreground">{nowOf(trend?.cpu, pctText)}</b>
                  </span>
                  <span>
                    {t("home.memory")}{" "}
                    <b className="font-semibold text-foreground">{nowOf(trend?.mem, pctText)}</b>
                  </span>
                </span>
              )}
              <ChevronDown
                aria-hidden
                className={cn("size-4 transition-transform", expanded && "rotate-180")}
              />
            </button>
          )}
        </span>
      </div>
      {(!compact || expanded) && (
        <div id={linesId}>
          <ResourceLine
            name={t("physical.table.cpu")}
            resource="cpu"
            values={trend?.cpu ?? []}
            times={trend?.t}
            max={100}
            format={pctText}
            dim={dim}
            range={range}
            alloc={meter(t("physical.table.cpuOf", { node: row.node }), cpu)}
          />
          <ResourceLine
            name={t("physical.table.memory")}
            resource="mem"
            values={trend?.mem ?? []}
            times={trend?.t}
            max={100}
            format={pctText}
            dim={dim}
            range={range}
            alloc={meter(t("physical.table.memoryOf", { node: row.node }), memory)}
          />
          <ResourceLine
            name={t("home.disk")}
            resource="io"
            values={trend?.io ?? []}
            times={trend?.t}
            format={rateText}
            dim={dim}
            range={range}
            alloc={
              meter(t("physical.table.storageOf", { node: row.node }), storage) ?? (
                <span className="text-xs text-muted-foreground">{storage.note}</span>
              )
            }
          />
        </div>
      )}
    </Card>
  );
}

/** 노드 상태 칩(카드·표가 같이 쓴다): 오프라인 · 유지보수 · 주의 */
function NodeStateChip({ row, maintenance }: { row: CapacityRow; maintenance: boolean }) {
  const { t } = useTranslation();
  if (!row.online) return <StatusChip tone="danger">{t("physical.table.offline")}</StatusChip>;
  if (maintenance) return <StatusChip tone="warning">{t("dashboard.maintenance")}</StatusChip>;
  if (row.problems.length > 0) return <StatusChip tone="warning">{t("home.attention")}</StatusChip>;
  return null;
}

const COUNT: Partial<Record<CapacityRow["problems"][number], keyof CapacityRow>> = {
  link: "faults",
  pool: "poolErrors",
  unreachable: "unreachable",
};

/** 노드 표의 상태 칸: 문제마다 칩(없으면 "정상"). 물리 관계를 받지 못했으면 "모름"(첫 답을 기다리는 동안은 "확인 중"). */
function Problems({ row, pending }: { row: CapacityRow; pending: boolean }) {
  const { t } = useTranslation();
  const unknown = row.linkUnknown && (
    <StatusChip tone="neutral">
      <span aria-hidden>? </span>
      {t(pending ? "physical.problem.linkChecking" : "physical.problem.linkUnknown")}
    </StatusChip>
  );
  if (row.problems.length === 0) {
    return (
      unknown || <span className="text-xs text-muted-foreground">{t("physical.table.ok")}</span>
    );
  }
  return (
    <span className="flex flex-wrap gap-1">
      {row.problems.map((p) => {
        const key = COUNT[p];
        return (
          <StatusChip
            key={p}
            tone={p === "link" || p === "offline" || p === "unreachable" ? "danger" : "warning"}
          >
            {t(`physical.problem.${p}`, { count: key ? (row[key] as number) : 0 })}
          </StatusChip>
        );
      })}
      {unknown}
    </span>
  );
}

/** 할당 칸 하나: 회색 막대(넘치거나 높으면 주의·위험 색) + 짧은 값 */
function AllocCell({ label, parts, note }: { label: string; parts: MeterParts; note?: string }) {
  const alloc = parts.rows[0];
  if (!alloc) return <span className="text-xs text-muted-foreground">{note ?? "—"}</span>;
  return <UsageMeter size="stack" hideLabel hideName label={label} rows={[alloc]} />;
}

/** 사용 칸 하나: 작은 스파크라인 + 현재 값 */
function UseCell({
  name,
  resource,
  values,
  times,
  max,
  format,
  dim,
  range,
}: {
  name: string;
  resource: "cpu" | "mem" | "io";
  values: readonly (number | null)[];
  times?: readonly number[];
  max?: number;
  format: (v: number) => string;
  dim: boolean;
  range: HomeRange;
}) {
  const { t } = useTranslation();
  const now = lastValue(values);
  const text = now === null ? "—" : format(now);
  return (
    <span className="flex items-center gap-2">
      <Sparkline
        values={values}
        times={times}
        resource={resource}
        max={max}
        format={format}
        dim={dim}
        className="h-6 w-14 shrink-0"
        label={t("home.spark", { name, range: t(`home.range.${range}`), value: text })}
      />
      <span className="min-w-14 text-right text-[13px] font-medium tabular-nums">{text}</span>
    </span>
  );
}

/** 노드 표의 한 줄(설계 §3, 리뷰 1 심각 3): 이름·상태 · VM 수 · 할당 셋(고정 막대) · 사용 셋(스파크라인) */
function NodeRow({
  row,
  node,
  leader,
  vms,
  range,
  live,
  onOpen,
  current,
  pending,
}: {
  row: CapacityRow;
  node?: Node;
  leader: boolean;
  vms: Vm[];
  range: HomeRange;
  live: Record<string, Parameters<typeof nodeTrend>[0]> | undefined;
  onOpen(): void;
  current: boolean;
  pending: boolean;
}) {
  const { t } = useTranslation();
  const trend = useTrend(row, range, live);
  const maintenance = !!node?.spec.maintenance;
  const dim = !row.online || maintenance;
  const tone = !row.online ? "danger" : row.problems.length > 0 ? "warning" : "success";
  const count = node ? usage(node, vms).vms : undefined;
  const cpu: MeterParts = {
    rows: cpuMeter(t, row)
      .rows.slice(0, 1)
      .map((r) => ({
        ...r,
        text: t("home.cpuAllocShort", { vcpus: row.cpu.allocated ?? 0, threads: row.cpu.total }),
      })),
  };
  const storage = storageMeter(t, row.storage);
  return (
    <TableRow aria-current={current ? "true" : undefined} className="aria-[current]:bg-muted/60">
      <TableCell className="max-w-48">
        <span className="flex min-w-0 items-center gap-2">
          <span aria-hidden className={cn("size-2 shrink-0 rounded-full", DOT[tone])} />
          <button
            type="button"
            className="truncate font-medium underline-offset-4 hover:underline"
            onClick={onOpen}
          >
            {row.node}
          </button>
          {leader && <StatusChip tone="info">{t("dashboard.leader")}</StatusChip>}
          {maintenance && <StatusChip tone="warning">{t("dashboard.maintenance")}</StatusChip>}
        </span>
      </TableCell>
      <TableCell>
        <Problems row={row} pending={pending} />
      </TableCell>
      <TableCell className="text-right tabular-nums">{count ?? "—"}</TableCell>
      <TableCell className="min-w-32">
        <AllocCell label={t("physical.table.cpuOf", { node: row.node })} parts={cpu} />
      </TableCell>
      <TableCell className="min-w-36">
        <AllocCell
          label={t("physical.table.memoryOf", { node: row.node })}
          parts={memoryMeter(t, row.memory)}
        />
      </TableCell>
      <TableCell className="min-w-36 border-r">
        <AllocCell
          label={t("physical.table.storageOf", { node: row.node })}
          parts={storage}
          note={storage.note}
        />
      </TableCell>
      <TableCell>
        <UseCell
          name={t("physical.table.cpu")}
          resource="cpu"
          values={trend?.cpu ?? []}
          times={trend?.t}
          max={100}
          format={pctText}
          dim={dim}
          range={range}
        />
      </TableCell>
      <TableCell>
        <UseCell
          name={t("physical.table.memory")}
          resource="mem"
          values={trend?.mem ?? []}
          times={trend?.t}
          max={100}
          format={pctText}
          dim={dim}
          range={range}
        />
      </TableCell>
      <TableCell>
        <UseCell
          name={t("home.diskIo")}
          resource="io"
          values={trend?.io ?? []}
          times={trend?.t}
          format={rateText}
          dim={dim}
          range={range}
        />
      </TableCell>
    </TableRow>
  );
}

/**
 * 노드 표(13개 이상이면 기본 — 설계 §3): 노드 한 줄, 할당은 고정 막대(회색 — 주의·위험일 때만 색)와 숫자, 사용은 자원별 색의
 * 스파크라인. VM별 사용량 표와 같은 "할당 · 고정 / 사용 · 실시간" 묶음 머리다. 넓은 용량 표(문제 거르기·정렬)는 노드 화면에 있다.
 */
function NodeTable({
  rows,
  shared,
  ...rest
}: {
  rows: CapacityRow[];
  shared: Capacity["shared_pools"];
  pending: boolean;
  byId: Map<string, Node>;
  leader?: string;
  vms: Vm[];
  range: HomeRange;
  live: Record<string, Parameters<typeof nodeTrend>[0]> | undefined;
  current?: string;
  onOpen(id: string): void;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <div className="min-w-0 overflow-x-auto rounded-[10px] border bg-card">
        <Table aria-label={t("physical.table.title")}>
          <TableHeader>
            <TableRow className="border-b-0 hover:bg-transparent">
              <td colSpan={3} className="bg-surface-1" />
              <TableHead colSpan={3} className="h-6 border-r text-[11px]">
                <span className="border-b-2 border-alloc pb-0.5">{t("home.groupAlloc")}</span>
              </TableHead>
              <TableHead colSpan={3} className="h-6 text-[11px]">
                <span className="border-b-2 border-chart-cpu pb-0.5">{t("home.groupUse")}</span>
              </TableHead>
            </TableRow>
            <TableRow>
              <TableHead>{t("common.node")}</TableHead>
              <TableHead>{t("home.state")}</TableHead>
              <TableHead className="text-right">VM</TableHead>
              <TableHead>
                <span className="sr-only">{t("home.groupAlloc")} </span>
                {t("home.cpu")}
              </TableHead>
              <TableHead>
                <span className="sr-only">{t("home.groupAlloc")} </span>
                {t("home.memory")}
              </TableHead>
              <TableHead className="border-r">
                <span className="sr-only">{t("home.groupAlloc")} </span>
                {t("home.disk")}
              </TableHead>
              <TableHead>
                <span className="sr-only">{t("home.groupUse")} </span>
                {t("home.cpu")}
              </TableHead>
              <TableHead>
                <span className="sr-only">{t("home.groupUse")} </span>
                {t("home.memory")}
              </TableHead>
              <TableHead>
                <span className="sr-only">{t("home.groupUse")} </span>
                {t("home.diskIo")}
              </TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.map((row) => (
              <NodeRow
                key={row.id}
                row={row}
                node={rest.byId.get(row.id)}
                leader={rest.leader === row.id}
                vms={rest.vms}
                range={rest.range}
                live={rest.live}
                current={row.id === rest.current}
                onOpen={() => rest.onOpen(row.id)}
                pending={rest.pending}
              />
            ))}
          </TableBody>
        </Table>
      </div>
      {shared.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("physical.table.shared")}{" "}
          {shared
            .map((p) =>
              t("physical.table.sharedPool", {
                pool: p.pool,
                used: formatBytes(p.used_bytes),
                total: formatBytes(p.total_bytes),
                provisioned: formatBytes(p.provisioned_bytes),
                ready: p.nodes_ready,
                nodes: p.nodes,
              }),
            )
            .join(" · ")}
        </p>
      )}
    </div>
  );
}

export function NodesOverview({ phone, range }: { phone: boolean; range: HomeRange }) {
  const { t } = useTranslation();
  const { user } = usePrincipal();
  const titleId = useId();
  const capacity = useCapacity();
  const physical = usePhysicalTopology();
  const nodes = useList("node");
  const vms = useList("vm");
  const live = useNodeLive(range === "1h");
  const leader = useLeader();
  const [selection, setSelection] = useState<MapSelection | null>(null);
  // 고른 것 없이 클러스터 정보를 연 때
  const [clusterOpen, setClusterOpen] = useState(false);
  // 배지·판·표에서 고를 때마다 올린다 — 같은 포트를 다시 골라도 지도가 그리로 옮긴다(리뷰 2). 지도에서 누른 것은 옮기지 않는다.
  const [seq, setSeq] = useState(0);
  const saved = readUserPref(user, "home.nodesView");
  const [chosen, setChosen] = useState<View | undefined>(
    VIEWS.includes(saved as View) ? (saved as View) : undefined,
  );
  const count = capacity.data?.nodes.length ?? 0;
  // 휴대폰은 표가 없다(가로로 미는 넓은 표 대신 접힌 카드)
  const views = phone ? VIEWS.filter((v) => v !== "table") : VIEWS;
  const wanted: View = chosen ?? (count >= TABLE_FROM ? "table" : "cards");
  const view: View = views.includes(wanted) ? wanted : "cards";
  // 유지보수 노드(경보는 조용하다 — 배지에 따로 적는다, 리뷰 2)
  const maintenance = new Set(
    (nodes.data ?? []).filter((n) => n.spec.maintenance).map((n) => n.id),
  );
  // 배지는 지금 값만 센다(오프라인 노드의 마지막으로 본 장애는 판의 목록에만).
  const faults = faultList(physical.data?.nodes ?? [], maintenance).filter((f) => !f.stale);
  const quiet = faults.filter((f) => f.maintenance).length;
  // 물리 관계를 한 번도 받지 못하고 실패했으면 "장애 없음"이 아니라 "모름"이다(리뷰 1). 다시 읽다 실패하면 마지막 값을 쓰되
  // 그렇다고 적는다(리뷰 2 — 그동안 생긴 장애를 "없음"으로 보이지 않게).
  const physicalUnknown = !physical.data && physical.isError;
  const physicalStale = !!physical.data && physical.isError;
  const select = (s: MapSelection | null) => {
    setSelection(s);
    setSeq((n) => n + 1);
  };
  const open = selection !== null || clusterOpen;
  // 연 곳(카드·지도 원소·표 단추·"클러스터 정보")으로 닫을 때 초점을 돌린다 — 여는 단추(Trigger)가 없으면 radix가 `<body>`에 둔다.
  const returnFocus = useRef<HTMLElement | null>(null);
  const focus = {
    onOpenAutoFocus: () => {
      returnFocus.current = document.activeElement as HTMLElement | null;
    },
    onCloseAutoFocus: (e: Event) => focusBack(e, returnFocus),
  };
  const close = () => {
    setClusterOpen(false);
    select(null);
  };
  const first = faults[0];

  const badge = physicalUnknown ? (
    <Button
      variant="outline"
      size="sm"
      className="text-muted-foreground"
      onClick={() => void physical.refetch()}
    >
      <TriangleAlert aria-hidden />
      <span aria-hidden>?</span> {t("physical.badgeUnknown")}
    </Button>
  ) : (
    first && (
      <Button
        variant="outline"
        size="sm"
        className="border-danger text-danger-fg"
        onClick={() => select(pickFault(first))}
      >
        <TriangleAlert aria-hidden />
        {t("physical.badge", { count: faults.length })}
        {quiet > 0 && ` · ${t("physical.badgeMaintenance", { count: quiet })}`}
      </Button>
    )
  );
  const stale = physicalStale && (
    <p role="status" className="text-xs text-warning-fg">
      {t("physical.panel.staleRefresh")}
    </p>
  );

  const waiting = (
    <p className="text-sm text-muted-foreground">
      {capacity.isError ? errorMessage(t, capacity.error) : t("common.loading")}
    </p>
  );

  const rows = capacity.data ? capacityRows(capacity.data.nodes, physical.data?.nodes) : [];
  const byId = new Map((nodes.data ?? []).map((n) => [n.id, n]));
  const current = selection?.kind === "node" ? selection.id : undefined;

  let body: React.ReactNode;
  if (!capacity.data) {
    body = waiting;
  } else if (view === "cards") {
    body =
      rows.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("physical.table.noNodes")}</p>
      ) : (
        <div className="grid grid-cols-1 gap-2 md:grid-cols-2 md:gap-3 xl:grid-cols-3">
          {rows.map((row) => (
            <NodeCard
              compact={phone}
              key={row.id}
              row={row}
              node={byId.get(row.id)}
              leader={leader === row.id}
              vms={vms.data ?? []}
              range={range}
              live={live.data?.series}
              current={row.id === current}
              onOpen={() => select({ kind: "node", id: row.id })}
            />
          ))}
        </div>
      );
  } else if (view === "table") {
    body =
      rows.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("physical.table.noNodes")}</p>
      ) : (
        <NodeTable
          rows={rows}
          shared={capacity.data.shared_pools}
          pending={physical.isPending}
          byId={byId}
          leader={leader}
          vms={vms.data ?? []}
          range={range}
          live={live.data?.series}
          current={current}
          onOpen={(id) => select({ kind: "node", id })}
        />
      );
  } else {
    body = (
      <WidgetCard
        title={t("physical.map.title")}
        action={
          <Link to="/cluster/map" className="text-sm underline-offset-4 hover:underline">
            {t("physical.map.full")}
          </Link>
        }
      >
        <HomeMap
          selected={selection ?? undefined}
          onSelect={setSelection}
          focus={focusOf(selection)}
          focusSeq={seq}
        />
      </WidgetCard>
    );
  }

  const panel = capacity.data ? (
    <DetailPanel
      selection={selection}
      capacity={capacity.data}
      physical={physical.data}
      physicalError={physicalUnknown ? physical.error : undefined}
      physicalStale={physicalStale}
      maintenance={maintenance}
      onRetry={() => void physical.refetch()}
      onSelect={(s) => {
        // 고른 것이 사라져 "클러스터 보기"를 누르면 팝업을 닫지 않고 클러스터 정보로 간다(리뷰 2 웹 작음 4).
        if (s === null) {
          setClusterOpen(true);
        }
        select(s);
      }}
    />
  ) : (
    waiting
  );

  // 제목은 판 안의 머리글(클러스터·노드 이름…)이 보이고, 대화상자 이름은 "자세히"로 한결같이 듣는다.
  const popup = phone ? (
    <Sheet open={open} onOpenChange={(o) => !o && close()}>
      <SheetContent side="bottom" className="max-h-[85svh] overflow-y-auto p-4" {...focus}>
        <SheetTitle className="sr-only">{t("physical.panel.title")}</SheetTitle>
        {panel}
      </SheetContent>
    </Sheet>
  ) : (
    <Dialog open={open} onOpenChange={(o) => !o && close()}>
      <DialogContent aria-describedby={undefined} className="gap-3 sm:max-w-3xl" {...focus}>
        <DialogTitle className="sr-only">{t("physical.panel.title")}</DialogTitle>
        {panel}
      </DialogContent>
    </Dialog>
  );

  return (
    <section aria-labelledby={titleId} className="flex min-w-0 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <h2 id={titleId} className="text-[15px] font-semibold">
          {t("home.widget.nodes")}
        </h2>
        <span className="flex items-center gap-3 text-xs text-muted-foreground">
          <span className="flex items-center gap-1.5">
            <span aria-hidden className="h-1.5 w-4 rounded-full bg-alloc" />
            {t("home.legendAlloc")}
          </span>
          <span className="flex items-center gap-1.5">
            <span aria-hidden className="h-1.5 w-4 rounded-full bg-chart-cpu" />
            {t("home.legendUse")}
          </span>
        </span>
        <div className="ml-auto flex flex-wrap items-center gap-2">
          {badge}
          <Button variant="outline" size="sm" onClick={() => setClusterOpen(true)}>
            <Info aria-hidden />
            {t("physical.summary.open")}
          </Button>
          <ToggleGroup
            type="single"
            variant="outline"
            size="sm"
            spacing={0}
            value={view}
            onValueChange={(v) => {
              if (!v) return;
              setChosen(v as View);
              writeUserPref(user, "home.nodesView", v);
            }}
            aria-label={t("home.nodesView")}
          >
            {views.map((v) => (
              <ToggleGroupItem key={v} value={v} className="px-2.5 text-xs">
                {t(`home.view.${v}`)}
              </ToggleGroupItem>
            ))}
          </ToggleGroup>
        </div>
      </div>
      {stale}
      {body}
      {popup}
    </section>
  );
}

/** 리더 노드 id(`/cluster` — 홈의 다른 칸과 같은 캐시) */
function useLeader(): string | undefined {
  const cluster = useQuery({ queryKey: ["cluster"], queryFn: () => call(api.GET("/cluster")) });
  return cluster.data?.leader ?? undefined;
}
