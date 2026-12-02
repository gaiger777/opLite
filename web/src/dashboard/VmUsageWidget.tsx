// VM별 사용량(계획 80-5, 설계 §3): 상위 8 VM의 할당(vCPU·메모리·디스크 — 고정 열)과 사용(CPU·메모리·디스크 I/O·네트워크 —
// 미니 차트 열). 정렬 CPU·메모리·디스크 I/O·네트워크 전환, "모두 보기"는 VM 목록을 같은 정렬로 연다(네트워크는 목록에 사용 열이
// 없어 그냥 목록). 표는 열 폭이 고정(`table-fixed`)이고 이름만 남은 폭을 쓰며 길면 말줄임이다 — VM 수·이름 길이로 흔들리지 않게. 자료는 `GET /metrics/vms`(80-4)이고
// 접속한 노드가 기능을 알리지 않으면(업그레이드 중) 지난 상위 VM 표(클러스터 지표의 범위 평균)로 대신한다. 휴대폰은 카드.
import { cn } from "cn";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { useClusterHistory } from "@/charts/metrics";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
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
import { NetText } from "@/dashboard/NetText";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, formatMib } from "@/lib/format";
import { vcpus } from "@/vms/VmListPage";
import { PHASE_TONE } from "@/vms/VmPhaseBadge";
import { ChevronRight } from "lucide-react";

/** 이름 앞 상태 점(글은 화면 읽기 — 돌지 않으면 사용 칸에 칩) */
const DOT: Record<StatusTone, string> = {
  success: "bg-success",
  warning: "bg-warning",
  danger: "bg-danger",
  info: "bg-info",
  neutral: "bg-muted-foreground",
};

/** 홈에 보이는 VM 수 */
export const TOP_VMS = 8;
const SORTS: VmSort[] = ["cpu", "memory", "disk_io", "network"];
/** "모두 보기"가 여는 VM 목록의 사용 열(큰 값부터) */
const LIST_SORT: Record<VmSort, string> = {
  cpu: "-use_cpu",
  memory: "-use_mem",
  disk_io: "-use_io",
  network: "-use_net",
};

/** VM 한 줄의 사용: 1시간이면 사용 목록의 점, 아니면 VM 기록 */
function useTrend(vm: VmUsage, range: HomeRange): Trend | undefined {
  const history = useVmTrendHistory(vm.name, range, vm.usage === "ok");
  if (vm.usage !== "ok") return undefined;
  return range === "hour" ? vmTrend(vm.samples) : history.data;
}

/** 사용 값 셋(차트 + 현재 값). 쓸 수 없으면 까닭 */
function useCells(vm: VmUsage, range: HomeRange) {
  const { t } = useTranslation();
  const trend = useTrend(vm, range);
  const items = [
    { id: "cpu", name: t("home.cpu"), values: trend?.cpu, max: 100, f: pctText },
    { id: "mem", name: t("home.memory"), values: trend?.mem, max: vm.alloc.memory_mib, f: memText },
    { id: "io", name: t("home.diskIo"), values: trend?.io, max: undefined, f: rateText },
    { id: "net", name: t("home.network"), values: trend?.net, max: undefined, f: rateText },
  ] as const;
  const rx = lastValue(trend?.rx ?? []);
  const tx = lastValue(trend?.tx ?? []);
  return items.map((i) => {
    const now = lastValue(i.values ?? []);
    const text =
      now === null
        ? "—"
        : i.id === "net"
          ? t("home.netNow", { rx: rateText(rx ?? 0), tx: rateText(tx ?? 0) })
          : i.f(now);
    // 네트워크는 받기·보내기(차트는 둘의 합) — 표는 두 줄, 휴대폰 카드는 한 줄
    const shown = i.id === "net" ? <NetText rx={rx} tx={tx} stacked /> : text;
    const line = i.id === "net" ? <NetText rx={rx} tx={tx} /> : text;
    const chart =
      vm.usage === "ok" ? (
        <Sparkline
          values={i.values ?? []}
          times={trend?.t}
          resource={i.id}
          max={i.max}
          format={i.f}
          className="w-10 shrink-0"
          label={t("home.sparkOf", {
            vm: vm.name,
            name: i.name,
            range: t(`home.range.${range}`),
            value: text,
          })}
        />
      ) : null;
    return { ...i, text, shown, line, chart };
  });
}

function UsageReason({ vm }: { vm: VmUsage }) {
  const { t } = useTranslation();
  // 꺼진 VM은 "—"만(상태 칩이 이미 말한다), 그 밖은 까닭
  if (vm.usage === "ok" || vm.usage === "stopped") {
    return <span className="text-muted-foreground">—</span>;
  }
  return <span className="text-xs text-muted-foreground">{t(`home.usage.${vm.usage}`)}</span>;
}

function VmRow({ vm, node, range }: { vm: VmUsage; node?: string; range: HomeRange }) {
  const { t } = useTranslation();
  const cells = useCells(vm, range);
  return (
    <TableRow className="h-12">
      <TableCell>
        <span className="flex min-w-0 items-center gap-1.5">
          <span
            aria-hidden
            className={cn("size-2 shrink-0 rounded-full", DOT[PHASE_TONE[vm.phase]])}
          />
          <Link
            to={`/vms/${encodeURIComponent(vm.name)}?tab=metrics`}
            title={vm.name}
            className="truncate font-medium underline-offset-4 hover:underline"
          >
            {vm.name}
          </Link>
        </span>
        <span className="block truncate pl-3.5 text-xs text-muted-foreground">
          <span className="sr-only">{t(`vms.phase.${vm.phase}`)} · </span>
          {node ?? "—"}
        </span>
      </TableCell>
      <TableCell className="text-right tabular-nums">{vm.alloc.vcpus}</TableCell>
      <TableCell className="text-right tabular-nums">{formatMib(vm.alloc.memory_mib)}</TableCell>
      <TableCell className="border-r text-right tabular-nums">
        {formatBytes(vm.alloc.disk_bytes)}
      </TableCell>
      {cells.map((c, i) => (
        <TableCell key={c.id} className="px-1.5">
          {vm.usage === "ok" ? (
            <span className="flex items-center gap-1.5">
              {c.chart}
              <span
                data-value
                className="w-[4.25rem] shrink-0 truncate text-right text-[13px] font-medium tabular-nums"
              >
                {c.shown}
              </span>
            </span>
          ) : i === 0 ? (
            // 표에는 상태 열이 없다(이름 앞 점) — 돌지 않는 VM은 첫 사용 칸에 상태 칩
            vm.usage === "stopped" ? (
              <StatusChip tone={PHASE_TONE[vm.phase]}>{t(`vms.phase.${vm.phase}`)}</StatusChip>
            ) : (
              <UsageReason vm={vm} />
            )
          ) : (
            <span className="text-muted-foreground">—</span>
          )}
        </TableCell>
      ))}
    </TableRow>
  );
}

function VmCard({ vm, node, range }: { vm: VmUsage; node?: string; range: HomeRange }) {
  const { t } = useTranslation();
  const cells = useCells(vm, range);
  return (
    <li className="flex flex-col gap-2 border-t py-3 first:border-t-0">
      <div className="flex flex-wrap items-baseline gap-x-2">
        <Link
          to={`/vms/${encodeURIComponent(vm.name)}?tab=metrics`}
          className="font-medium underline-offset-4 hover:underline"
        >
          {vm.name}
        </Link>
        <span className="text-xs text-muted-foreground">{node}</span>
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
          {cells.map((c) => (
            <div key={c.id} className="flex min-w-0 flex-col gap-0.5">
              {c.chart && <div className="[&>div]:w-full">{c.chart}</div>}
              <span className="truncate text-xs tabular-nums">
                {c.name} {c.line}
              </span>
            </div>
          ))}
        </div>
      ) : (
        <span className="text-xs">
          <StatusChip tone={PHASE_TONE[vm.phase]}>{t(`vms.phase.${vm.phase}`)}</StatusChip>{" "}
          <UsageReason vm={vm} />
        </span>
      )}
    </li>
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

export function VmUsageWidget({ phone, clusterRead }: { phone: boolean; clusterRead: boolean }) {
  const { t } = useTranslation();
  const [range, setRange] = useChartRange("vms");
  const support = useVmUsageSupport(clusterRead);
  const [sort, setSort] = useState<VmSort>("cpu");
  const usage = useVmUsage(sort, TOP_VMS, support === "yes");
  const nodes = useList("node");
  const titleId = useId();
  const legacy = useLegacyRows(support === "no");
  const names = new Map((nodes.data ?? []).map((n) => [n.id, n.name]));
  const data = support === "no" ? legacy : usage.data;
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
  const all = (
    <Link
      to={`/vms?sort=${LIST_SORT[sort]}`}
      className="inline-flex items-center gap-0.5 text-sm whitespace-nowrap underline-offset-4 hover:underline"
    >
      {t("home.viewAll")}
      <ChevronRight aria-hidden className="size-3.5" />
    </Link>
  );
  // 줄 자리를 지킨다(계획 85 — 실시간으로 VM이 상위 목록에서 빠질 때 카드 높이와 그 아래가 움직이지 않게): 이 화면에서 본
  // 가장 많은 줄 수만큼 빈 줄을 남긴다. 휴대폰 카드는 높이가 저마다라 그대로 둔다.
  const count = data?.vms.length ?? 0;
  const [slots, setSlots] = useState(0);
  if (count > slots) {
    setSlots(count);
  }
  let body: React.ReactNode;
  if (!data) {
    body = (
      <p className="text-sm text-muted-foreground">
        {usage.isError ? errorMessage(t, usage.error) : t("common.loading")}
      </p>
    );
  } else if (data.vms.length === 0) {
    body = <p className="text-sm text-muted-foreground">{t("home.noVms")}</p>;
  } else if (phone) {
    body = (
      <ul aria-labelledby={titleId}>
        {data.vms.map((vm) => (
          <VmCard
            key={vm.vm}
            vm={vm}
            node={vm.node ? names.get(vm.node) : undefined}
            range={range}
          />
        ))}
      </ul>
    );
  } else {
    body = (
      <Table aria-labelledby={titleId} className="min-w-[48rem] table-fixed">
        {/* 열 폭 고정: 이름만 남은 폭(말줄임). 사용 칸 = 차트 2.5rem + 값 4.25rem(9자) */}
        <colgroup>
          <col />
          <col className="w-11" />
          <col className="w-16" />
          <col className="w-[4.25rem]" />
          {SORTS.map((s) => (
            <col key={s} className="w-32" />
          ))}
        </colgroup>
        <TableHeader>
          <TableRow className="border-b-0 hover:bg-transparent">
            <td className="bg-surface-1" />
            <TableHead colSpan={3} className="h-6 border-r text-right text-[11px]">
              <span className="border-b-2 border-alloc pb-0.5">{t("home.groupAlloc")}</span>
            </TableHead>
            <TableHead colSpan={4} className="h-6 text-[11px]">
              <span className="border-b-2 border-chart-cpu pb-0.5">{t("home.groupUse")}</span>
            </TableHead>
          </TableRow>
          <TableRow>
            <TableHead>{t("common.name")}</TableHead>
            <TableHead className="text-right">
              <span className="sr-only">{t("home.groupAlloc")} </span>vCPU
            </TableHead>
            <TableHead className="text-right">
              <span className="sr-only">{t("home.groupAlloc")} </span>
              {t("home.memory")}
            </TableHead>
            <TableHead className="border-r text-right">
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
            <TableHead>
              <span className="sr-only">{t("home.groupUse")} </span>
              {t("home.network")}
            </TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {data.vms.map((vm) => (
            <VmRow
              key={vm.vm}
              vm={vm}
              node={vm.node ? names.get(vm.node) : undefined}
              range={range}
            />
          ))}
          {Array.from({ length: slots - count }, (_, i) => (
            <TableRow key={`slot-${i}`} aria-hidden data-slot="vm-usage-slot" className="h-12">
              <TableCell colSpan={7} />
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
          {all}
        </div>
      }
    >
      <p className="-mt-2 flex flex-wrap items-center gap-x-1.5 text-xs text-muted-foreground">
        {support === "no" ? (
          t("home.vmUsageUpgrading")
        ) : (
          <>
            <span>{t("home.vmUsageSub", { sort: t(`home.sortBy.${sort}`), count: TOP_VMS })}</span>
            <span aria-hidden>·</span>
            <RefreshNote secs={refreshSecs(range)} />
            {/* 할당 = 그 VM에 준 vCPU·메모리·디스크 크기(꺼져 있어도) */}
            <AllocHelp />
          </>
        )}
      </p>
      {/* 휴대폰은 정렬 넷이 제목 옆에 들지 않아 제목이 꺾였다 — 본문 위 한 줄로 */}
      {support !== "no" && phone && <div className="min-w-0 overflow-x-auto">{sortPicker}</div>}
      <div className="min-w-0 overflow-x-auto">{body}</div>
      {left.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("metrics.leftOut", { nodes: left.join(", ") })}
        </p>
      )}
    </WidgetCard>
  );
}
