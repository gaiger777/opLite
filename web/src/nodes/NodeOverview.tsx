// 노드 상세 "개요" 탭(계획 85-4, 진단 §3.4): "이 노드가 지금 어떤가"를 한 화면에 — 사용 타일 넷(CPU·메모리·디스크 I/O·네트워크,
// 홈 노드 카드와 같은 5초 지표), 할당 막대(vCPU·메모리 — 오버커밋 한도가 있으면 할당 가능에 대어, 계획 86)와 디스크(파일시스템마다
// 한 번), "이 노드가 죽으면"(계획 81) / 옆 칸: 이 노드의 VM 상위 5(CPU 순), 최근 작업, 하드웨어 한 줄, 호스트 신뢰(계획 105).
import { lazy, Suspense, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { Node, Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { NodeFailurePanel } from "@/capacity/lazy";
import { DetailLayout, DetailSlot } from "@/components/DetailLayout";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { UsageBar } from "@/components/UsageBar";
import { OverTag } from "@/dashboard/MeterFacts";
import { NetText } from "@/dashboard/NetText";
import { type Resource, Sparkline } from "@/dashboard/Sparkline";
import { cpuLimitSub, memoryLimitSub } from "@/dashboard/texts";
import {
  lastValue,
  memText,
  nodeTrend,
  pctText,
  rateText,
  useNodeLive,
  useVmUsageSupport,
} from "@/dashboard/usage";
import { powerSource } from "@/energy/model";
import { loadEnergyStrings } from "@/energy/strings";
import { badComponents, hardwareOf, TONE } from "@/hardware/model";
import { formatBytes, formatCapacity, uuidTime } from "@/lib/format";
import { nodeNow } from "@/nodes/live";
import { NodeComponentsCard } from "@/nodes/NodeComponentsCard";
import { NodeConfidentialCard } from "@/nodes/NodeConfidentialCard";
import { ExecWatchCard } from "@/nodes/ExecWatchCard";
import { NodeTrustCard } from "@/nodes/NodeTrustCard";
import { EXEC_WATCH_FEATURE, HOST_TRUST_FEATURE, useNodeTrust } from "@/nodes/trust";
import { useCapacity } from "@/physical/api";
import { diskTotalText, nodeDisks } from "@/physical/disks";
import { stateHint } from "@/stateHints/stateHint";
import { useTaskHref } from "@/tasks/taskLink";
import { describeTask } from "@/tasks/tasks";
import { newestFirst, TASK_TONE, useTaskTarget } from "@/tasks/TaskTable";
import { Tile } from "@/vms/detail/OverviewTab";
import { useListUsage } from "@/vms/listUsage";
import { vcpus } from "@/vms/vcpus";

// 전력 구획(계획 93-7)은 전력 원천이 있는 노드에서만 받는 조각이다(문구와 함께)
const NodePowerSection = lazy(() =>
  Promise.all([import("@/nodes/power"), loadEnergyStrings()]).then(([m]) => ({
    default: m.NodePowerSection,
  })),
);

/** 옆 칸 "최근 작업"·"VM 상위"의 줄 수 */
const RECENT_TASKS = 5;
const TOP_VMS = 5;
/** 타일의 작은 추세(최근 5분) */
const TREND_MS = 5 * 60 * 1000;

const tabHref = (tab: string) => `?tab=${tab}`;

/** 그 노드에서 돌거나 그 노드에 고정한 VM(이름 순) */
export function vmsOn(node: Node, vms: Vm[]): Vm[] {
  return vms
    .filter((vm) => (vm.status.node ?? vm.spec.node) === node.id)
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** 이 노드의 작업: 그 노드에서 돈 것과 그 노드가 대상인 것(새것부터) */
export function useNodeTasks(node: Node) {
  const tasks = useList("task");
  return useMemo(
    () =>
      newestFirst(
        (tasks.data ?? []).filter(
          (task) => task.spec.node === node.id || task.spec.target === node.id,
        ),
      ),
    [tasks.data, node.id],
  );
}

export function NodeOverview({ node }: { node: Node }) {
  const { t } = useTranslation();
  const witness = node.spec.witness;
  const watches = (node.status.features ?? []).includes(EXEC_WATCH_FEATURE);
  const trust = useNodeTrust(node, !witness && watches);
  // 서버의 뷰에는 노드가 알리지 않았지만 리더가 실행 기록에서 찾은 파일도 있다.
  const watch = trust.data?.exec_watch ?? node.status.exec_watch;
  return (
    // 한 칸(1280px 아래·휴대폰)일 때의 차례: 사용 타일 → 최근 작업 → 할당 → 그 밖
    <DetailLayout
      className="pt-2"
      stack
      asideLabel={t("nodes.overview.aside")}
      aside={
        <>
          {!witness && (
            <DetailSlot>
              <TopVms node={node} />
            </DetailSlot>
          )}
          <DetailSlot stack={2}>
            <RecentTasks node={node} />
          </DetailSlot>
          <DetailSlot stack={2}>
            <HardwareLine node={node} />
          </DetailSlot>
          {/* 기밀 컴퓨팅(계획 106): 능력을 알린 노드(x86_64 KVM)만 */}
          {node.status.confidential && (
            <DetailSlot stack={2}>
              <NodeConfidentialCard node={node} />
            </DetailSlot>
          )}
          {/* 구성 요소 판(계획 143-5): 판을 알린 노드만 */}
          {node.status.components && (
            <DetailSlot stack={2}>
              <NodeComponentsCard node={node} />
            </DetailSlot>
          )}
          {/* 호스트 신뢰(계획 105): 기능 `host-trust`를 아는 노드만 */}
          {!witness && (node.status.features ?? []).includes(HOST_TRUST_FEATURE) && (
            <DetailSlot stack={2}>
              <NodeTrustCard node={node} />
            </DetailSlot>
          )}
          {/* 실행 파일 감시(계획 170): 켜진 노드만 */}
          {watch && (watch.state !== "off" || trust.data?.exec_log) && (
            <DetailSlot stack={2}>
              <ExecWatchCard node={node} watch={watch} />
            </DetailSlot>
          )}
        </>
      }
    >
      {witness ? (
        <DetailSlot stack={1}>
          <p className="text-sm text-muted-foreground">{t("metrics.witness")}</p>
        </DetailSlot>
      ) : (
        <>
          <DetailSlot stack={1}>
            <UsageTiles node={node} />
          </DetailSlot>
          <DetailSlot stack={3}>
            <Allocation node={node} />
          </DetailSlot>
          {powerSource(node) && (
            <DetailSlot stack={3}>
              <Suspense fallback={null}>
                <NodePowerSection node={node} />
              </Suspense>
            </DetailSlot>
          )}
          {/* 이 노드가 죽으면(계획 81): 리더의 HA 미리 고르기 결과에서 이 노드 줄. 늦게 읽혀도 위를 밀지 않게 맨 아래 */}
          <DetailSlot stack={3}>
            <Suspense fallback={null}>
              <NodeFailurePanel node={node} />
            </Suspense>
          </DetailSlot>
        </>
      )}
    </DetailLayout>
  );
}

/** 사용 타일 넷: 지금 값과 최근 5분 추세. 지표를 볼 수 없는 사용자·오프라인 노드는 값 대신 까닭(타일 자리는 그대로) */
function UsageTiles({ node }: { node: Node }) {
  const { t } = useTranslation();
  const readable = usePermissions().has("cluster.read");
  const live = useNodeLive(readable);
  const now = nodeNow(live.data, node);
  const trend = useMemo(() => {
    const samples = now ? (live.data?.series[node.id] ?? []) : [];
    const from = (samples.at(-1)?.t ?? 0) - TREND_MS;
    return nodeTrend(samples.filter((s) => s.t >= from));
  }, [now, live.data, node.id]);
  const note = !node.status.online
    ? t("dashboard.nodeOffline")
    : !readable
      ? t("nodes.overview.noMetrics")
      : live.data
        ? t("nodes.overview.noSamples")
        : "";
  const tile = (
    resource: Resource,
    title: string,
    format: (v: number) => string,
    unit?: string,
  ) => {
    const values = trend[resource];
    const value = now ? lastValue(values) : null;
    const text = value === null ? "—" : format(value);
    return (
      <Tile
        key={resource}
        title={title}
        value={
          value !== null && resource === "net" ? (
            <NetText rx={lastValue(trend.rx)} tx={lastValue(trend.tx)} className="text-[14px]" />
          ) : (
            text
          )
        }
        unit={value === null ? undefined : unit}
        note={note}
      >
        {value === null ? undefined : (
          <Sparkline
            values={values}
            times={trend.t}
            resource={resource}
            max={resource === "cpu" || resource === "mem" ? 100 : undefined}
            format={format}
            className="h-8 w-full"
            label={t("nodes.overview.sparkOf", { name: title, node: node.name, value: text })}
          />
        )}
      </Tile>
    );
  };
  const memory =
    now?.memUsed != null && now.memTotal
      ? `${memText(now.memUsed)} / ${formatCapacity(now.memTotal)}`
      : undefined;
  return (
    <section
      aria-label={t("nodes.overview.usage")}
      className="grid grid-cols-2 gap-2 md:grid-cols-4 md:gap-3"
    >
      {tile("cpu", t("vms.use.cpu"), pctText)}
      {tile("mem", t("vms.use.mem"), pctText, memory)}
      {tile("io", t("vms.use.io"), rateText)}
      {tile("net", t("vms.use.net"), rateText)}
    </section>
  );
}

/** 막대 한 줄: 이름 · 막대(값·% 포함) · 옅은 덧붙임 */
function BarRow({
  name,
  children,
  sub,
}: {
  name: string;
  children: React.ReactNode;
  sub?: React.ReactNode;
}) {
  return (
    // 휴대폰은 이름을 막대 위에(막대 글이 잘리지 않게)
    <div className="grid grid-cols-1 items-center gap-x-3 gap-y-0.5 py-1.5 text-[13px] sm:grid-cols-[7rem_minmax(0,1fr)]">
      <dt className="truncate text-muted-foreground" title={name}>
        {name}
      </dt>
      <dd className="flex min-w-0 flex-wrap items-center gap-x-2">{children}</dd>
      {sub && (
        <dd
          className="truncate text-[11px] text-muted-foreground sm:col-start-2"
          title={typeof sub === "string" ? sub : undefined}
        >
          {sub}
        </dd>
      )}
    </div>
  );
}

/**
 * 할당(고정 값 — 사용과 나눔): vCPU·메모리. 오버커밋 한도(계획 86)가 있으면 켜기로 된 VM ÷ 할당 가능(물리 × 배율)과 그 덧붙임
 * ("물리 8 × 4배" — 홈 노드 카드와 같은 글), 없으면 만든 VM ÷ 물리. 디스크는 파일시스템마다 한 번(한 디스크의 풀 여럿을 더하지
 * 않는다 — `nodeDisks`).
 */
function Allocation({ node }: { node: Node }) {
  const { t } = useTranslation();
  const readable = usePermissions().has("cluster.read");
  const capacity = useCapacity(readable);
  const cap = capacity.data?.nodes.find((n) => n.id === node.id);
  const lim = cap?.limits;
  const disks = cap?.disks ?? [];
  const summary = cap ? nodeDisks(cap) : undefined;
  const cpu = lim
    ? { value: lim.vcpus_committed, total: lim.vcpus_allocatable, over: lim.over_cpu }
    : cap?.cpu.vcpus_defined !== undefined
      ? { value: cap.cpu.vcpus_defined, total: cap.cpu.threads, over: false }
      : undefined;
  const memory = lim
    ? {
        value: lim.memory_committed_mib,
        total: lim.memory_allocatable_mib,
        over: lim.over_memory,
      }
    : cap?.memory.defined_mib !== undefined
      ? { value: cap.memory.defined_mib, total: cap.memory.total_mib, over: false }
      : undefined;
  return (
    <Section
      title={t("nodes.overview.allocation")}
      card
      description={summary && summary.total > 0 ? diskTotalText(t, summary) : undefined}
    >
      {!cap ? (
        <p className="text-[13px] text-muted-foreground">
          {/* `GET /capacity`는 루트 `cluster.read` — 없으면 묻지 않으므로 "읽는 중"으로 남지 않게(리뷰 1) */}
          {!readable
            ? t("nodes.overview.noAllocation")
            : capacity.isError
              ? t("nodes.overview.noCapacity")
              : t("common.loading")}
        </p>
      ) : (
        <dl className="flex flex-col">
          <BarRow name={t("nodes.ocCpu")} sub={lim ? cpuLimitSub(t, lim) : undefined}>
            {cpu ? (
              <>
                <UsageBar
                  kind="alloc"
                  label={`${node.name} ${t("nodes.ocCpu")}`}
                  value={cpu.value}
                  total={cpu.total}
                  text={t("home.cpuAllocShort", { vcpus: cpu.value, threads: cpu.total })}
                />
                {cpu.over && <OverTag />}
              </>
            ) : (
              "—"
            )}
          </BarRow>
          <BarRow name={t("nodes.ocMemory")} sub={lim ? memoryLimitSub(t, lim) : undefined}>
            {memory ? (
              <>
                <UsageBar
                  kind="alloc"
                  label={`${node.name} ${t("nodes.ocMemory")}`}
                  value={memory.value}
                  total={memory.total}
                  text={`${formatCapacity(memory.value)} / ${formatCapacity(memory.total)}`}
                />
                {memory.over && <OverTag />}
              </>
            ) : (
              "—"
            )}
          </BarRow>
          {disks.length > 0
            ? disks.map((d) => (
                <BarRow
                  key={d.device}
                  name={d.device}
                  sub={t("nodes.overview.diskPools", { pools: d.pools.join(", ") })}
                >
                  <UsageBar
                    label={`${node.name} ${d.device}`}
                    value={d.used_bytes}
                    total={d.total_bytes}
                    text={`${formatBytes(d.used_bytes)} / ${formatBytes(d.total_bytes)}`}
                  />
                </BarRow>
              ))
            : // 옛 서버(디스크 묶음 없음): 준비된 풀마다 — 같은 디스크를 더하지 않게 합은 내지 않는다
              cap.storage
                .filter((p) => p.ready && p.total_bytes > 0)
                .map((p) => (
                  <BarRow key={p.pool} name={p.pool}>
                    <UsageBar
                      label={`${node.name} ${p.pool}`}
                      value={p.used_bytes}
                      total={p.total_bytes}
                      text={`${formatBytes(p.used_bytes)} / ${formatBytes(p.total_bytes)}`}
                    />
                  </BarRow>
                ))}
        </dl>
      )}
    </Section>
  );
}

/** 이 노드에서 도는 VM 상위 5(지금 CPU 순 — VM 목록의 사용 열과 같은 5초 지표). 지표가 없으면 이름 순 */
function TopVms({ node }: { node: Node }) {
  const { t } = useTranslation();
  const vms = useList("vm");
  const perms = usePermissions();
  const support = useVmUsageSupport(perms.has("cluster.read"));
  const running = (vms.data ?? []).filter(
    (vm) => vm.status.node === node.id && vm.status.phase === "running",
  );
  const usage = useListUsage(
    running.map((vm) => vm.id),
    support === "yes",
  );
  const cpuOf = (vm: Vm) => {
    const u = usage.data?.get(vm.id);
    return u?.usage === "ok"
      ? (lastValue(u.samples.map((s) => s.cpu ?? null)) ?? undefined)
      : undefined;
  };
  const top = running
    .map((vm) => ({ vm, cpu: cpuOf(vm) }))
    .sort((a, b) => (b.cpu ?? -1) - (a.cpu ?? -1) || a.vm.name.localeCompare(b.vm.name))
    .slice(0, TOP_VMS);
  const all = vmsOn(node, vms.data ?? []).length;
  return (
    <Section
      title={t("nodes.overview.topVms")}
      card
      actions={
        <Link to={tabHref("vms")} className="text-[13px] underline-offset-2 hover:underline">
          {t("nodes.overview.allVms", { count: all })}
        </Link>
      }
    >
      {top.length === 0 ? (
        <p className="text-[13px] text-muted-foreground">{t("nodes.overview.noRunning")}</p>
      ) : (
        <ul className="flex flex-col gap-1">
          {top.map(({ vm, cpu }) => (
            <li
              key={vm.id}
              className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-3 text-[13px]"
            >
              <span className="flex min-w-0 items-baseline gap-2">
                <Link
                  to={`/vms/${encodeURIComponent(vm.name)}`}
                  className="truncate font-medium underline-offset-2 hover:underline"
                >
                  {vm.name}
                </Link>
                <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                  {t("vms.facts.vcpus", { count: vcpus(vm) })} ·{" "}
                  {formatCapacity(vm.spec.memory_mib)}
                </span>
              </span>
              {cpu === undefined ? (
                <span className="w-36 text-right text-muted-foreground">—</span>
              ) : (
                <UsageBar
                  className="w-36"
                  label={`${vm.name} ${t("vms.use.cpu")}`}
                  value={cpu}
                  total={100}
                />
              )}
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

/** 이 노드의 최근 작업 몇 줄(상태 · 무엇 · 시작한 시각) — 줄을 누르면 작업 서랍, 모두는 기록 탭 */
function RecentTasks({ node }: { node: Node }) {
  const { t } = useTranslation();
  const nodes = useList("node");
  const taskHref = useTaskHref();
  const target = useTaskTarget();
  const mine = useNodeTasks(node).slice(0, RECENT_TASKS);
  return (
    <Section
      title={t("vms.overview.recentTasks")}
      card
      actions={
        <Link to={tabHref("history")} className="text-[13px] underline-offset-2 hover:underline">
          {t("vms.overview.allTasks")}
        </Link>
      }
    >
      {mine.length === 0 ? (
        <p className="text-[13px] text-muted-foreground">{t("vms.overview.noTasks")}</p>
      ) : (
        <ul className="flex flex-col gap-1.5">
          {mine.map((task) => (
            <li key={task.id} className="flex min-w-0 items-center gap-2 text-[13px]">
              <StatusChip
                tone={TASK_TONE[task.status.state]}
                busy={task.status.state === "running"}
              >
                {t(`tasks.state.${task.status.state}`)}
              </StatusChip>
              <Link
                to={taskHref(task.id)}
                className="min-w-0 flex-1 truncate underline-offset-2 hover:underline"
              >
                {describeTask(
                  task,
                  t,
                  target(task).name,
                  (id) => nodes.data?.find((n) => n.id === id)?.name,
                )}
              </Link>
              <Stamp time={uuidTime(task.id)} className="shrink-0 text-xs text-muted-foreground" />
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

/** 하드웨어 한 줄: 전체 단계와 이상 부품(3개까지) — 자세히는 하드웨어 탭 */
function HardwareLine({ node }: { node: Node }) {
  const { t } = useTranslation();
  const hw = hardwareOf(node);
  const bad = badComponents(hw);
  return (
    <Section
      title={t("nodes.tab.hardware")}
      card
      actions={
        <Link to={tabHref("hardware")} className="text-[13px] underline-offset-2 hover:underline">
          {t("nodes.overview.toHardware")}
        </Link>
      }
    >
      <p className="flex min-w-0 items-center gap-2 text-[13px]">
        {hw ? (
          <>
            <StatusChip
              tone={TONE[hw.overall]}
              hint={hw.overall === "unknown" && stateHint("hardware.unknown")}
            >
              {t(`hardware.health.${hw.overall}`)}
            </StatusChip>
            <span className="min-w-0 truncate text-muted-foreground">
              {bad.length === 0
                ? t("hardware.map.allOk")
                : bad
                    .slice(0, 3)
                    .map((c) => `${c.id} ${t(`hardware.health.${c.health}`)}`)
                    .join(" · ")}
            </span>
          </>
        ) : (
          <span className="text-muted-foreground">{t("nodes.overview.noHardware")}</span>
        )}
      </p>
    </Section>
  );
}
