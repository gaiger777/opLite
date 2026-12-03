// VM별 사용량(계획 80-5, VM 목록 2차 — 2026-12-03 사용자): 보기 "전체"(정렬 순 상위 8 VM)와 "노드별"(노드 머리 줄의 합계 +
// 노드마다 상위 VM). 줄마다 이름·주소(모르면 까닭)·할당과, 사용 넷(CPU·메모리·디스크 I/O·네트워크)의 작은 차트 + 지금 값 +
// 막대. 위에 한 줄 요약(실행·정지·실패 수와 가장 많이 쓰는 VM). 정렬 CPU·메모리·디스크 I/O·네트워크 전환, "모두 보기"는 VM
// 목록을 같은 정렬로 연다. 표는 열 폭이 고정(`table-fixed`)이다 — 이름·할당 열은 클러스터의 VM 이름 길이에 맞춘 폭이고 남는
// 폭은 사용 열(막대)이 나눈다. VM 수·값으로 흔들리지 않는다. 자료는 `GET /metrics/vms`(80-4)이고 접속한 노드가 기능을 알리지
// 않으면(업그레이드 중) 지난 상위 VM 표(클러스터 지표의 범위 평균)로 대신한다. 휴대폰은 카드.
import { cn } from "cn";
import { ChevronRight } from "lucide-react";
import { Fragment, type ReactNode, useId, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import { useClusterHistory } from "@/charts/metrics";
import { Stamp } from "@/components/Stamp";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Bar, meterLevel, percentText } from "@/components/UsageMeter";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { ChartRange, RefreshNote } from "@/dashboard/ChartRange";
import { NetText } from "@/dashboard/NetText";
import { AllocHelp } from "@/dashboard/ResourcesWidget";
import { Sparkline } from "@/dashboard/Sparkline";
import {
  type HomeRange,
  lastValue,
  memText,
  pctText,
  rateText,
  refreshSecs,
  type Trend,
  useChartRange,
  useVmTrendHistory,
  useVmUsage,
  useVmUsageSupport,
  type VmSort,
  type VmUsage,
  type VmUsageResponse,
  vmTrend,
} from "@/dashboard/usage";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, formatCapacity, formatMib, formatStamp } from "@/lib/format";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { ipFacts, osOf, startedOf, useGuestInfos } from "@/vms/facts";
import { IpText } from "@/vms/IpText";
import { vcpus } from "@/vms/VmListPage";
import { PHASE_TONE } from "@/vms/VmPhaseBadge";

/** 이름 앞 상태 점(글은 화면 읽기 — 돌지 않으면 사용 칸에 칩) */
const DOT: Record<StatusTone, string> = {
  success: "bg-success",
  warning: "bg-warning",
  danger: "bg-danger",
  info: "bg-info",
  neutral: "bg-muted-foreground",
};

/** 홈 "전체" 보기에 보이는 VM 수 */
export const TOP_VMS = 8;
/** "노드별" 보기: 노드마다 보이는 VM 수(나머지는 "n개 더" — VM 목록을 그 노드로 거른다) */
export const NODE_TOP_VMS = 3;
/** "노드별" 보기가 묻는 VM 수(서버 상한) — 노드 합계를 이 VM들로 센다 */
const NODE_LIMIT = 100;
/** "노드별" 보기는 점을 이만큼만 처음 받는다(VM 100개 × 점 120개를 받지 않게) */
const NODE_WINDOW_MS = 5 * 60 * 1000;
const SORTS: VmSort[] = ["cpu", "memory", "disk_io", "network"];
/** "모두 보기"가 여는 VM 목록의 사용 열(큰 값부터) */
const LIST_SORT: Record<VmSort, string> = {
  cpu: "-use_cpu",
  memory: "-use_mem",
  disk_io: "-use_io",
  network: "-use_net",
};
/** 정렬 → 요약 줄의 사용 이름 */
const SORT_ITEM: Record<VmSort, Item> = {
  cpu: "cpu",
  memory: "mem",
  disk_io: "io",
  network: "net",
};

export type VmUsageView = "all" | "nodes";
const VIEW_PREF = "home.vmUsageView";
const VIEWS: VmUsageView[] = ["all", "nodes"];

type Item = "cpu" | "mem" | "io" | "net";
const ITEMS: Item[] = ["cpu", "mem", "io", "net"];
const ITEM_NAME: Record<Item, string> = {
  cpu: "home.cpu",
  mem: "home.memory",
  io: "home.diskIo",
  net: "home.network",
};

/** 보기(사용자별로 기억) */
function useView(): [VmUsageView, (v: VmUsageView) => void] {
  const { user } = usePrincipal();
  const [view, setView] = useState<VmUsageView>(() =>
    readUserPref(user, VIEW_PREF) === "nodes" ? "nodes" : "all",
  );
  return [
    view,
    (v) => {
      setView(v);
      writeUserPref(user, VIEW_PREF, v);
    },
  ];
}

/** VM 한 줄의 사용: 1시간이면 사용 목록의 점, 아니면 VM 기록 */
function useTrend(vm: VmUsage, range: HomeRange): Trend | undefined {
  const history = useVmTrendHistory(vm.name, range, vm.usage === "ok");
  if (vm.usage !== "ok") return undefined;
  return range === "hour" ? vmTrend(vm.samples) : history.data;
}

/** 지금 값(1시간 보기는 목록의 마지막 점 — 다른 기간도 "지금"은 목록의 점이다) */
function nowOf(vm: VmUsage) {
  const trend = vmTrend(vm.samples);
  const rx = lastValue(trend.rx);
  const tx = lastValue(trend.tx);
  return {
    cpu: lastValue(trend.cpu),
    mem: lastValue(trend.mem),
    io: lastValue(trend.io),
    net: rx === null && tx === null ? null : (rx ?? 0) + (tx ?? 0),
    rx,
    tx,
  };
}
type Now = ReturnType<typeof nowOf>;

/** 사용 값 글(정렬 이름과 같은 꼴) */
function itemText(t: TFunction, item: Item, now: Now): string {
  const v = now[item];
  if (v === null) return "—";
  if (item === "cpu") return pctText(v);
  if (item === "mem") return memText(v);
  if (item === "net")
    return t("home.netNow", { rx: rateText(now.rx ?? 0), tx: rateText(now.tx ?? 0) });
  return rateText(v);
}

/** 디스크 I/O·네트워크 막대의 100 %: 보이는 VM 가운데 가장 큰 값(정한 전체가 없는 값) */
type Peaks = Record<"io" | "net", number>;

/**
 * 사용 칸 하나: 작은 차트(기간) + 지금 값 + 막대. CPU는 vCPU 대비 %, 메모리는 할당 대비(넓으면 "/ 할당 · %"도), 디스크 I/O·
 * 네트워크는 보이는 VM 가운데 가장 큰 값 대비. 칸이 좁으면(컨테이너 질의) 할당 글을 접는다 — 풍선·읽어 주기에는 늘 있다.
 */
function UsageCell({
  vm,
  item,
  trend,
  now,
  range,
  peaks,
  stacked = false,
}: {
  vm: VmUsage;
  item: Item;
  trend: Trend | undefined;
  now: Now;
  range: HomeRange;
  peaks: Peaks;
  stacked?: boolean;
}) {
  const { t } = useTranslation();
  const text = itemText(t, item, now);
  const name = t(ITEM_NAME[item]);
  const value = now[item];
  const total =
    item === "cpu"
      ? 100
      : item === "mem"
        ? vm.alloc.memory_mib
        : Math.max(peaks[item as "io" | "net"], 1);
  const alloc =
    item === "cpu"
      ? t("home.ofVcpus", { count: vm.alloc.vcpus })
      : item === "mem"
        ? `/ ${formatMib(vm.alloc.memory_mib)} · ${percentText(value ?? 0, vm.alloc.memory_mib)}`
        : null;
  const row = { name, value: value ?? 0, total };
  const level = item === "cpu" || item === "mem" ? meterLevel(row) : "ok";
  const values = trend?.[item] ?? [];
  const format = item === "cpu" ? pctText : item === "mem" ? memText : rateText;
  const chart = (
    <Sparkline
      values={values}
      times={trend?.t}
      resource={item}
      max={item === "cpu" ? 100 : item === "mem" ? vm.alloc.memory_mib : undefined}
      format={format}
      className={stacked ? "w-full" : "w-10 shrink-0"}
      label={t("home.sparkOf", {
        vm: vm.name,
        name,
        range: t(`home.range.${range}`),
        value: alloc && item === "mem" ? `${text} ${alloc}` : text,
      })}
    />
  );
  const shown =
    item === "net" ? (
      <NetText rx={now.rx} tx={now.tx} className="whitespace-nowrap" />
    ) : (
      <span className="font-medium">{text}</span>
    );
  const bar =
    value === null ? (
      <div className="h-1.5" />
    ) : item === "io" || item === "net" ? (
      // 정한 전체가 없는 값: 보이는 VM 가운데 가장 큰 값 대비 — 수준 색 없이 그 자원 색
      <div
        aria-hidden
        title={t("home.relBar")}
        className="h-1.5 w-full overflow-hidden rounded-full"
        style={{ background: `color-mix(in oklab, var(--chart-${item}) 16%, transparent)` }}
      >
        <div
          className="h-full rounded-full"
          style={{
            width: `${Math.min(100, (value / total) * 100)}%`,
            background: `var(--chart-${item})`,
          }}
        />
      </div>
    ) : (
      <Bar row={row} level={level} size="sm" />
    );
  if (stacked) {
    return (
      <div className="flex min-w-0 flex-col gap-1">
        <div className="[&>div]:w-full">{chart}</div>
        <span className="flex min-w-0 items-baseline gap-1 truncate text-xs tabular-nums">
          <span className="text-muted-foreground">{name}</span>
          {shown}
          {alloc && <span className="truncate text-muted-foreground">{alloc}</span>}
        </span>
        {bar}
      </div>
    );
  }
  return (
    <div className="flex min-w-0 items-center gap-1.5">
      {chart}
      <div data-value className="@container flex min-w-0 flex-1 flex-col gap-1">
        <span className="flex min-w-0 items-baseline gap-1 text-[13px] leading-4 tabular-nums">
          {item === "net" ? (
            // 좁은 칸은 받기 + 보내기의 합(받기·보내기는 넓은 칸과 읽어 주기·차트 이름에)
            <>
              <span aria-hidden className="font-medium @min-[9.5rem]:hidden">
                {rateText(now.net ?? 0)}
              </span>
              <NetText
                rx={now.rx}
                tx={now.tx}
                className="sr-only truncate text-xs font-medium whitespace-nowrap @min-[9.5rem]:not-sr-only"
              />
            </>
          ) : (
            shown
          )}
          {alloc && (
            <span className="hidden truncate text-xs text-muted-foreground @min-[8.5rem]:inline">
              {alloc}
            </span>
          )}
        </span>
        {bar}
      </div>
    </div>
  );
}

function UsageReason({ vm }: { vm: VmUsage }) {
  const { t } = useTranslation();
  // 꺼진 VM은 상태 칩만, 그 밖은 까닭
  if (vm.usage === "ok" || vm.usage === "stopped") return null;
  return <span className="text-xs text-muted-foreground">{t(`home.usage.${vm.usage}`)}</span>;
}

/** 돌지 않는 VM의 게스트 OS(서버가 남긴 마지막 OS — 에이전트가 한 번도 답하지 않았으면 없다) */
function StoppedOs({ full, guest }: Pick<RowProps, "full" | "guest">) {
  const os = full ? osOf(full, guest(full)) : null;
  return os ? (
    <span className="min-w-0 truncate text-xs text-muted-foreground" title={os}>
      {os}
    </span>
  ) : null;
}

/** 이름에 올리면 보이는 글: 이름과, 켜져 있으면 켜진 시각(줄에는 노드·주소를 두어 자리가 없다 — 카드는 글로 보인다) */
function nameTitle(t: TFunction, vm: VmUsage, full: Vm | undefined): string {
  const started = full ? startedOf(full) : null;
  return started ? `${vm.name} · ${t("vms.started")} ${formatStamp(started)}` : vm.name;
}

interface RowProps {
  vm: VmUsage;
  /** 웹이 가진 VM(주소·할당 디스크) — 읽을 수 없으면 없다 */
  full?: Vm;
  /** 노드 이름("전체" 보기의 둘째 줄) — "노드별" 보기는 머리 줄이 말한다 */
  node?: string;
  range: HomeRange;
  peaks: Peaks;
  guest: ReturnType<typeof useGuestInfos>;
}

/** 이름 칸 둘째 줄: (노드 ·) 주소 또는 그 까닭 */
function SubLine({ full, node, guest }: Pick<RowProps, "full" | "node" | "guest">) {
  return (
    <span className="flex min-w-0 items-center gap-1 pl-3.5 text-xs text-muted-foreground">
      {node && (
        <>
          <span className="shrink-0">{node}</span>
          <span aria-hidden>·</span>
        </>
      )}
      {full && <IpText facts={ipFacts(full, guest(full))} className="truncate" />}
    </span>
  );
}

function VmRow({ vm, full, node, range, peaks, guest }: RowProps) {
  const { t } = useTranslation();
  const started = full ? startedOf(full) : null;
  const trend = useTrend(vm, range);
  const now = nowOf(vm);
  const running = vm.usage === "ok";
  return (
    <TableRow data-vm-row="" className={cn("h-14", !running && "text-muted-foreground")}>
      <TableCell className="py-1.5">
        <span className="flex min-w-0 items-center gap-1.5">
          <span
            aria-hidden
            className={cn("size-2 shrink-0 rounded-full", DOT[PHASE_TONE[vm.phase]])}
          />
          <Link
            to={`/vms/${encodeURIComponent(vm.name)}?tab=monitor`}
            title={nameTitle(t, vm, full)}
            className={cn(
              "truncate font-medium underline-offset-4 hover:underline",
              running && "text-foreground",
            )}
          >
            {vm.name}
          </Link>
          <span className="sr-only"> · {t(`vms.phase.${vm.phase}`)}</span>
          {started && (
            <span className="sr-only">
              {" "}
              · {t("vms.started")} {formatStamp(started)}
            </span>
          )}
        </span>
        <SubLine full={full} node={node} guest={guest} />
      </TableCell>
      <TableCell className="py-1.5 text-xs leading-5 tabular-nums">
        <span className="block truncate">
          {t("home.allocShort", {
            vcpus: vm.alloc.vcpus,
            memory: formatMib(vm.alloc.memory_mib),
          })}
        </span>
        <span className="block truncate text-muted-foreground">
          {t("home.diskAlloc", { size: formatBytes(vm.alloc.disk_bytes) })}
        </span>
      </TableCell>
      {running ? (
        ITEMS.map((item) => (
          <TableCell key={item} className="px-2 py-1.5">
            <UsageCell vm={vm} item={item} trend={trend} now={now} range={range} peaks={peaks} />
          </TableCell>
        ))
      ) : (
        // 돌지 않는 VM: 흐린 줄에 상태 칩(0 막대를 그리지 않는다)
        <TableCell colSpan={ITEMS.length} className="px-2 py-1.5">
          <span className="flex min-w-0 items-center gap-2">
            <StatusChip tone={PHASE_TONE[vm.phase]}>{t(`vms.phase.${vm.phase}`)}</StatusChip>
            <UsageReason vm={vm} />
            <StoppedOs full={full} guest={guest} />
          </span>
        </TableCell>
      )}
    </TableRow>
  );
}

function VmCard({ vm, full, node, range, peaks, guest }: RowProps) {
  const { t } = useTranslation();
  const started = full ? startedOf(full) : null;
  const trend = useTrend(vm, range);
  const now = nowOf(vm);
  return (
    <li className="flex flex-col gap-2 border-t py-3 first:border-t-0">
      <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
        <Link
          to={`/vms/${encodeURIComponent(vm.name)}?tab=monitor`}
          className="font-medium underline-offset-4 hover:underline"
        >
          {vm.name}
        </Link>
        {node && <span className="text-xs text-muted-foreground">{node}</span>}
        {full && <IpText facts={ipFacts(full, guest(full))} />}
        {started && (
          <span className="text-xs text-muted-foreground">
            {t("vms.started")} <Stamp time={started} />
          </span>
        )}
        <span className="ml-auto text-xs text-muted-foreground tabular-nums">
          {t("home.allocLine", {
            vcpus: vm.alloc.vcpus,
            memory: formatMib(vm.alloc.memory_mib),
            disk: formatBytes(vm.alloc.disk_bytes),
          })}
        </span>
      </div>
      {vm.usage === "ok" ? (
        <div className="grid grid-cols-2 gap-x-3 gap-y-2">
          {ITEMS.map((item) => (
            <UsageCell
              key={item}
              vm={vm}
              item={item}
              trend={trend}
              now={now}
              range={range}
              peaks={peaks}
              stacked
            />
          ))}
        </div>
      ) : (
        <span className="flex min-w-0 items-center gap-2 text-xs">
          <StatusChip tone={PHASE_TONE[vm.phase]}>{t(`vms.phase.${vm.phase}`)}</StatusChip>
          <UsageReason vm={vm} />
          <StoppedOs full={full} guest={guest} />
        </span>
      )}
    </li>
  );
}

/** 노드 하나의 묶음: 그 노드의 VM 수(웹의 VM 목록)와 읽힌 VM 사용의 합 */
export interface NodeGroup {
  /** 노드 id(없으면 "") */
  id: string;
  name: string;
  /** 정렬 순 VM(읽은 것 모두) */
  vms: VmUsage[];
  running: number;
  stopped: number;
  failed: number;
  /** 도는 VM의 vCPU 사용(vCPU 수로 — CPU % × vCPU) 합과 그 할당 합 */
  cpuUsed: number;
  cpuAlloc: number;
  memUsed: number;
  memAlloc: number;
  io: number;
  rx: number;
  tx: number;
}

/**
 * VM 사용 목록을 노드로 묶는다(노드 이름 순, 노드가 없는 VM은 끝의 ""). 수는 웹의 VM 목록(`all`) — 사용 목록은 100개에서
 * 잘릴 수 있다 — 으로, 사용 합은 읽힌(`ok`) VM으로 센다.
 */
export function groupByNode(
  usage: readonly VmUsage[],
  all: readonly Vm[],
  nodeName: (id: string) => string,
): NodeGroup[] {
  const nodeOf = new Map(all.map((vm) => [vm.id, vm.status.node ?? vm.spec.node ?? ""]));
  const groups = new Map<string, NodeGroup>();
  const group = (id: string) => {
    let g = groups.get(id);
    if (!g) {
      g = {
        id,
        name: id ? nodeName(id) : "",
        vms: [],
        running: 0,
        stopped: 0,
        failed: 0,
        cpuUsed: 0,
        cpuAlloc: 0,
        memUsed: 0,
        memAlloc: 0,
        io: 0,
        rx: 0,
        tx: 0,
      };
      groups.set(id, g);
    }
    return g;
  };
  for (const vm of all) {
    const g = group(nodeOf.get(vm.id) ?? "");
    if (vm.status.phase === "stopped") g.stopped += 1;
    else if (vm.status.phase === "failed") g.failed += 1;
    else g.running += 1;
  }
  for (const vm of usage) {
    const g = group(vm.node ?? nodeOf.get(vm.vm) ?? "");
    g.vms.push(vm);
    if (vm.usage !== "ok") continue;
    const now = nowOf(vm);
    g.cpuUsed += ((now.cpu ?? 0) / 100) * vm.alloc.vcpus;
    g.cpuAlloc += vm.alloc.vcpus;
    g.memUsed += now.mem ?? 0;
    g.memAlloc += vm.alloc.memory_mib;
    g.io += now.io ?? 0;
    g.rx += now.rx ?? 0;
    g.tx += now.tx ?? 0;
  }
  return [...groups.values()].sort(
    (a, b) => (a.id === "" ? 1 : 0) - (b.id === "" ? 1 : 0) || a.name.localeCompare(b.name),
  );
}

/** 노드의 VM 수 — 실패가 없으면 그 칸은 뺀다(좁은 이름 열에 들게) */
function countsText(t: TFunction, g: Pick<NodeGroup, "running" | "stopped" | "failed">) {
  return t(g.failed > 0 ? "home.nodeCounts" : "home.nodeCountsOk", g);
}

/** 노드 머리 줄: 이름·VM 수, 할당 합, 사용 합(막대는 할당 대비) */
function NodeRow({ g }: { g: NodeGroup }) {
  const { t } = useTranslation();
  const vcpu = (n: number) => +n.toFixed(n < 1 ? 2 : n < 10 ? 1 : 0);
  const cell = (item: Item): ReactNode => {
    if (g.cpuAlloc === 0) return null;
    if (item === "cpu" || item === "mem") {
      const used = item === "cpu" ? g.cpuUsed : g.memUsed;
      const alloc = item === "cpu" ? g.cpuAlloc : g.memAlloc;
      const row = { name: t(ITEM_NAME[item]), value: used, total: alloc };
      return (
        <div className="flex min-w-0 flex-col gap-1">
          <span className="truncate text-xs tabular-nums">
            <span className="font-medium">{item === "cpu" ? vcpu(used) : memText(used)}</span>
            <span className="text-muted-foreground">
              {" / "}
              {item === "cpu" ? t("home.vcpuCount", { count: alloc }) : formatCapacity(alloc)}
            </span>
          </span>
          <Bar row={row} level={meterLevel(row)} size="sm" />
        </div>
      );
    }
    return (
      <span className="@container block truncate text-xs font-medium tabular-nums">
        {item === "io" ? (
          rateText(g.io)
        ) : (
          // 좁은 칸은 받기 + 보내기의 합(VM 줄과 같다)
          <>
            <span aria-hidden className="@min-[11rem]:hidden">
              {rateText(g.rx + g.tx)}
            </span>
            <NetText rx={g.rx} tx={g.tx} className="sr-only @min-[11rem]:not-sr-only" />
          </>
        )}
      </span>
    );
  };
  return (
    <TableRow data-node-row="" className="h-12 bg-surface-1 hover:bg-surface-1">
      <TableCell className="py-1.5">
        <span className="block truncate font-medium">
          {g.id ? (
            <Link
              to={`/nodes/${encodeURIComponent(g.name)}`}
              className="underline-offset-4 hover:underline"
            >
              {g.name}
            </Link>
          ) : (
            t("home.noNode")
          )}
        </span>
        <span className="block truncate text-xs text-muted-foreground">{countsText(t, g)}</span>
      </TableCell>
      <TableCell className="py-1.5 text-xs text-muted-foreground">
        <span className="sr-only">
          {t("home.nodeTotal", { node: g.name || t("home.noNode") })}{" "}
        </span>
        {g.cpuAlloc > 0 && t("home.runningAlloc")}
      </TableCell>
      {ITEMS.map((item) => (
        <TableCell key={item} className="px-2 py-1.5">
          {cell(item)}
        </TableCell>
      ))}
    </TableRow>
  );
}

/**
 * 접속한 노드가 VM 사용 목록을 모르면(롤링 업그레이드 중 — 리뷰 1 중요 4): 클러스터 지표의 범위 평균 CPU 상위 VM을 고르고, 할당은
 * 웹이 가진 VM 목록·볼륨으로 채운다(서버 지원과 상관없다). 사용 칸은 "노드 업그레이드 필요"다.
 */
function useLegacyRows(enabled: boolean): VmUsageResponse | undefined {
  const history = useClusterHistory("hour", enabled);
  const vms = useList("vm");
  const volumes = useList("volume");
  if (!enabled || !history.data || !vms.data) return undefined;
  const byName = new Map(vms.data.map((vm) => [vm.name, vm]));
  const size = new Map((volumes.data ?? []).map((v) => [v.name, v.spec.size_bytes]));
  const rows: VmUsage[] = history.data.top.slice(0, TOP_VMS).flatMap((top) => {
    const vm = byName.get(top.name);
    if (!vm) return [];
    return [
      {
        vm: vm.id,
        name: vm.name,
        phase: vm.status.phase,
        node: vm.status.node ?? undefined,
        alloc: {
          vcpus: vcpus(vm),
          memory_mib: vm.spec.memory_mib,
          disk_bytes: (vm.spec.disks ?? []).reduce((n, d) => n + (size.get(d.volume) ?? 0), 0),
        },
        usage: "unsupported",
        samples: [],
      },
    ];
  });
  return { vms: rows, total: rows.length, unreachable: [], unsupported: [] };
}

/** 보이는 VM 가운데 디스크 I/O·네트워크의 가장 큰 지금 값(막대의 100 %) */
function peaksOf(vms: readonly VmUsage[]): Peaks {
  let io = 0;
  let net = 0;
  for (const vm of vms) {
    if (vm.usage !== "ok") continue;
    const now = nowOf(vm);
    io = Math.max(io, now.io ?? 0);
    net = Math.max(net, now.net ?? 0);
  }
  return { io, net };
}

export function VmUsageWidget({ phone, clusterRead }: { phone: boolean; clusterRead: boolean }) {
  const { t } = useTranslation();
  const [range, setRange] = useChartRange("vms");
  const support = useVmUsageSupport(clusterRead);
  const [sort, setSort] = useState<VmSort>("cpu");
  const [chosenView, setView] = useView();
  // 업그레이드 중(옛 노드)에는 노드별로 묶을 자료가 없다 — 전체만
  const view: VmUsageView = support === "no" ? "all" : chosenView;
  const top = useVmUsage(sort, TOP_VMS, support === "yes" && view === "all");
  const all = useVmUsage(sort, NODE_LIMIT, support === "yes" && view === "nodes", NODE_WINDOW_MS);
  const usage = view === "nodes" ? all : top;
  const nodes = useList("node");
  const vmList = useList("vm");
  const titleId = useId();
  const legacy = useLegacyRows(support === "no");
  const names = new Map((nodes.data ?? []).map((n) => [n.id, n.name]));
  const nodeName = (id: string) => names.get(id) ?? id.slice(-8);
  const data = support === "no" ? legacy : usage.data;
  const byId = new Map((vmList.data ?? []).map((vm) => [vm.id, vm]));
  const groups = view === "nodes" && data ? groupByNode(data.vms, vmList.data ?? [], nodeName) : [];
  // 보이는 줄: 전체 = 상위 8, 노드별 = 노드마다 상위 NODE_TOP_VMS
  const shown =
    view === "nodes" ? groups.flatMap((g) => g.vms.slice(0, NODE_TOP_VMS)) : (data?.vms ?? []);
  const guest = useGuestInfos(shown.flatMap((vm) => byId.get(vm.vm) ?? []));
  const peaks = peaksOf(shown);
  // 이름 열의 폭: 클러스터의 VM 이름 길이에 맞춘다(보이는 VM이 바뀌어도 그대로 — 표가 움직이지 않게). 12~24글자
  const longest = Math.max(0, ...(vmList.data ?? []).map((vm) => vm.name.length));
  const nameCol = `${Math.min(24, Math.max(18, longest + 3))}ch`;

  const sortPicker = (
    <ToggleGroup
      type="single"
      variant="outline"
      size="sm"
      spacing={0}
      value={sort}
      onValueChange={(v) => v && setSort(v as VmSort)}
      aria-label={t("home.vmSort")}
    >
      {SORTS.map((s) => (
        <ToggleGroupItem key={s} value={s} className="px-2.5 text-xs">
          {t(`home.sort.${s}`)}
        </ToggleGroupItem>
      ))}
    </ToggleGroup>
  );
  const viewPicker = support !== "no" && (
    <ToggleGroup
      type="single"
      variant="outline"
      size="sm"
      spacing={0}
      value={view}
      onValueChange={(v) => v && setView(v as VmUsageView)}
      aria-label={t("home.vmView")}
    >
      {VIEWS.map((v) => (
        <ToggleGroupItem key={v} value={v} className="px-2.5 text-xs">
          {t(`home.vmViewOf.${v}`)}
        </ToggleGroupItem>
      ))}
    </ToggleGroup>
  );
  const allLink = (
    <Link
      to={`/vms?sort=${LIST_SORT[sort]}`}
      className="inline-flex items-center gap-0.5 text-sm whitespace-nowrap underline-offset-4 hover:underline"
    >
      {t("home.viewAll")}
      <ChevronRight aria-hidden className="size-3.5" />
    </Link>
  );

  // 요약 한 줄: 모든 VM의 실행·정지·실패 수와 지금 정렬 값이 가장 큰 VM
  const counts = { running: 0, stopped: 0, failed: 0 };
  for (const vm of vmList.data ?? []) {
    if (vm.status.phase === "stopped") counts.stopped += 1;
    else if (vm.status.phase === "failed") counts.failed += 1;
    else counts.running += 1;
  }
  const leader = (data?.vms ?? []).find((vm) => vm.usage === "ok");
  const leaderItem = SORT_ITEM[sort];
  const summary = vmList.data && (
    <p className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-[13px] tabular-nums">
      <span>{t("home.vmCounts", counts)}</span>
      {leader && support !== "no" && (
        <>
          <span aria-hidden className="text-muted-foreground">
            ·
          </span>
          <span className="min-w-0 truncate">
            <span className="text-muted-foreground">
              {t("home.vmLeader", { metric: t(ITEM_NAME[leaderItem]) })}{" "}
            </span>
            <Link
              to={`/vms/${encodeURIComponent(leader.name)}?tab=monitor`}
              className="font-medium underline-offset-4 hover:underline"
            >
              {leader.name}
            </Link>{" "}
            {itemText(t, leaderItem, nowOf(leader))}
          </span>
        </>
      )}
    </p>
  );

  // 줄 자리를 지킨다(계획 85 — 실시간으로 VM이 상위 목록에서 빠질 때 카드 높이와 그 아래가 움직이지 않게): 이 보기에서 본 가장
  // 많은 줄 수만큼 빈 줄을 남긴다. 보기를 바꾸면 그 보기의 줄 수로 다시 센다. 휴대폰 카드는 높이가 저마다라 그대로 둔다.
  const count = view === "nodes" ? shown.length + groups.length : shown.length;
  const [slots, setSlots] = useState({ view, n: 0 });
  if (slots.view !== view) {
    setSlots({ view, n: count });
  } else if (count > slots.n) {
    setSlots({ view, n: count });
  }

  const more = (g: NodeGroup) => g.vms.length - NODE_TOP_VMS;
  const moreRow = (g: NodeGroup) =>
    more(g) > 0 && (
      <Link
        to={`/vms?node=${encodeURIComponent(g.id)}`}
        className="text-xs text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
      >
        {t("home.nodeMore", { count: more(g), node: g.name })}
      </Link>
    );
  const rowProps = (vm: VmUsage) => ({
    vm,
    full: byId.get(vm.vm),
    range,
    peaks,
    guest,
  });

  let body: ReactNode;
  if (!data) {
    body = (
      <p className="text-sm text-muted-foreground">
        {usage.isError ? errorMessage(t, usage.error) : t("common.loading")}
      </p>
    );
  } else if (data.vms.length === 0) {
    body = <p className="text-sm text-muted-foreground">{t("home.noVms")}</p>;
  } else if (phone) {
    body =
      view === "nodes" ? (
        <div className="flex flex-col gap-3" aria-labelledby={titleId}>
          {groups.map((g) => (
            <section key={g.id} aria-label={g.name || t("home.noNode")}>
              <h3 className="flex flex-wrap items-baseline gap-x-2 border-b pb-1 text-sm font-medium">
                {g.name || t("home.noNode")}
                <span className="text-xs font-normal text-muted-foreground">
                  {countsText(t, g)}
                </span>
              </h3>
              <ul>
                {g.vms.slice(0, NODE_TOP_VMS).map((vm) => (
                  <VmCard key={vm.vm} {...rowProps(vm)} />
                ))}
              </ul>
              {moreRow(g)}
            </section>
          ))}
        </div>
      ) : (
        <ul aria-labelledby={titleId}>
          {data.vms.map((vm) => (
            <VmCard key={vm.vm} {...rowProps(vm)} node={vm.node ? nodeName(vm.node) : undefined} />
          ))}
        </ul>
      );
  } else {
    body = (
      <Table aria-labelledby={titleId} className="min-w-[46rem] table-fixed">
        {/* 열 폭 고정: 이름(클러스터의 이름 길이)·할당은 정한 폭, 사용 넷이 남은 폭을 나눈다(막대가 넓어진다) */}
        <colgroup>
          <col style={{ width: nameCol }} />
          <col className="w-[8.5rem]" />
          {ITEMS.map((i) => (
            <col key={i} />
          ))}
        </colgroup>
        <TableHeader>
          <TableRow>
            <TableHead>{t("home.vmCol")}</TableHead>
            <TableHead>{t("home.groupAlloc")}</TableHead>
            {ITEMS.map((item) => (
              <TableHead key={item} className="px-2">
                <span className="sr-only">{t("home.groupUse")} </span>
                {t(ITEM_NAME[item])}
              </TableHead>
            ))}
          </TableRow>
        </TableHeader>
        <TableBody>
          {view === "nodes"
            ? groups.map((g) => (
                <Fragment key={g.id}>
                  <NodeRow g={g} />
                  {g.vms.slice(0, NODE_TOP_VMS).map((vm) => (
                    <VmRow key={vm.vm} {...rowProps(vm)} />
                  ))}
                  {more(g) > 0 && (
                    <TableRow className="h-8 hover:bg-transparent">
                      <TableCell colSpan={2 + ITEMS.length} className="py-1 pl-6">
                        {moreRow(g)}
                      </TableCell>
                    </TableRow>
                  )}
                </Fragment>
              ))
            : data.vms.map((vm) => (
                <VmRow
                  key={vm.vm}
                  {...rowProps(vm)}
                  node={vm.node ? nodeName(vm.node) : undefined}
                />
              ))}
          {Array.from({ length: Math.max(0, slots.n - count) }, (_, i) => (
            <TableRow key={`slot-${i}`} aria-hidden data-slot="vm-usage-slot" className="h-14">
              <TableCell colSpan={2 + ITEMS.length} />
            </TableRow>
          ))}
        </TableBody>
      </Table>
    );
  }
  const left = [
    ...(data?.unreachable ?? []).map((n) => t("metrics.nodeUnreachable", { node: n })),
    ...(data?.unsupported ?? []).map((n) => t("metrics.nodeUnsupported", { node: n })),
  ];
  return (
    <WidgetCard
      title={t("home.widget.vmUsage")}
      titleId={titleId}
      action={
        <div className="flex flex-wrap items-center justify-end gap-x-3 gap-y-1">
          {support !== "no" && !phone && sortPicker}
          {/* 작은 사용 차트의 기간(이 위젯만) */}
          {support !== "no" && (
            <ChartRange name={t("home.widget.vmUsage")} value={range} onChange={setRange} />
          )}
          {allLink}
        </div>
      }
    >
      <p className="-mt-2 flex flex-wrap items-center gap-x-1.5 text-xs text-muted-foreground">
        {support === "no" ? (
          t("home.vmUsageUpgrading")
        ) : (
          <>
            <span>
              {view === "nodes"
                ? t("home.vmUsageSubNodes", {
                    sort: t(`home.sortBy.${sort}`),
                    count: NODE_TOP_VMS,
                  })
                : t("home.vmUsageSub", { sort: t(`home.sortBy.${sort}`), count: TOP_VMS })}
            </span>
            <span aria-hidden>·</span>
            <RefreshNote secs={refreshSecs(range)} />
            {/* 할당 = 그 VM에 준 vCPU·메모리·디스크 크기(꺼져 있어도) */}
            <AllocHelp />
          </>
        )}
      </p>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        {viewPicker}
        {/* 휴대폰은 정렬 넷이 제목 옆에 들지 않아 제목이 꺾였다 — 본문 위 줄로 */}
        {support !== "no" && phone && <div className="min-w-0 overflow-x-auto">{sortPicker}</div>}
        {summary}
      </div>
      <div className="min-w-0 overflow-x-auto">{body}</div>
      {left.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("metrics.leftOut", { nodes: left.join(", ") })}
        </p>
      )}
    </WidgetCard>
  );
}
