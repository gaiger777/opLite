// VM별 사용량(계획 80-5, VM 목록 2차 — 2026-12-03 사용자): 보기 "전체"(정렬 순 상위 8 VM)와 "노드별"(모든 노드의 머리 줄 —
// 노드 전체·노드 사용·할당, 노드별 현황 카드와 같은 수 — + 노드마다 상위 VM, 노드 하나를 골라 볼 수 있다). VM 줄마다 이름·주소(모르면 까닭)·할당과, 사용 넷(CPU·메모리·디스크 I/O·네트워크)의 작은 차트 + 지금 값 +
// 막대. 위에 한 줄 요약(실행·정지·실패 수와 가장 많이 쓰는 VM). 정렬 CPU·메모리·디스크 I/O·네트워크 전환, "모두 보기"는 VM
// 목록을 같은 정렬로 연다. 표는 열 폭이 고정(`table-fixed`)이다 — 이름·할당 열은 클러스터의 VM 이름 길이에 맞춘 폭이고 남는
// 폭은 사용 열(막대)이 나눈다. VM 수·값으로 흔들리지 않는다. 자료는 `GET /metrics/vms`(80-4)이고 접속한 노드가 기능을 알리지
// 않으면(업그레이드 중) 지난 상위 VM 표(클러스터 지표의 범위 평균)로 대신한다. 휴대폰은 카드.
import { cn } from "cn";
import { ChevronRight, TriangleAlert } from "lucide-react";
import { Fragment, type ReactNode, useId, useRef, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { Node, Vm } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { useClusterHistory } from "@/charts/metrics";
import { CALM_ADD_MS } from "@/components/data-table/calm";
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
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { usage as placedOn } from "@/dashboard/CapacityWidget";
import { ChartRange, RefreshNote } from "@/dashboard/ChartRange";
import { FtCopyCard, FtCopyRow } from "@/dashboard/FtCopyRow";
import { NetText } from "@/dashboard/NetText";
import { AllocValue } from "@/dashboard/MeterFacts";
import { AllocHelp, definedOf } from "@/dashboard/ResourcesWidget";
import { Sparkline } from "@/dashboard/Sparkline";
import { cpuLimitSub, memoryLimitSub } from "@/dashboard/texts";
import {
  type HomeRange,
  lastValue,
  memText,
  nodeTrend,
  pctText,
  rateText,
  refreshSecs,
  type Trend,
  useChartRange,
  useNodeLive,
  useNodeTrendHistory,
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
import { useNarrow } from "@/dashboard/useNarrow";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { useDebounced } from "@/lib/useDebounced";
import type { NodeLimits } from "@/overcommit/model";
import { type NodeCapacity, useCapacity } from "@/physical/api";
import {
  diskTotalText,
  type DiskSummary,
  nodeDisks,
  type VmDisks,
  vmDisks,
} from "@/physical/disks";
import { guestMemory, ipFacts, osOf, startedOf, useGuestInfos } from "@/vms/facts";
import { ftCopyMib, ftCopyNode } from "@/vms/ft/model";
import { IpText } from "@/vms/IpText";
import { vcpus } from "@/vms/vcpus";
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
/** "노드별" 보기에서 고른 노드(id, ""이면 모든 노드 — 사용자별로 기억) */
const NODE_PREF = "home.vmUsageNode";
/** 노드가 이보다 많으면 노드 고르기가 칩이 아니라 목록 상자다 */
const NODE_CHIPS = 6;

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

/** "노드별" 보기의 고른 노드(사용자별로 기억 — 없는 노드면 모든 노드로 본다) */
function useFocusNode(): [string, (id: string) => void] {
  const { user } = usePrincipal();
  const [focus, setFocus] = useState(() => readUserPref(user, NODE_PREF) ?? "");
  return [
    focus,
    (id) => {
      setFocus(id);
      writeUserPref(user, NODE_PREF, id);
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
 * 사용 칸 하나: 작은 차트(기간) + 지금 값 + 막대. CPU는 vCPU 대비 %, 메모리는 게스트 안의 %와 노드 사용량(QEMU의 몫과 내결함성
 * 사본이 들어 할당보다 클 수 있다 — 에이전트가 없으면 노드 사용량만, 차트는 늘 노드 사용량), 디스크 I/O·
 * 네트워크는 보이는 VM 가운데 가장 큰 값 대비. 칸이 좁으면(컨테이너 질의) 할당 글을 접는다 — 풍선·읽어 주기에는 늘 있다.
 */
function UsageCell({
  vm,
  item,
  trend,
  now,
  range,
  peaks,
  disk,
  guestMem,
  stacked = false,
}: {
  vm: VmUsage;
  item: Item;
  trend: Trend | undefined;
  now: Now;
  range: HomeRange;
  peaks: Peaks;
  /** VM 디스크의 실제 사용·할당(볼륨 상태) — 디스크 칸이 I/O 앞에 말한다 */
  disk?: VmDisks;
  /** 게스트 안의 메모리 — 모르면 null */
  guestMem: ReturnType<typeof guestMemory>;
  stacked?: boolean;
}) {
  const { t } = useTranslation();
  // 디스크 칸: 실제 사용 / 할당(%) · I/O — 막대는 사용 ÷ 할당. 볼륨 사용을 모르면 I/O만(옛 칸)
  const used = item === "io" && disk && disk.known && disk.provisioned > 0 ? disk : undefined;
  const value = now[item];
  const mem = item === "mem" && value !== null ? guestMem : null;
  // 좁은 칸에서 줄이 바뀌어도 숫자와 단위는 붙어 있게
  const nodeMem =
    item === "mem" &&
    value !== null &&
    t("home.memNode", { size: memText(value).replace(" ", "\u00a0") });
  const text = mem ? percentText(mem.used, mem.total) : itemText(t, item, now);
  const name = t(ITEM_NAME[item]);
  const total =
    item === "cpu" ? 100 : item === "mem" ? (mem?.total ?? 0) : Math.max(peaks[item], 1);
  const alloc = used
    ? `/ ${formatBytes(used.provisioned)} (${percentText(used.used, used.provisioned)}) · ${t("disk.io", { rate: text })}`
    : item === "cpu"
      ? t("home.ofVcpus", { count: vm.alloc.vcpus })
      : mem
        ? `${memText(mem.used)} / ${memText(mem.total)} · ${nodeMem}`
        : nodeMem
          ? t("home.memOnNode")
          : null;
  const row = used
    ? { name: t("disk.vmUsed"), value: used.used, total: used.provisioned }
    : { name, value: mem?.used ?? value ?? 0, total };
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
  const shown = used ? (
    <span
      className="font-medium"
      title={
        used.measuredAt === undefined
          ? undefined
          : t("disk.measuredAt", { time: formatStamp(new Date(used.measuredAt)) })
      }
    >
      {formatBytes(used.used)}
    </span>
  ) : item === "net" ? (
    <NetText rx={now.rx} tx={now.tx} className="whitespace-nowrap" />
  ) : (
    <span className="font-medium" title={nodeMem ? t("home.memNodeTip") : undefined}>
      {text}
    </span>
  );
  const bar = used ? (
    <Bar row={row} level={meterLevel(row)} size="sm" />
  ) : value === null || (item === "mem" && !mem) ? (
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
        {/* 끝 점(지금 값)이 오른쪽 끝에서 반 넘게 나오므로 그만큼 비운다(카드 줄이 3px 옆으로 밀렸다) */}
        <div className="pr-1 [&>div]:w-full">{chart}</div>
        <span className="flex min-w-0 flex-wrap items-baseline gap-x-1 text-xs tabular-nums">
          <span className="text-muted-foreground">{name}</span>
          {shown}
          {alloc && (
            <span className="truncate text-muted-foreground" title={alloc}>
              {alloc}
            </span>
          )}
        </span>
        {bar}
      </div>
    );
  }
  return (
    <div className="flex min-w-0 items-center gap-1.5">
      {chart}
      <div data-value className="@container flex min-w-0 flex-1 flex-col gap-1">
        <span
          className={cn(
            "flex min-w-0 items-baseline gap-1 text-[13px] leading-4 tabular-nums",
            (used || nodeMem) && "flex-wrap gap-y-0",
          )}
        >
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
          {nodeMem && (
            <span
              className="flex flex-wrap gap-x-1 text-xs whitespace-nowrap text-muted-foreground"
              title={t("home.memNodeTip")}
            >
              {mem ? (
                <>
                  {/* 좁은 칸에서는 "/ 전체"가 다음 줄로(옆 칸을 덮지 않게) */}
                  <span>{memText(mem.used)}</span>
                  <span>/ {memText(mem.total)}</span>
                  <span className="whitespace-normal">· {nodeMem}</span>
                </>
              ) : (
                alloc
              )}
            </span>
          )}
          {alloc && !used && !nodeMem && (
            <span
              className="hidden truncate text-xs text-muted-foreground @min-[8.5rem]:inline"
              title={alloc}
            >
              {alloc}
            </span>
          )}
          {/* 디스크 칸: "/ 할당 (%)"와 "· I/O"는 접지 않고 다음 줄로(잘리지 않게) */}
          {used && (
            <>
              <span className="text-xs text-muted-foreground">
                / {formatBytes(used.provisioned)}
                {/* 스냅샷까지 담은 자리는 할당보다 클 수 있다 — 그때의 비율은 뜻이 없다 */}
                {used.used <= used.provisioned && (
                  <>
                    {" "}
                    <span className="whitespace-nowrap">
                      ({percentText(used.used, used.provisioned)})
                    </span>
                  </>
                )}
              </span>
              <span className="text-xs text-muted-foreground">
                · {t("disk.io", { rate: text })}
              </span>
            </>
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
  /** VM 디스크의 실제 사용·할당(볼륨을 읽을 수 없으면 없다) */
  disk?: VmDisks;
}

/** 이름 칸 둘째 줄: (노드 ·) 주소 또는 그 까닭 */
function SubLine({ full, node, guest }: Pick<RowProps, "full" | "node" | "guest">) {
  return (
    <span className="flex min-w-0 items-center gap-1 pl-3.5 text-xs text-muted-foreground">
      {node && (
        <>
          {/* 긴 노드 이름은 줄인다(주소·까닭 자리를 다 먹지 않게) */}
          <span className="min-w-0 shrink-[4] truncate" title={node}>
            {node}
          </span>
          <span aria-hidden>·</span>
        </>
      )}
      {full && <IpText facts={ipFacts(full, guest(full))} className="truncate" />}
    </span>
  );
}

function VmRow({ vm, full, node, range, peaks, guest, disk }: RowProps) {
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
            <UsageCell
              vm={vm}
              item={item}
              trend={trend}
              now={now}
              range={range}
              peaks={peaks}
              disk={disk}
              guestMem={full ? guestMemory(full, guest(full)) : null}
            />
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

function VmCard({ vm, full, node, range, peaks, guest, disk }: RowProps) {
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
              disk={disk}
              guestMem={full ? guestMemory(full, guest(full)) : null}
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

/**
 * 노드 하나의 용량·할당(노드별 현황 카드와 같은 자료 — `GET /capacity`, 없으면 노드 상태와 VM 목록). 할당은 그 노드에 속한
 * **모든 VM**(꺼진 것도, 템플릿 빼고)이고 그 가운데 켜진(QEMU가 뜬) VM의 몫을 따로 든다.
 */
export interface HostFacts {
  online: boolean;
  /** 노드의 논리 CPU 수 */
  threads: number;
  /** 노드 메모리(MiB) */
  memoryMib: number;
  /** 할당의 분모: 계획 86 한도가 있으면 할당 가능, 없으면 노드 전체 */
  cpuOf: number;
  memOf: number;
  /** 계획 86 한도(있으면 노드 줄의 "할당·고정"이 할당 가능 = 물리 × 배율) */
  limits?: NodeLimits;
  /** 셀 수 없으면(옛 서버 + 모든 VM을 볼 수 없음) 없다 — 화면은 "—" */
  alloc?: { vcpus: number; memMib: number; vcpusOn: number; memOnMib: number };
  /** 노드의 디스크(디스크마다 한 번 — `/capacity`가 없으면 없다) */
  disk?: DiskSummary;
}

export interface Host {
  id: string;
  name: string;
  facts: HostFacts;
}

/**
 * 노드별 보기의 노드(위트니스 빼고, 오프라인 포함, 이름 순). `vms`는 이 사용자가 모든 VM을 볼 수 있을 때만 준다(옛 서버의
 * 할당을 VM 목록으로 셀 때 — 일부만 보이면 모자란 수다).
 */
export function hostsOf(
  nodes: readonly Node[],
  caps: readonly NodeCapacity[] | undefined,
  vms: readonly Vm[] | undefined,
): Host[] {
  return nodes
    .filter((n) => !n.spec.witness)
    .map((n) => {
      const cap = caps?.find((c) => c.id === n.id);
      const limits = cap?.limits ?? undefined;
      const threads = cap?.cpu.threads ?? n.status.cpus;
      const memoryMib = cap?.memory.total_mib ?? n.status.memory_mib;
      let alloc: HostFacts["alloc"];
      if (cap?.cpu.vcpus_defined !== undefined && cap.memory.defined_mib !== undefined) {
        alloc = {
          vcpus: cap.cpu.vcpus_defined,
          memMib: cap.memory.defined_mib,
          vcpusOn: cap.cpu.vcpus_allocated,
          memOnMib: cap.memory.allocated_mib,
        };
      } else if (vms) {
        const defined = definedOf(vms, n.id);
        const on = placedOn(n, [...vms]);
        alloc = {
          vcpus: defined.vcpus,
          memMib: defined.memoryMib,
          vcpusOn: on.vcpus,
          memOnMib: on.memoryMib,
        };
      }
      return {
        id: n.id,
        name: n.name,
        facts: {
          online: cap?.online ?? n.status.online,
          threads,
          memoryMib,
          cpuOf: limits?.vcpus_allocatable ?? threads,
          memOf: limits?.memory_allocatable_mib ?? memoryMib,
          limits,
          alloc,
          disk: cap ? nodeDisks(cap) : undefined,
        },
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** 노드 하나의 묶음: 노드(용량·할당 — 모르는 노드·노드 없는 VM이면 없다), 그 노드의 VM 수(웹의 VM 목록)와 사용 목록의 VM */
export interface NodeGroup {
  /** 노드 id(없으면 "") */
  id: string;
  name: string;
  host?: HostFacts;
  /** 정렬 순 VM(읽은 것 모두) */
  vms: VmUsage[];
  running: number;
  stopped: number;
  failed: number;
  /** 이 노드에 대기하는 무중단 이중화 VM(이름 순) — VM 수에는 들지 않는다 */
  copies: Vm[];
}

/**
 * VM 사용 목록을 노드로 묶는다. 모든 노드(`hosts` — VM이 없어도·오프라인이어도)가 한 묶음이고 노드 이름 순, 노드가 없는 VM은
 * 끝의 "". 수는 웹의 VM 목록(`all`, 템플릿 빼고 — 사용 목록은 100개에서 잘릴 수 있다)으로 센다.
 */
export function groupByNode(
  usage: readonly VmUsage[],
  all: readonly Vm[],
  hosts: readonly Host[],
  nodeName: (id: string) => string,
): NodeGroup[] {
  const nodeOf = new Map(all.map((vm) => [vm.id, vm.status.node ?? vm.spec.node ?? ""]));
  const groups = new Map<string, NodeGroup>();
  const group = (id: string, host?: Host) => {
    let g = groups.get(id);
    if (!g) {
      g = {
        id,
        name: host?.name ?? (id ? nodeName(id) : ""),
        host: host?.facts,
        vms: [],
        running: 0,
        stopped: 0,
        failed: 0,
        copies: [],
      };
      groups.set(id, g);
    }
    return g;
  };
  for (const host of hosts) group(host.id, host);
  for (const vm of all) {
    if (vm.spec.template) continue;
    const g = group(nodeOf.get(vm.id) ?? "");
    if (vm.status.phase === "stopped") g.stopped += 1;
    else if (vm.status.phase === "failed") g.failed += 1;
    else g.running += 1;
    const copy = ftCopyNode(vm);
    if (copy) group(copy).copies.push(vm);
  }
  for (const g of groups.values()) g.copies.sort((a, b) => a.name.localeCompare(b.name));
  for (const vm of usage) group(vm.node ?? nodeOf.get(vm.vm) ?? "").vms.push(vm);
  return [...groups.values()].sort(
    (a, b) => (a.id === "" ? 1 : 0) - (b.id === "" ? 1 : 0) || a.name.localeCompare(b.name),
  );
}

/**
 * "노드 없음" 묶음을 `show`일 때만 둔다(없어졌으면 빈 묶음으로 자리를 지킨다). 막 만든 VM은 노드가 정해지기 전 잠깐 이 묶음에
 * 들므로, VM을 잇달아 만들면 줄이 나타났다 사라지기를 되풀이해 깜빡인다(실험실 soak — 사용자 2026-12-20: "눈이 아프다").
 * `show`는 묶음이 있는지를 몇 초 늦춘 값이다.
 */
export function withUnplaced(groups: NodeGroup[], show: boolean): NodeGroup[] {
  const has = groups.some((g) => g.id === "");
  if (!show) return has ? groups.filter((g) => g.id !== "") : groups;
  if (has || groups.length === 0) return groups;
  return [...groups, { id: "", name: "", vms: [], running: 0, stopped: 0, failed: 0, copies: [] }];
}

/**
 * 이름 열의 폭: 클러스터의 VM 이름 길이에 맞춘다(보이는 VM이 바뀌어도 그대로 — 표가 움직이지 않게). 18~24글자. 늘기만 한다 —
 * 긴 이름의 VM을 잇달아 만들고 지우면 폭이 오가며 표가 좌우로 흔들렸다(실험실 soak — 사용자 2026-12-20: "어지럽다").
 */
export function useNameCol(names: string[]): string {
  const longest = Math.max(0, ...names.map((name) => name.length));
  const [widest, setWidest] = useState(longest);
  if (longest > widest) setWidest(longest);
  return `${Math.min(24, Math.max(18, Math.max(widest, longest) + 3))}ch`;
}

/** 노드의 VM 수 — 실패가 없으면 그 칸은 뺀다(좁은 이름 열에 들게), VM이 없으면 "VM 없음", 이중화의 대기 VM은 있을 때만 */
function countsText(t: TFunction, { running, stopped, failed, copies }: NodeGroup) {
  const vms =
    running + stopped + failed === 0
      ? t("home.nodeNoVms")
      : t(failed > 0 ? "home.nodeCounts" : "home.nodeCountsOk", { running, stopped, failed });
  return copies.length > 0 ? `${vms} · ${t("home.nodeStandby", { n: copies.length })}` : vms;
}

type NodeSeries = Record<string, Parameters<typeof nodeTrend>[0]> | undefined;

/** 노드의 사용(노드별 현황 카드와 같다): 1시간이면 실시간 점, 아니면 그 노드의 기록 */
function useHostTrend(g: NodeGroup, range: HomeRange, live: NodeSeries): Trend | undefined {
  const history = useNodeTrendHistory(g.name, range, !!g.host);
  if (!g.host) return undefined;
  if (range === "hour") {
    const samples = live?.[g.id];
    return samples ? nodeTrend(samples) : undefined;
  }
  return history.data;
}

/** 노드의 지금 사용(데스크톱 줄·휴대폰 머리가 함께 쓴다 — 노드 카드의 지금 값과 같다) */
function hostNow(host: HostFacts, trend: Trend | undefined) {
  const cpu = lastValue(trend?.cpu ?? []);
  const memPct = lastValue(trend?.mem ?? []);
  const rx = lastValue(trend?.rx ?? []);
  const tx = lastValue(trend?.tx ?? []);
  return {
    cpu,
    memPct,
    /** 사용 메모리(MiB) — 노드 메모리 × 사용률 */
    memUsed: memPct === null ? null : Math.round((memPct / 100) * host.memoryMib),
    io: lastValue(trend?.io ?? []),
    rx,
    tx,
  };
}

/**
 * 노드의 할당 글: "할당 2 / 4 vCPU (실행 1)", "할당 768 MiB (실행 512 MiB)" — 노드 카드처럼 분모를 넘으면 배수(×n). 메모리의
 * 분모가 노드 전체면 사용 글("/ 7.4 GiB")에 이미 있어 적지 않는다(계획 86 한도 — 할당 가능 — 일 때만). 할당은 이 노드에 속한 VM의
 * 합이라, 무중단 이중화의 대기 VM이 예약한 몫은 따로 적는다("· 대기 2 GiB").
 */
function HostAlloc({
  host,
  item,
  copies,
}: {
  host: HostFacts;
  item: "cpu" | "mem";
  copies: readonly Vm[];
}) {
  const { t } = useTranslation();
  const a = host.alloc;
  if (!a) return <span title={t("home.allocPartial")}>{t("meter.allocated")} —</span>;
  const text =
    item === "cpu"
      ? t("home.cpuAllocShort", { vcpus: a.vcpus, threads: host.cpuOf })
      : host.memOf === host.memoryMib
        ? formatCapacity(a.memMib)
        : `${formatCapacity(a.memMib)} / ${formatCapacity(host.memOf)}`;
  return (
    <>
      {t("meter.allocated")}{" "}
      <span className="inline-flex flex-wrap items-baseline gap-x-1">
        <AllocValue
          text={text}
          value={item === "cpu" ? a.vcpus : a.memMib}
          total={item === "cpu" ? host.cpuOf : host.memOf}
        />
      </span>{" "}
      {t("home.nodeOn", {
        on: item === "cpu" ? a.vcpusOn : formatCapacity(a.memOnMib),
      })}
      {copies.length > 0 && (
        <span title={t("vms.ftList.memory")}>
          {" · "}
          {t("home.nodeStandby", {
            n:
              item === "cpu"
                ? copies.reduce((n, vm) => n + vcpus(vm), 0)
                : formatCapacity(copies.reduce((n, vm) => n + ftCopyMib(vm), 0)),
          })}
        </span>
      )}
    </>
  );
}

/** 노드 이름(노드 화면으로) + 오프라인 칩 */
function NodeName({ g }: { g: NodeGroup }) {
  const { t } = useTranslation();
  if (!g.id) return <>{t("home.noNode")}</>;
  return (
    <span className="flex min-w-0 items-center gap-1.5">
      <Link
        to={`/nodes/${encodeURIComponent(g.name)}`}
        className="truncate underline-offset-4 hover:underline"
      >
        {g.name}
      </Link>
      {g.host && !g.host.online && (
        <StatusChip tone="danger">{t("dashboard.nodeOffline")}</StatusChip>
      )}
    </span>
  );
}

/**
 * 노드 머리 줄: 노드를 말한다 — 이름·VM 수, 노드 전체(할당 열), CPU·메모리는 노드의 사용(노드 지표 — 막대는 노드 전체 대비) +
 * 그 아래 할당(모든 VM, 켜진 몫), 디스크 I/O·네트워크는 노드의 사용. 노드별 현황 카드와 같은 수다.
 */
function NodeRow({ g, range, live }: { g: NodeGroup; range: HomeRange; live: NodeSeries }) {
  const { t } = useTranslation();
  const trend = useHostTrend(g, range, live);
  const host = g.host;
  const now = host && hostNow(host, trend);
  const dim = !!host && !host.online;
  const cell = (item: Item): ReactNode => {
    if (!host || !now) return null;
    if (item === "cpu" || item === "mem") {
      const pct = item === "cpu" ? now.cpu : now.memPct;
      const name = t(ITEM_NAME[item]);
      const main =
        pct === null ? "—" : item === "cpu" ? pctText(pct) : formatCapacity(now.memUsed!);
      const of =
        item === "mem"
          ? `/ ${formatCapacity(host.memoryMib)}${pct === null ? "" : ` · ${pctText(pct)}`}`
          : null;
      const row = { name, value: pct ?? 0, total: 100 };
      // 할당 글은 칸 폭 전체에 — 좁으면(1440 화면) 접지 않고 다음 줄로
      return (
        <div className="flex min-w-0 flex-col gap-1">
          <div className="flex min-w-0 items-center gap-1.5">
            <Sparkline
              values={trend?.[item] ?? []}
              times={trend?.t}
              resource={item}
              max={100}
              format={pctText}
              dim={dim}
              className="w-10 shrink-0"
              label={t("home.sparkOf", {
                vm: g.name,
                name,
                range: t(`home.range.${range}`),
                value: pct === null ? "—" : pctText(pct),
              })}
            />
            <div data-value className="@container flex min-w-0 flex-1 flex-col gap-1">
              <span className="flex min-w-0 items-baseline gap-1 text-[13px] leading-4 tabular-nums">
                <span className="font-medium">{main}</span>
                {of && (
                  <span
                    className="hidden truncate text-xs text-muted-foreground @min-[8.5rem]:inline"
                    title={of}
                  >
                    {of}
                  </span>
                )}
              </span>
              {pct === null ? (
                <div className="h-1.5" />
              ) : (
                <Bar row={row} level={meterLevel(row)} size="sm" />
              )}
            </div>
          </div>
          <span data-alloc className="text-xs break-keep text-muted-foreground tabular-nums">
            <HostAlloc host={host} item={item} copies={g.copies} />
          </span>
        </div>
      );
    }
    if (item === "io") return <HostDisk host={host} io={now.io} />;
    return (
      <span className="@container block truncate text-xs font-medium tabular-nums">
        {now.rx === null && now.tx === null ? (
          "—"
        ) : (
          // 좁은 칸은 받기 + 보내기의 합(VM 줄과 같다)
          <>
            <span aria-hidden className="@min-[11rem]:hidden">
              {rateText((now.rx ?? 0) + (now.tx ?? 0))}
            </span>
            <NetText rx={now.rx} tx={now.tx} className="sr-only @min-[11rem]:not-sr-only" />
          </>
        )}
      </span>
    );
  };
  return (
    <TableRow
      data-node-row=""
      className={cn("h-16 bg-surface-1 hover:bg-surface-1", dim && "text-muted-foreground")}
    >
      <TableCell className="py-1.5">
        <span className="sr-only">
          {t("home.nodeRowName", { node: g.name || t("home.noNode") })}{" "}
        </span>
        <span className="block truncate font-medium">
          <NodeName g={g} />
        </span>
        <span className="block truncate text-xs text-muted-foreground">{countsText(t, g)}</span>
      </TableCell>
      <TableCell className="py-1.5 text-xs leading-5 tabular-nums">
        {host && (
          <>
            <span className="block truncate">
              {t("home.allocShort", {
                vcpus: host.cpuOf,
                memory: formatCapacity(host.memOf),
              })}
            </span>
            {host.limits ? (
              <span
                className="block truncate text-muted-foreground"
                title={`${cpuLimitSub(t, host.limits)} · ${memoryLimitSub(t, host.limits)}`}
              >
                {t("home.nodeAllocatable", { sub: cpuLimitSub(t, host.limits) })}
              </span>
            ) : (
              <span className="block truncate text-muted-foreground">{t("home.nodeCapacity")}</span>
            )}
          </>
        )}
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
 * 노드 머리 줄의 디스크 칸: 그 노드 VM 디스크(볼륨)의 실제 사용 합 / 할당 합(막대) · I/O, 아래 줄은 노드의 디스크(디스크마다
 * 한 번 — 한 파일시스템의 풀 여럿은 하나로)의 사용 / 전체. `/capacity`의 새 칸이 없으면 I/O만(옛 칸).
 */
function HostDisk({ host, io }: { host: HostFacts; io: number | null }) {
  const { t } = useTranslation();
  const d = host.disk;
  const ioText = io === null ? "—" : rateText(io);
  if (!d || d.vmUsed === undefined) {
    return <span className="block truncate text-xs font-medium tabular-nums">{ioText}</span>;
  }
  const row = { name: t("disk.vmUsed"), value: d.vmUsed, total: Math.max(d.provisioned, 1) };
  return (
    <div data-host-disk className="@container flex min-w-0 flex-col gap-1">
      <span className="flex min-w-0 flex-wrap items-baseline gap-x-1 text-[13px] leading-4 tabular-nums">
        {d.provisioned > 0 ? (
          <>
            <span className="font-medium">{formatBytes(d.vmUsed)}</span>
            <span className="text-xs text-muted-foreground">
              / {formatBytes(d.provisioned)} ({percentText(d.vmUsed, d.provisioned)})
            </span>
          </>
        ) : (
          <span className="text-xs text-muted-foreground">{t("disk.noVmDisks")}</span>
        )}
        <span className="text-xs text-muted-foreground">· {t("disk.io", { rate: ioText })}</span>
      </span>
      {d.provisioned > 0 ? (
        <Bar row={row} level={meterLevel(row)} size="sm" />
      ) : (
        <div className="h-1.5" />
      )}
      <span
        className="text-xs break-keep text-muted-foreground tabular-nums"
        title={d.backupsShared ? t("disk.backupsShared") : undefined}
      >
        {t("disk.nodeLine", { used: formatBytes(d.used), total: diskTotalText(t, d) })}
        {d.backupsShared && (
          <TriangleAlert
            role="img"
            aria-label={t("disk.backupsShared")}
            className="ml-1 inline size-3 align-[-2px] text-warning"
          />
        )}
      </span>
    </div>
  );
}

/** 휴대폰의 노드 머리: 이름·VM 수와 CPU·메모리의 사용 · 할당 두 줄 */
function NodeHead({ g, range, live }: { g: NodeGroup; range: HomeRange; live: NodeSeries }) {
  const { t } = useTranslation();
  const trend = useHostTrend(g, range, live);
  const now = g.host && hostNow(g.host, trend);
  return (
    <div data-node-head="" className="flex flex-col gap-0.5 border-b pb-1">
      <h3 className="flex flex-wrap items-baseline gap-x-2 text-sm font-medium">
        <NodeName g={g} />
        <span className="text-xs font-normal text-muted-foreground">{countsText(t, g)}</span>
      </h3>
      {g.host && now && (
        <p className="flex flex-col text-xs text-muted-foreground tabular-nums">
          <span>
            {t("home.cpu")}{" "}
            <b className="font-medium text-foreground">
              {now.cpu === null ? "—" : pctText(now.cpu)}
            </b>{" "}
            · <HostAlloc host={g.host} item="cpu" copies={g.copies} />
          </span>
          <span>
            {t("home.memory")}{" "}
            <b className="font-medium text-foreground">
              {now.memUsed === null ? "—" : formatCapacity(now.memUsed)}
            </b>{" "}
            / {formatCapacity(g.host.memoryMib)} ·{" "}
            <HostAlloc host={g.host} item="mem" copies={g.copies} />
          </span>
        </p>
      )}
    </div>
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
  // 표가 칸에 들지 않으면(넓은 화면의 좁은 창 — 표 최소 폭 46rem) 휴대폰처럼 카드로(카드 안 가로 스크롤 대신)
  const holder = useRef<HTMLDivElement>(null);
  const narrow = useNarrow(holder, 46, phone);
  // 업그레이드 중(옛 노드)에는 노드별로 묶을 자료가 없다 — 전체만
  const view: VmUsageView = support === "no" ? "all" : chosenView;
  const top = useVmUsage(sort, TOP_VMS, support === "yes" && view === "all");
  const all = useVmUsage(sort, NODE_LIMIT, support === "yes" && view === "nodes", NODE_WINDOW_MS);
  const usage = view === "nodes" ? all : top;
  const nodes = useList("node");
  const vmList = useList("vm");
  const titleId = useId();
  const legacy = useLegacyRows(support === "no");
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const names = new Map((nodes.data ?? []).map((n) => [n.id, n.name]));
  const nodeName = (id: string) => names.get(id) ?? id.slice(-8);
  const data = support === "no" ? legacy : usage.data;
  const byId = new Map((vmList.data ?? []).map((vm) => [vm.id, vm]));
  // 노드별: 노드 머리 줄은 노드를 말한다(노드별 현황 카드와 같은 자료 — 용량·할당은 `/capacity`, 사용은 노드 지표)
  const nodesView = view === "nodes";
  const capacity = useCapacity(nodesView);
  const live = useNodeLive(nodesView && range === "hour");
  // 옛 서버면 할당을 VM 목록으로 센다 — 모든 VM을 볼 수 있을 때만(노드 카드와 같다)
  const allVms = usePermissions().has("system.read", { type: "object", kind: "vm" });
  const hosts = hostsOf(nodes.data ?? [], capacity.data?.nodes, allVms ? vmList.data : undefined);
  const [chosenNode, setFocus] = useFocusNode();
  const focus = hosts.some((h) => h.id === chosenNode) ? chosenNode : "";
  const grouped =
    nodesView && data
      ? groupByNode(data.vms, vmList.data ?? [], hosts, nodeName).filter(
          (g) => !focus || g.id === focus,
        )
      : [];
  // "노드 없음" 묶음은 몇 초 그대로일 때만 드나든다(`withUnplaced`)
  const unplaced = useDebounced(
    grouped.some((g) => g.id === ""),
    CALM_ADD_MS,
  );
  const groups = focus ? grouped : withUnplaced(grouped, unplaced);
  // 노드마다 보이는 VM 수: 모든 노드면 NODE_TOP_VMS, 한 노드를 고르면 전체 보기만큼
  const perNode = focus ? TOP_VMS : NODE_TOP_VMS;
  // 보이는 줄: 전체 = 상위 8, 노드별 = 노드마다 상위 perNode
  const shown = nodesView ? groups.flatMap((g) => g.vms.slice(0, perNode)) : (data?.vms ?? []);
  const guest = useGuestInfos(shown.flatMap((vm) => byId.get(vm.vm) ?? []));
  const peaks = peaksOf(shown);
  const nameCol = useNameCol((vmList.data ?? []).map((vm) => vm.name));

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
  // 노드 고르기(노드별 보기, 노드가 둘 이상): 적으면 칩, 많으면 목록 상자
  const ALL = "*";
  const nodePicker =
    nodesView &&
    support !== "no" &&
    hosts.length > 1 &&
    // 휴대폰은 고르는 칸(노드 단추 줄이 카드 밖으로 넘쳤다)
    (hosts.length <= NODE_CHIPS && !phone ? (
      <ToggleGroup
        type="single"
        variant="outline"
        size="sm"
        spacing={0}
        value={focus || ALL}
        onValueChange={(v) => v && setFocus(v === ALL ? "" : v)}
        aria-label={t("home.vmNode")}
      >
        <ToggleGroupItem value={ALL} className="px-2.5 text-xs">
          {t("home.allNodes")}
        </ToggleGroupItem>
        {hosts.map((h) => (
          <ToggleGroupItem key={h.id} value={h.id} className="px-2.5 text-xs">
            {h.name}
          </ToggleGroupItem>
        ))}
      </ToggleGroup>
    ) : (
      <NativeSelect
        size="sm"
        aria-label={t("home.vmNode")}
        value={focus || ALL}
        onChange={(e) => setFocus(e.target.value === ALL ? "" : e.target.value)}
      >
        <NativeSelectOption value={ALL}>{t("home.allNodes")}</NativeSelectOption>
        {hosts.map((h) => (
          <NativeSelectOption key={h.id} value={h.id}>
            {h.name}
          </NativeSelectOption>
        ))}
      </NativeSelect>
    ));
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
  // 고른 노드를 바꿔도 다시 센다.
  // 무중단 이중화의 대기 VM: 노드별 보기는 대기 노드 아래, 전체 보기는 활성 VM의 줄 아래
  const copyOf = (vm: VmUsage) => {
    const full = byId.get(vm.vm);
    return full && ftCopyNode(full) ? full : undefined;
  };
  const copies = nodesView
    ? groups.flatMap((g) => g.copies)
    : shown.flatMap((v) => copyOf(v) ?? []);
  const count = shown.length + copies.length + (nodesView ? groups.length : 0);
  const slotKey = nodesView ? `nodes:${focus}` : view;
  const [slots, setSlots] = useState({ key: slotKey, n: 0 });
  if (slots.key !== slotKey) {
    setSlots({ key: slotKey, n: count });
  } else if (count > slots.n) {
    setSlots({ key: slotKey, n: count });
  }

  const more = (g: NodeGroup) => g.vms.length - perNode;
  const moreRow = (g: NodeGroup) =>
    more(g) > 0 && (
      <Link
        to={`/vms?node=${encodeURIComponent(g.id)}`}
        className="text-xs text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
      >
        {t("home.nodeMore", { count: more(g), node: g.name })}
      </Link>
    );
  const rowProps = (vm: VmUsage) => {
    const full = byId.get(vm.vm);
    return {
      vm,
      full,
      range,
      peaks,
      guest,
      disk: full
        ? vmDisks(
            (full.spec.disks ?? []).map((d) => d.volume),
            volumes.data,
            pools.data,
          )
        : undefined,
    };
  };

  const copyProps = (vm: Vm) => ({
    vm,
    active: nodeName(vm.status.node ?? vm.spec.node ?? ""),
    node: nodesView ? undefined : nodeName(ftCopyNode(vm) ?? ""),
    volumes: volumes.data,
    pools: pools.data,
  });

  let body: ReactNode;
  if (!data) {
    body = (
      <p className="text-sm text-muted-foreground">
        {usage.isError ? errorMessage(t, usage.error) : t("common.loading")}
      </p>
    );
  } else if (nodesView ? groups.length === 0 : data.vms.length === 0) {
    body = <p className="text-sm text-muted-foreground">{t("home.noVms")}</p>;
  } else if (phone || narrow) {
    body =
      view === "nodes" ? (
        <div className="flex flex-col gap-3" aria-labelledby={titleId}>
          {groups.map((g) => (
            <section key={g.id} aria-label={g.name || t("home.noNode")}>
              <NodeHead g={g} range={range} live={live.data?.series} />
              <ul>
                {g.vms.slice(0, perNode).map((vm) => (
                  <VmCard key={vm.vm} {...rowProps(vm)} />
                ))}
                {g.copies.map((vm) => (
                  <FtCopyCard key={`copy:${vm.id}`} {...copyProps(vm)} />
                ))}
              </ul>
              {moreRow(g)}
            </section>
          ))}
        </div>
      ) : (
        <ul aria-labelledby={titleId}>
          {data.vms.map((vm) => {
            const copy = copyOf(vm);
            return (
              <Fragment key={vm.vm}>
                <VmCard {...rowProps(vm)} node={vm.node ? nodeName(vm.node) : undefined} />
                {copy && <FtCopyCard {...copyProps(copy)} />}
              </Fragment>
            );
          })}
        </ul>
      );
  } else {
    body = (
      <Table
        aria-labelledby={titleId}
        // 칸 글은 줄을 바꾼다(표 바탕의 `whitespace-nowrap` — 고정 폭 칸에서 옆 칸으로 넘쳤다)
        className="min-w-[46rem] table-fixed [&_td]:whitespace-normal"
      >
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
                {/* 디스크 칸은 실제 사용 / 할당 · I/O */}
                {t("home.useCol", { name: t(item === "io" ? "home.disk" : ITEM_NAME[item]) })}
              </TableHead>
            ))}
          </TableRow>
        </TableHeader>
        <TableBody>
          {view === "nodes"
            ? groups.map((g) => (
                <Fragment key={g.id}>
                  <NodeRow g={g} range={range} live={live.data?.series} />
                  {g.vms.slice(0, perNode).map((vm) => (
                    <VmRow key={vm.vm} {...rowProps(vm)} />
                  ))}
                  {g.copies.map((vm) => (
                    <FtCopyRow key={`copy:${vm.id}`} {...copyProps(vm)} cols={ITEMS.length} />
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
            : data.vms.map((vm) => {
                const copy = copyOf(vm);
                return (
                  <Fragment key={vm.vm}>
                    <VmRow {...rowProps(vm)} node={vm.node ? nodeName(vm.node) : undefined} />
                    {copy && <FtCopyRow {...copyProps(copy)} cols={ITEMS.length} />}
                  </Fragment>
                );
              })}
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
                    count: perNode,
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
        {nodePicker}
        {/* 휴대폰은 정렬 넷이 제목 옆에 들지 않아 제목이 꺾였다 — 본문 위 줄로 */}
        {support !== "no" && phone && <div className="min-w-0 overflow-x-auto">{sortPicker}</div>}
        {summary}
      </div>
      <div ref={holder} className="min-w-0 overflow-x-auto">
        {body}
      </div>
      {left.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("metrics.leftOut", { nodes: left.join(", ") })}
        </p>
      )}
    </WidgetCard>
  );
}
