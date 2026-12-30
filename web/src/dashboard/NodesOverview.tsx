// 노드별 현황(계획 80-5, 설계 §3 — 계획 75 운영자 대시보드를 옮김): 홈이 늦게 읽는 칸이다. 노드마다 CPU·메모리·디스크의
// 할당(고정 막대·숫자 — `UsageMeter` 한 줄)과 사용(실시간 스파크라인·현재 값), 네트워크(받기·보내기 — 할당 없음)를 카드로,
// 13개 이상이면 기본이 노드 표(노드 한 줄 — 자원 칸마다 사용 스파크라인 위·할당 고정 막대 아래, 리뷰 1 심각 3)다. 카드 격자는 폭에 맞춘
// 열(최소 폭, 노드가 적으면 남은 폭을 나눠 채움)이고, 카드·표 모두 `SHOW_FIRST`개를 넘으면 살필 노드(오프라인·문제)부터 그만큼만
// 보이고 "모두 보기"로 편다 — 노드 수가 늘어도 홈의 모양이 흔들리지 않게. 맵은 같은 자리의 인프라 맵(2.5D). "물리 장애 n" 배지·자세히 판 팝업(사용자 요청 — 넓은 화면은
// 가운데 대화상자, 휴대폰은 아래 서랍)은 그대로다: 카드·표·맵에서 노드를 고르거나 "클러스터 정보"를 누르면 열리고 닫으면 고름도
// 풀린다. 섞인 판(409)이면 홈이 이 칸을 읽지 않는다(`DashboardPage`).
import { useQuery } from "@tanstack/react-query";
import { cn } from "cn";
import { ChevronDown, Info, TriangleAlert } from "lucide-react";
import { useId, useRef, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Node, Vm } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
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
import { ChartRange, RefreshNote } from "@/dashboard/ChartRange";
import { usage } from "@/dashboard/CapacityWidget";
import { DetailPanel } from "@/dashboard/DetailPanel";
import { HomeMap } from "@/dashboard/HomeMap";
import { MemoryInstalled } from "@/dashboard/MemoryInstalled";
import { NetText } from "@/dashboard/NetText";
import { pickFault } from "@/dashboard/pick";
import { AllocValue, LimitValue } from "@/dashboard/MeterFacts";
import { cpuLimitSub, memoryLimitSub } from "@/dashboard/texts";
import { AllocHelp, definedOf, fillText } from "@/dashboard/ResourcesWidget";
import { focusOf, type MapSelection } from "@/dashboard/selection";
import { Sparkline, TimeAxis } from "@/dashboard/Sparkline";
import {
  type HomeRange,
  lastValue,
  nodeTrend,
  rateText,
  refreshSecs,
  type Trend,
  useChartRange,
  useNodeLive,
  useNodeTrendHistory,
} from "@/dashboard/usage";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { HardwareChip } from "@/hardware/HardwareChip";
import { hardwareOf, isHardwareBad } from "@/hardware/model";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, formatCapacity } from "@/lib/format";
import { useNarrow } from "@/dashboard/useNarrow";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { type Capacity, useCapacity, usePhysicalTopology } from "@/physical/api";
import { BackupsShared } from "@/physical/BackupsShared";
import { type CapacityRow, capacityRows } from "@/physical/capacity";
import { diskTotalText, otherUsed } from "@/physical/disks";
import { faultList } from "@/physical/chain";
import { stateHint } from "@/stateHints/stateHint";

/** 이만큼 노드가 있으면 기본 보기가 표다(설계 §3). */
export const TABLE_FROM = 13;
/** 카드·표가 처음 보이는 노드 수(넘으면 "모두 보기") — 카드는 키가 커서 적게 */
export const SHOW_FIRST = { cards: 6, table: 12 } as const;

const DOT = { success: "bg-success", warning: "bg-warning", danger: "bg-danger" } as const;

type View = "cards" | "table" | "map";
const VIEWS: View[] = ["cards", "table", "map"];

const pctText = (v: number) => `${Math.round(v)} %`;
/** 끝 값 글(없으면 "—") */
const nowOf = (values: readonly (number | null)[] | undefined, format: (v: number) => string) => {
  const v = lastValue(values ?? []);
  return v === null ? "—" : format(v);
};

/** 접힌 목록의 차례: 오프라인 → 문제 있음 → 나머지(그 안은 이름 차례 그대로) */
const attention = (row: CapacityRow) => (!row.online ? 0 : row.problems.length > 0 ? 1 : 2);

/** 노드 한 줄의 사용: 1시간이면 실시간 점, 아니면 그 노드의 기록 */
function useTrend(
  row: CapacityRow,
  range: HomeRange,
  live: Record<string, Parameters<typeof nodeTrend>[0]> | undefined,
): Trend | undefined {
  const history = useNodeTrendHistory(row.node, range);
  if (range === "hour") {
    const samples = live?.[row.id];
    return samples ? nodeTrend(samples) : undefined;
  }
  return history.data;
}

/**
 * 자원 한 구획(노드 카드): 윗줄은 이름 · 지금 값(실시간) · 오른쪽에 고정 값들(할당 — 숫자), 아랫줄은 세로 눈금이 있는 사용
 * 차트다. 가로 눈금(시각)은 카드 맨 아래 한 줄이 네 차트에 함께 쓰인다(`TimeAxis`).
 */
function ResourceLine({
  name,
  resource,
  values,
  times,
  max,
  format,
  facts,
  dim,
  range,
}: {
  name: string;
  resource: "cpu" | "mem" | "io" | "net";
  values: readonly (number | null)[];
  times?: readonly number[];
  max?: number;
  format: (v: number) => string;
  /** 고정 값 글("할당 2 / 4 vCPU") — 막대가 아니라 숫자 */
  facts: React.ReactNode;
  dim: boolean;
  range: HomeRange;
}) {
  const { t } = useTranslation();
  const now = lastValue(values);
  const nowText = now === null ? "—" : format(now);
  return (
    <div
      data-resource-line={resource}
      className="flex flex-col gap-1 border-t border-border/60 py-2 first:border-t-0"
    >
      <div className="flex min-w-0 flex-wrap items-baseline gap-x-2 gap-y-0.5">
        <span className="w-[3.25rem] shrink-0 text-xs text-muted-foreground">{name}</span>
        <span className="w-[4.75rem] shrink-0 text-sm font-semibold tabular-nums">{nowText}</span>
        <span
          data-facts
          className="ml-auto flex min-w-0 items-center gap-1 text-xs text-muted-foreground tabular-nums"
        >
          {facts}
        </span>
      </div>
      <Sparkline
        axis
        points={120}
        values={values}
        times={times}
        resource={resource}
        max={max}
        format={format}
        dim={dim}
        label={t("home.spark", { name, range: t(`home.range.${range}`), value: nowText })}
      />
    </div>
  );
}

/** "이름 값" 한 쌍(고정 값 글): 이름은 옅게, 값은 또렷하게 */
function Kv({ k, children }: { k: string; children: React.ReactNode }) {
  return (
    <span className="flex min-w-0 flex-wrap items-baseline justify-end gap-x-1">
      <span className="whitespace-nowrap">{k}</span>
      <span className="flex min-w-0 flex-wrap items-baseline justify-end gap-x-1 font-medium text-foreground">
        {children}
      </span>
    </span>
  );
}

/**
 * 노드의 고정 값들(카드·표가 함께 쓴다). 할당은 그 노드에 속한 **모든 VM**(꺼진 것도 — `vcpus_defined`·`defined_mib`, 옛 노드면
 * VM 목록으로 센다)이고 디스크 할당은 그 노드 로컬 풀에 만든 디스크 크기의 합이다.
 */
function useNodeFacts(row: CapacityRow, capacity: Capacity | undefined, vms: Vm[]) {
  const { t } = useTranslation();
  const cap = capacity?.nodes.find((n) => n.id === row.id);
  // 옛 서버(새 칸 없음)면 VM 목록으로 센다 — 이 사용자가 모든 VM을 볼 수 없으면 모자란 수라 보이지 않는다("—")
  const allVms = usePermissions().has("system.read", { type: "object", kind: "vm" });
  const listed = allVms ? definedOf(vms, row.id) : undefined;
  const vcpu = cap?.cpu.vcpus_defined ?? listed?.vcpus;
  const threads = cap?.cpu.threads ?? row.cpu.total;
  const mem = cap?.memory.defined_mib ?? listed?.memoryMib;
  const partial = <span title={t("home.allocPartial")}>—</span>;
  // 오버커밋 한도(계획 86): 할당 = 켜기로 된 VM ÷ 할당 가능, 옅은 "물리 8 × 4배"(덮어쓴 노드는 "이 노드 8배"), 넘으면 "초과".
  // 만든 VM 전체(꺼진 것까지)는 할당 가능을 넘을 때만 한 줄 더 — 아니면 올리면 보인다.
  const lim = row.limits;
  if (lim) {
    // 이미 넘었으면("초과") 덧붙이지 않는다
    const definedHint = (
      defined: number | undefined,
      limit: number,
      text: string,
      over: boolean,
    ) =>
      !over && defined !== undefined && defined > limit ? (
        <span data-hint className="whitespace-nowrap" title={t("home.oc.allOnHint")}>
          · {t("home.oc.definedOver", { value: text })}
        </span>
      ) : null;
    const cpuDefined = lim.vcpus_defined;
    const memDefined = lim.memory_defined_mib;
    return {
      cpu: (
        <span
          className="flex min-w-0 flex-wrap items-baseline justify-end gap-x-1.5"
          title={
            cpuDefined !== undefined
              ? `${t("home.oc.defined")} ${t("home.oc.vcpus", { count: cpuDefined })}`
              : undefined
          }
        >
          <Kv k={t("meter.allocated")}>
            <LimitValue
              text={t("home.cpuAllocShort", {
                vcpus: lim.vcpus_committed,
                threads: lim.vcpus_allocatable,
              })}
              value={lim.vcpus_committed}
              total={lim.vcpus_allocatable}
              over={lim.over_cpu}
              sub={cpuLimitSub(t, lim)}
            />
          </Kv>
          {definedHint(
            cpuDefined,
            lim.vcpus_allocatable,
            t("home.oc.vcpus", { count: cpuDefined ?? 0 }),
            lim.over_cpu,
          )}
        </span>
      ),
      memory: (
        <span
          className="flex min-w-0 flex-wrap items-baseline justify-end gap-x-1.5"
          title={
            memDefined !== undefined
              ? `${t("home.oc.defined")} ${formatCapacity(memDefined)}`
              : undefined
          }
        >
          <Kv k={t("meter.allocated")}>
            <LimitValue
              text={`${formatCapacity(lim.memory_committed_mib)} / ${formatCapacity(lim.memory_allocatable_mib)}`}
              value={lim.memory_committed_mib}
              total={lim.memory_allocatable_mib}
              over={lim.over_memory}
              sub={memoryLimitSub(t, lim)}
            />
          </Kv>
          {definedHint(
            memDefined,
            lim.memory_allocatable_mib,
            formatCapacity(memDefined ?? 0),
            lim.over_memory,
          )}
        </span>
      ),
      storage: storageFacts(t, row),
    };
  }
  return {
    cpu: (
      <Kv k={t("meter.allocated")}>
        {vcpu === undefined ? (
          partial
        ) : (
          <AllocValue
            text={t("home.cpuAllocShort", { vcpus: vcpu, threads })}
            value={vcpu}
            total={threads}
          />
        )}
      </Kv>
    ),
    memory: (
      <Kv k={t("meter.allocated")}>
        {mem === undefined ? (
          partial
        ) : (
          <AllocValue
            text={`${formatCapacity(mem)} / ${formatCapacity(row.memory.total)}`}
            value={mem}
            total={row.memory.total}
          />
        )}
      </Kv>
    ),
    storage: storageFacts(t, row),
  };
}

/**
 * 스토리지(디스크마다 한 번 — 한 파일시스템의 풀 여럿은 하나로): 전체(디스크·풀 수) · 할당(만든 디스크 크기 합) · 사용을
 * VM 디스크 실제 사용과 그 외(운영체제·이미지·백업)로. 옛 서버면 사용 하나. 로컬 풀이 없으면 그렇다고
 */
function storageFacts(t: TFunction, row: CapacityRow) {
  const st = row.storage;
  return st.total <= 0 && !st.allocated ? (
    <span>{t("physical.bar.noStorage")}</span>
  ) : (
    <span className="flex min-w-0 flex-col items-end gap-0.5">
      <span
        className="flex min-w-0 flex-wrap justify-end gap-x-2"
        title={
          st.allocated
            ? t("home.usedOfAllocLine", {
                pct: fillText(t, row.disk.vmUsed ?? st.used ?? 0, st.allocated),
              })
            : undefined
        }
      >
        <Kv k={t("home.capacityTotal")}>{diskTotalText(t, row.disk)}</Kv>
        <Kv k={t("meter.allocated")}>
          <AllocValue
            text={formatBytes(st.allocated ?? 0)}
            value={st.allocated ?? 0}
            total={st.total}
          />
        </Kv>
        {row.disk.vmUsed === undefined ? (
          <Kv k={t("meter.used")}>{st.used === undefined ? "—" : formatBytes(st.used)}</Kv>
        ) : (
          <>
            <span title={t("disk.vmUsed")}>
              <Kv k={t("disk.vmShort")}>{formatBytes(row.disk.vmUsed)}</Kv>
            </span>
            <span title={t("disk.otherUsed")}>
              <Kv k={t("disk.otherShort")}>{formatBytes(otherUsed(row.disk) ?? 0)}</Kv>
            </span>
          </>
        )}
      </span>
      {row.disk.backupsShared && <BackupsShared className="text-right" />}
    </span>
  );
}

function NodeCard({
  row,
  node,
  leader,
  vms,
  capacity,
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
  capacity?: Capacity;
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
  const facts = useNodeFacts(row, capacity, vms);
  const rx = lastValue(trend?.rx ?? []);
  const tx = lastValue(trend?.tx ?? []);
  return (
    <Card
      role="group"
      aria-label={row.node}
      aria-current={current ? "true" : undefined}
      className="gap-0 px-4 py-3 aria-[current]:border-brand"
    >
      {/* 칩이 많으면 다음 줄로 — 노드 이름은 적어도 몇 글자 보이게(계획 82 리뷰) */}
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 pb-1">
        <span aria-hidden className={cn("size-2 shrink-0 rounded-full", DOT[tone])} />
        <button
          type="button"
          className="min-w-20 truncate text-left text-sm font-semibold underline-offset-4 hover:underline"
          title={row.node}
          onClick={onOpen}
        >
          {row.node}
        </button>
        {leader && <StatusChip tone="info">{t("dashboard.leader")}</StatusChip>}
        {!compact && <HardwareChip hw={node && hardwareOf(node)} />}
        <span className="ml-auto flex flex-wrap items-center justify-end gap-1.5">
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
      {/* 휴대폰의 한 줄 머리에는 자리가 없어 하드웨어 칩은 그 아래 줄에(계획 82) */}
      {compact && node && isHardwareBad(hardwareOf(node)) && (
        <div className="pb-1 pl-4">
          <HardwareChip hw={hardwareOf(node)} />
        </div>
      )}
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
            facts={facts.cpu}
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
            facts={
              <>
                {facts.memory}
                <MemoryInstalled node={node} name={row.node} />
              </>
            }
          />
          <ResourceLine
            name={t("home.diskIo")}
            resource="io"
            values={trend?.io ?? []}
            times={trend?.t}
            format={rateText}
            dim={dim}
            range={range}
            facts={facts.storage}
          />
          <ResourceLine
            name={t("home.network")}
            resource="net"
            values={trend?.net ?? []}
            times={trend?.t}
            format={rateText}
            dim={dim}
            range={range}
            facts={<NetText rx={rx} tx={tx} className="truncate" />}
          />
          {/* 네 차트가 함께 쓰는 가로 눈금(시각) */}
          <TimeAxis from={trend?.t[0]} to={trend?.t.at(-1)} range={range} />
        </div>
      )}
    </Card>
  );
}

/** 노드 상태 칩(카드·표가 같이 쓴다): 오프라인 · 유지보수 · 주의 */
function NodeStateChip({ row, maintenance }: { row: CapacityRow; maintenance: boolean }) {
  const { t } = useTranslation();
  if (!row.online)
    return (
      <StatusChip tone="danger" hint={stateHint("node.offline")}>
        {t("physical.table.offline")}
      </StatusChip>
    );
  if (maintenance)
    return (
      <StatusChip tone="warning" hint={stateHint("node.maintenance")}>
        {t("dashboard.maintenance")}
      </StatusChip>
    );
  if (row.problems.length > 0) {
    // 무엇이 문제인지 말한다(점검 §3.10 — "주의"만으로는 무엇인지 모른다): 첫 문제 + 나머지 수, 모두는 풍선 글
    const label = (p: CapacityRow["problems"][number]) => {
      const key = COUNT[p];
      return t(`physical.problem.${p}`, { count: key ? (row[key] as number) : 0 });
    };
    const rest = row.problems.length - 1;
    return (
      <StatusChip
        tone="warning"
        hint={row.problems.map((p) => (
          <span key={p} className="block">
            {label(p)}: {stateHint(`node.${p}`)}
          </span>
        ))}
      >
        {label(row.problems[0]!)}
        {rest > 0 && ` +${rest}`}
      </StatusChip>
    );
  }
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
    <StatusChip tone="neutral" hint={!pending && stateHint("node.linkUnknown")}>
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
            hint={stateHint(`node.${p}`)}
          >
            {t(`physical.problem.${p}`, { count: key ? (row[key] as number) : 0 })}
          </StatusChip>
        );
      })}
      {unknown}
    </span>
  );
}

/**
 * 자원 칸 하나(노드 표): 위는 사용(실시간 스파크라인 + 현재 값 — 올리면 그 시각·값), 아래는 고정 값(할당 — 숫자). 할당과
 * 사용을 따로 열로 두면 열이 일곱이 되어 홈 왼쪽 열 폭(1440 화면 ≈ 50rem)에 들지 않았다.
 */
function ResourceCell({
  name,
  resource,
  values,
  times,
  max,
  format,
  dim,
  range,
  alloc,
}: {
  name: string;
  resource: "cpu" | "mem" | "io" | "net";
  values: readonly (number | null)[];
  times?: readonly number[];
  max?: number;
  format: (v: number) => string;
  dim: boolean;
  range: HomeRange;
  alloc: React.ReactNode;
}) {
  const { t } = useTranslation();
  const now = lastValue(values);
  const text = now === null ? "—" : format(now);
  return (
    <div className="flex min-w-0 flex-col gap-1">
      {/* 좁은 칸은 지금 값이 차트 아래 줄로(칸 밖으로 밀리지 않게) */}
      <span className="flex min-w-0 flex-wrap items-center justify-end gap-x-1.5 gap-y-0.5">
        <Sparkline
          values={values}
          times={times}
          resource={resource}
          max={max}
          format={format}
          dim={dim}
          className="min-w-8 flex-1"
          label={t("home.spark", { name, range: t(`home.range.${range}`), value: text })}
        />
        <span className="w-[4.25rem] shrink-0 text-right text-[13px] font-medium tabular-nums">
          {text}
        </span>
      </span>
      {/* 좁은 칸은 할당 글을 다음 줄로(한 줄로 밀면 옆 칸 위로 넘쳤다) */}
      <span className="flex min-w-0 flex-wrap items-center justify-end gap-x-1 text-right text-xs text-muted-foreground tabular-nums">
        {alloc}
      </span>
    </div>
  );
}

/** 노드 표의 한 줄(설계 §3, 리뷰 1 심각 3): 이름·문제 · VM 수 · 자원 넷(사용 스파크라인 위, 할당 막대 아래) */
function NodeRow({
  row,
  node,
  leader,
  vms,
  capacity,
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
  capacity?: Capacity;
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
  const facts = useNodeFacts(row, capacity, vms);
  const rx = lastValue(trend?.rx ?? []);
  const tx = lastValue(trend?.tx ?? []);
  return (
    <TableRow aria-current={current ? "true" : undefined} className="aria-[current]:bg-muted/60">
      <TableCell className="py-2 whitespace-normal">
        {/* 칩이 많으면 다음 줄로(이름을 지우고 옆 칸으로 넘치지 않게) */}
        <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
          <span aria-hidden className={cn("size-2 shrink-0 rounded-full", DOT[tone])} />
          <button
            type="button"
            className="max-w-[calc(100%-1rem)] truncate font-medium underline-offset-4 hover:underline"
            title={row.node}
            onClick={onOpen}
          >
            {row.node}
          </button>
          {leader && <StatusChip tone="info">{t("dashboard.leader")}</StatusChip>}
          {maintenance && (
            <StatusChip tone="warning" hint={stateHint("node.maintenance")}>
              {t("dashboard.maintenance")}
            </StatusChip>
          )}
          <HardwareChip hw={node && hardwareOf(node)} />
        </span>
        <span className="mt-1 block pl-4">
          <Problems row={row} pending={pending} />
        </span>
      </TableCell>
      <TableCell className="text-right tabular-nums">{count ?? "—"}</TableCell>
      <TableCell>
        <ResourceCell
          name={t("physical.table.cpu")}
          resource="cpu"
          values={trend?.cpu ?? []}
          times={trend?.t}
          max={100}
          format={pctText}
          dim={dim}
          range={range}
          alloc={facts.cpu}
        />
      </TableCell>
      <TableCell>
        <ResourceCell
          name={t("physical.table.memory")}
          resource="mem"
          values={trend?.mem ?? []}
          times={trend?.t}
          max={100}
          format={pctText}
          dim={dim}
          range={range}
          alloc={
            <>
              {facts.memory}
              <MemoryInstalled node={node} name={row.node} />
            </>
          }
        />
      </TableCell>
      <TableCell>
        <ResourceCell
          name={t("home.diskIo")}
          resource="io"
          values={trend?.io ?? []}
          times={trend?.t}
          format={rateText}
          dim={dim}
          range={range}
          alloc={facts.storage}
        />
      </TableCell>
      <TableCell>
        <ResourceCell
          name={t("home.network")}
          resource="net"
          values={trend?.net ?? []}
          times={trend?.t}
          format={rateText}
          dim={dim}
          range={range}
          alloc={<NetText rx={rx} tx={tx} />}
        />
      </TableCell>
    </TableRow>
  );
}

/**
 * 노드 표(13개 이상이면 기본 — 설계 §3): 노드 한 줄, 사용은 자원별 색의 스파크라인과 지금 값, 할당은 그 아래 숫자(고정 값은
 * 막대로 그리지 않는다 — 대시보드 2차). 넓은 용량 표(문제 거르기·정렬)는 노드 화면에 있다.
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
  capacity?: Capacity;
  range: HomeRange;
  live: Record<string, Parameters<typeof nodeTrend>[0]> | undefined;
  current?: string;
  onOpen(id: string): void;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <div className="min-w-0 overflow-x-auto rounded-[10px] border bg-card">
        <Table
          aria-label={t("physical.table.title")}
          // 칸 글은 줄을 바꾼다(표 바탕의 `whitespace-nowrap` — 고정 폭 칸에서 옆 칸으로 넘쳤다)
          // 최소 폭 없음 — 좁으면 칸 글이 접힌다(1040 아래에서 표 안 가로 스크롤이 생겼다)
          className="table-fixed [&_td]:whitespace-normal"
        >
          {/* 열 폭 고정: 노드 이름 칸 · VM 수 · 자원 넷(같은 폭) */}
          <colgroup>
            <col className="w-[11rem]" />
            <col className="w-10" />
            {["cpu", "mem", "io", "net"].map((r) => (
              <col key={r} />
            ))}
          </colgroup>
          <TableHeader>
            <TableRow>
              <TableHead>{t("common.node")}</TableHead>
              <TableHead className="text-right">VM</TableHead>
              <TableHead>{t("home.cpu")}</TableHead>
              <TableHead>{t("home.memory")}</TableHead>
              <TableHead>{t("home.diskIo")}</TableHead>
              <TableHead>{t("home.network")}</TableHead>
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
                capacity={rest.capacity}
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

export function NodesOverview({ phone }: { phone: boolean }) {
  const { t } = useTranslation();
  const [range, setRange] = useChartRange("nodes");
  const { user } = usePrincipal();
  const titleId = useId();
  const capacity = useCapacity();
  const physical = usePhysicalTopology();
  const nodes = useList("node");
  const vms = useList("vm");
  const live = useNodeLive(range === "hour");
  const leader = useLeader();
  const [selection, setSelection] = useState<MapSelection | null>(null);
  // 고른 것 없이 클러스터 정보를 연 때
  const [clusterOpen, setClusterOpen] = useState(false);
  // 배지·판·표에서 고를 때마다 올린다 — 같은 포트를 다시 골라도 지도가 그리로 옮긴다(리뷰 2). 지도에서 누른 것은 옮기지 않는다.
  const [seq, setSeq] = useState(0);
  const saved = readUserPref(user, "home.nodesView");
  const [showAll, setShowAll] = useState(false);
  const [chosen, setChosen] = useState<View | undefined>(
    VIEWS.includes(saved as View) ? (saved as View) : undefined,
  );
  const count = capacity.data?.nodes.length ?? 0;
  // 휴대폰과 표가 들지 않는 좁은 칸(40rem 아래 — 넓은 화면의 좁은 창)은 표가 없다(가로로 미는 넓은 표·칸 밖으로 밀린 값 대신 카드)
  const holder = useRef<HTMLElement>(null);
  const narrow = useNarrow(holder, 40, phone);
  const views = phone || narrow ? VIEWS.filter((v) => v !== "table") : VIEWS;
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

  const all = capacity.data ? capacityRows(capacity.data.nodes, physical.data?.nodes) : [];
  // 많으면 살필 노드부터 `SHOW_FIRST`개만(펴면 이름 차례 전체)
  const limit = view === "table" ? SHOW_FIRST.table : SHOW_FIRST.cards;
  const folded = !showAll && all.length > limit;
  const rows = folded ? [...all].sort((a, b) => attention(a) - attention(b)).slice(0, limit) : all;
  const more = all.length > limit && (
    <Button
      variant="ghost"
      size="sm"
      className="self-center text-muted-foreground"
      aria-expanded={!folded}
      onClick={() => setShowAll(folded)}
    >
      <ChevronDown aria-hidden className={cn("transition-transform", !folded && "rotate-180")} />
      {folded ? t("home.showAllNodes", { count: all.length }) : t("home.showFewerNodes")}
    </Button>
  );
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
        // 폭에 맞춘 열(최소 20rem) — 노드가 적으면 카드가 남은 폭을 나눠 채운다(auto-fit)
        <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,20rem),1fr))] gap-2 md:gap-3">
          {rows.map((row) => (
            <NodeCard
              compact={phone}
              key={row.id}
              row={row}
              node={byId.get(row.id)}
              leader={leader === row.id}
              vms={vms.data ?? []}
              capacity={capacity.data}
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
          capacity={capacity.data}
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
          <Link to="/?map=1" className="text-sm underline-offset-4 hover:underline">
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
      <DialogContent size="xl" aria-describedby={undefined} className="gap-3" {...focus}>
        <DialogTitle className="sr-only">{t("physical.panel.title")}</DialogTitle>
        {panel}
      </DialogContent>
    </Dialog>
  );

  return (
    <section ref={holder} aria-labelledby={titleId} className="flex min-w-0 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <h2 id={titleId} className="text-[15px] font-semibold">
          {t("home.widget.nodes")}
        </h2>
        {/* "할당"이 무엇인지(있는 모든 VM — 꺼져 있어도) */}
        <AllocHelp />
        <div className="ml-auto flex flex-wrap items-center gap-2">
          {badge}
          {view !== "map" && (
            <span className="flex items-center gap-2 text-[11px]">
              <RefreshNote secs={refreshSecs(range)} stalled={range === "hour" && live.isError} />
              <ChartRange name={t("home.widget.nodes")} value={range} onChange={setRange} />
            </span>
          )}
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
      {view !== "map" && more}
      {popup}
    </section>
  );
}

/** 리더 노드 id(`/cluster` — 홈의 다른 칸과 같은 캐시) */
function useLeader(): string | undefined {
  const api = useApi();
  const cluster = useQuery({ queryKey: ["cluster"], queryFn: () => call(api.GET("/cluster")) });
  return cluster.data?.leader ?? undefined;
}
