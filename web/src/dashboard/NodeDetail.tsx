// 자세히 판(노드, 계획 75 §4.1): 네 탭이 아니라 한 열의 네 칸 — CPU(스레드 격자·오버커밋), 메모리(NUMA별·hugepages·상위 VM),
// 스토리지(풀 막대·씬 비율), 네트워크(사슬도). CPU·메모리 칸에는 지난 1시간 사용 기록 차트도. 포트를 고르면 네트워크 칸만 보이고 그 포트를 강조한다.
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { MetricChart } from "@/charts/MetricChart";
import { NODE_CHARTS, useNodeHistory } from "@/charts/metrics";
import type { Vm } from "@/api/types";
import { StatusChip } from "@/components/StatusChip";
import { UsageMeter } from "@/components/UsageMeter";
import { ChainDiagram } from "@/dashboard/ChainDiagram";
import { memoryBreakdown, memoryInstalledText } from "@/dashboard/MemoryInstalled";
import type { MapSelection } from "@/dashboard/selection";
import { MeterFacts } from "@/dashboard/MeterFacts";
import { cpuMeter, hostReserveFacts, memoryMeter, storageMeter } from "@/dashboard/texts";
import { formatBytes, formatCapacity, formatMib } from "@/lib/format";
import { parseCpuList, useNodeTopology } from "@/numa/numa";
import {
  type Capacity,
  type NetRail,
  type NodeCapacity,
  type NodePhysical,
  useNodeSample,
} from "@/physical/api";
import { BackupsShared } from "@/physical/BackupsShared";
import { capacityRow } from "@/physical/capacity";
import { buildChain } from "@/physical/chain";
import { knownSpeeds } from "@/physical/portHealth";
import { THREAD_TOKEN, tokenColor } from "@/physical/colors";
import { type ThreadCell, threadGroups, threadsOf } from "@/physical/threads";
import { stateHint } from "@/stateHints/stateHint";
import { vcpus } from "@/vms/vcpus";

/** QEMU가 떠 있는 단계(용량의 `vcpus_allocated`와 같은 규칙) */
const PLACED: Vm["status"]["phase"][] = ["starting", "running", "stopping", "migrating"];

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  const id = useId();
  return (
    // 랜드마크가 아니라 묶음이다(홈의 차트 칸과 이름이 겹친다).
    <section
      role="group"
      aria-labelledby={id}
      className="flex flex-col gap-2 border-t pt-3 first:border-t-0 first:pt-0"
    >
      <h3 id={id} className="text-sm font-semibold">
        {title}
      </h3>
      {children}
    </section>
  );
}

function hugepageText(pages: readonly { size_kib: number; total: number; used: number }[]) {
  return pages
    .map(
      (h) =>
        `${h.size_kib >= 1048576 ? `${h.size_kib / 1048576}G` : `${h.size_kib / 1024}M`} ${h.used}/${h.total}`,
    )
    .join(", ");
}

/** 노드의 지난 1시간 사용 기록(노드 화면 지표와 같은 자료). CPU·메모리 칸이 나눠 쓴다. */
type History = ReturnType<typeof useNodeHistory>;

function UseChart({ history, chart }: { history: History; chart: 0 | 1 }) {
  const { t } = useTranslation();
  return (
    <MetricChart
      spec={NODE_CHARTS[chart]!}
      title={t(chart === 0 ? "physical.summary.cpuUse" : "physical.summary.memoryUse")}
      series={history.data}
      range="hour"
      query={history}
      height={120}
    />
  );
}

function CpuSection({
  cap,
  vms,
  nodeName,
  history,
}: {
  cap: NodeCapacity;
  vms: Vm[];
  nodeName: string;
  history: History;
}) {
  const { t } = useTranslation();
  const topology = useNodeTopology(nodeName);
  const [hover, setHover] = useState<string | null>(null);
  const groups = threadGroups(cap, topology.data);
  const row = capacityRow(cap);
  const pinned = hover ? new Set(threadsOf(topology.data, hover)) : null;
  // 공유 VM이면 공유 칸 전체가 그 VM의 자리다.
  const lit = (c: ThreadCell) =>
    pinned !== null && (pinned.size > 0 ? pinned.has(c.cpu) : c.kind === "shared");
  const count = (kind: ThreadCell["kind"]) =>
    groups.reduce((s, g) => s + g.cells.filter((c) => c.kind === kind).length, 0);
  const summary = t("physical.cpu.gridSummary", {
    threads: cap.cpu.threads,
    reserved: count("reserved") || cap.cpu.reserved,
    dedicated: count("dedicated") || cap.cpu.dedicated_total,
    used: cap.cpu.dedicated_used,
    shared: count("shared"),
  });
  const top = [...vms]
    .sort((a, b) => vcpus(b) - vcpus(a) || a.name.localeCompare(b.name))
    .slice(0, 8);
  return (
    <Section title={t("physical.cpu.title")}>
      <div role="img" aria-label={summary} className="flex flex-col gap-2">
        {groups.map((g) => (
          <div key={g.numa ?? "all"} className="flex flex-col gap-1">
            {g.numa !== undefined && (
              <span className="text-xs text-muted-foreground">
                {t("physical.cpu.numa", { id: g.numa })}
              </span>
            )}
            <div className="flex flex-wrap gap-0.5">
              {g.cells.map((c) => (
                <span
                  key={c.cpu}
                  data-cpu={c.cpu}
                  data-kind={c.kind}
                  data-lit={lit(c) || undefined}
                  title={`CPU ${c.cpu} — ${t(`physical.cpu.kind.${c.kind}`)}${c.vm ? ` (${c.vm})` : ""}`}
                  className="size-3.5 rounded-[2px] border data-[lit]:ring-2 data-[lit]:ring-ring"
                  style={{
                    borderColor: tokenColor(THREAD_TOKEN[c.kind]),
                    background:
                      c.kind === "shared"
                        ? "transparent"
                        : c.kind === "reserved"
                          ? `repeating-linear-gradient(135deg, ${tokenColor(THREAD_TOKEN.reserved)} 0 2px, transparent 2px 4px)`
                          : c.vm
                            ? tokenColor(THREAD_TOKEN.dedicated)
                            : `color-mix(in oklab, ${tokenColor(THREAD_TOKEN.dedicated)} 30%, transparent)`,
                  }}
                />
              ))}
            </div>
          </div>
        ))}
      </div>
      <p className="text-xs text-muted-foreground">{summary}</p>
      <p className="text-xs text-muted-foreground">{t("physical.cpu.legend")}</p>
      <p className="text-sm">
        {t("physical.cpu.shared", {
          vcpus: cap.cpu.vcpus_shared,
          threads: row.cpu.total,
          times: cap.cpu.overcommit === undefined ? "—" : `×${cap.cpu.overcommit.toFixed(1)}`,
        })}
      </p>
      <MeterFacts hideLabel label={t("physical.table.cpu")} parts={cpuMeter(t, row)} />
      <UseChart history={history} chart={0} />
      {top.length > 0 && (
        <ul aria-label={t("physical.cpu.vms")} className="flex flex-col gap-0.5 text-xs">
          {top.map((vm) => {
            const pins = threadsOf(topology.data, vm.name);
            return (
              <li key={vm.id}>
                <button
                  type="button"
                  className="underline-offset-4 hover:underline"
                  onMouseEnter={() => setHover(vm.name)}
                  onMouseLeave={() => setHover(null)}
                  onFocus={() => setHover(vm.name)}
                  onBlur={() => setHover(null)}
                >
                  {vm.name}
                </button>{" "}
                <span className="text-muted-foreground">
                  {pins.length > 0
                    ? t("physical.cpu.pinned", { count: vcpus(vm), cpus: pins.join(", ") })
                    : t("physical.cpu.floating", { count: vcpus(vm) })}
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </Section>
  );
}

function MemorySection({ cap, vms, history }: { cap: NodeCapacity; vms: Vm[]; history: History }) {
  const { t } = useTranslation();
  const row = capacityRow(cap);
  const node = useList("node").data?.find((n) => n.id === cap.id);
  const installed = node && memoryBreakdown(node.status);
  const reserve = hostReserveFacts(cap.memory);
  const top = [...vms]
    .sort((a, b) => b.spec.memory_mib - a.spec.memory_mib || a.name.localeCompare(b.name))
    .slice(0, 5);
  return (
    <Section title={t("physical.memory.title")}>
      <MeterFacts
        hideLabel
        label={t("physical.table.memory")}
        parts={memoryMeter(t, row.memory, row.limits)}
      />
      {installed && (
        <p className="text-xs text-muted-foreground tabular-nums">
          {memoryInstalledText(t, installed)}
        </p>
      )}
      {reserve && (
        <p className="text-xs text-muted-foreground tabular-nums">
          {t(reserve.auto ? "physical.memory.reserveAuto" : "physical.memory.reserveNode", {
            reserve: formatCapacity(reserve.reserve),
            forVms: formatCapacity(reserve.forVms),
          })}
        </p>
      )}
      {reserve?.over && (
        <p
          role="status"
          className="rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-sm"
        >
          {t("physical.memory.reserveOver", {
            allocated: formatCapacity(reserve.allocated),
            forVms: formatCapacity(reserve.forVms),
          })}
        </p>
      )}
      <UseChart history={history} chart={1} />
      {(cap.memory.hugepages ?? []).length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("physical.memory.hugepages", {
            pages: hugepageText(cap.memory.hugepages ?? []),
            reserved: formatCapacity(cap.memory.reserved_mib),
          })}
        </p>
      )}
      {/* NUMA 노드마다 작은 막대 묶음: 묶인 메모리, 전용 CPU(있으면) */}
      {(cap.numa ?? []).length > 0 && (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          {(cap.numa ?? []).map((n) => {
            const dedicated = parseCpuList(n.dedicated)?.length ?? 0;
            const taken = parseCpuList(n.dedicated_used)?.length ?? 0;
            return (
              <UsageMeter
                key={n.id}
                size="sm"
                label={t("physical.cpu.numa", { id: n.id })}
                rows={[
                  {
                    name: t("meter.bound"),
                    value: n.bound_mib,
                    total: n.memory_mib,
                    text: `${formatCapacity(n.bound_mib)} / ${formatCapacity(n.memory_mib)}`,
                  },
                  ...(dedicated > 0
                    ? [
                        {
                          name: t("meter.dedicated"),
                          value: taken,
                          total: dedicated,
                          text: `CPU ${taken} / ${dedicated}`,
                        },
                      ]
                    : []),
                ]}
                note={
                  (n.hugepages ?? []).length > 0
                    ? t("physical.memory.numaPages", { pages: hugepageText(n.hugepages ?? []) })
                    : undefined
                }
              />
            );
          })}
        </div>
      )}
      {top.length > 0 && (
        <ul aria-label={t("physical.memory.vms")} className="flex flex-col gap-0.5 text-xs">
          {top.map((vm) => (
            <li key={vm.id} className="flex justify-between gap-2">
              <span>{vm.name}</span>
              <span className="tabular-nums text-muted-foreground">
                {formatMib(vm.spec.memory_mib)}
              </span>
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

export function PoolBars({
  pools,
}: {
  pools: readonly {
    pool: string;
    total_bytes: number;
    used_bytes: number;
    provisioned_bytes: number;
    ready: boolean;
    note?: string;
  }[];
}) {
  const { t } = useTranslation();
  return pools.map((p) => {
    const m = { total: p.total_bytes, allocated: p.provisioned_bytes, used: p.used_bytes };
    const thin = p.total_bytes > 0 ? p.provisioned_bytes / p.total_bytes : undefined;
    return (
      <div key={p.pool} className="flex flex-col gap-0.5">
        <div className="flex items-center gap-2 text-sm">
          <span className="font-medium">{p.pool}</span>
          <StatusChip
            tone={p.ready ? "success" : "danger"}
            hint={!p.ready && stateHint("pool.nodeNotReady")}
          >
            {t(p.ready ? "physical.storage.ready" : "physical.storage.notReady")}
          </StatusChip>
          {p.note && <span className="text-xs text-muted-foreground">{p.note}</span>}
        </div>
        <MeterFacts
          size="sm"
          hideLabel
          label={t("physical.storage.poolOf", { pool: p.pool })}
          parts={storageMeter(t, m)}
          note={
            thin === undefined ? undefined : t("physical.storage.thin", { times: thin.toFixed(2) })
          }
        />
      </div>
    );
  });
}

function StorageSection({ cap, shared }: { cap: NodeCapacity; shared: Capacity["shared_pools"] }) {
  const { t } = useTranslation();
  return (
    <Section title={t("physical.storage.title")}>
      {cap.storage.length === 0 && shared.length === 0 && (
        <p className="text-sm text-muted-foreground">{t("physical.storage.none")}</p>
      )}
      {/* 한 디스크(파일시스템)를 나눠 쓰는 풀: 풀마다의 막대는 같은 디스크의 값이라 디스크로 한 번 말한다 */}
      {(cap.disks ?? [])
        .filter((d) => d.pools.length > 1)
        .map((d) => (
          <p key={d.device} data-disk={d.device} className="text-xs text-muted-foreground">
            {t("disk.nodeDisk", {
              pools: d.pools.join("·"),
              used: formatBytes(d.used_bytes),
              total: formatBytes(d.total_bytes),
              vm: formatBytes(d.volumes_used_bytes),
            })}
          </p>
        ))}
      {(cap.disks ?? []).some((d) => d.backups_shared) && <BackupsShared />}
      <PoolBars
        pools={cap.storage.map((p) => ({
          ...p,
          note:
            p.data_bytes === undefined
              ? undefined
              : t("disk.poolData", { size: formatBytes(p.data_bytes) }),
        }))}
      />
      {shared.length > 0 && (
        <>
          <span className="text-xs text-muted-foreground">{t("physical.storage.shared")}</span>
          <PoolBars
            pools={shared.map((p) => ({
              ...p,
              ready: p.nodes_ready > 0,
              note: t("physical.storage.nodesReady", { ready: p.nodes_ready, nodes: p.nodes }),
            }))}
          />
        </>
      )}
    </Section>
  );
}

export function NetworkSection({
  node,
  rails,
  vms,
  highlight,
}: {
  node: NodePhysical;
  rails: readonly NetRail[];
  vms: Vm[];
  highlight?: string;
}) {
  const { t } = useTranslation();
  const sample = useNodeSample(node.node, node.online);
  const byName = new Map(rails.map((r) => [r.name, r.id]));
  const counts = new Map<string, number>();
  for (const vm of vms) {
    const nets = new Set((vm.spec.nics ?? []).flatMap((n) => byName.get(n.network) ?? []));
    for (const id of nets) counts.set(id, (counts.get(id) ?? 0) + 1);
  }
  const chain = buildChain(node, rails, counts);
  const nodes = useList("node");
  // 포트 이름 → 노드가 기억한 가장 높은 속도("속도 낮아짐", 계획 82)
  const known = knownSpeeds(nodes.data?.find((n) => n.id === node.id));
  const names = new Map(rails.map((r) => [r.id, r.name]));
  return (
    <Section title={t("physical.network.title")}>
      {node.legacy && <p className="text-xs text-warning-fg">{t("physical.network.legacy")}</p>}
      {!node.online && (
        <p className="text-xs text-muted-foreground">
          {t("physical.table.offline")} · {t("physical.panel.stale")}
        </p>
      )}
      {(node.unreachable ?? []).map((u) => (
        <p key={u.network} className="text-xs text-danger-fg">
          {"× "}
          {t("physical.panel.unreachableAt", {
            node: node.node,
            network: names.get(u.network) ?? u.network,
          })}{" "}
          · {t("physical.chain.vms", { count: u.vms })}
        </p>
      ))}
      <ChainDiagram
        chain={chain}
        highlight={highlight}
        samples={sample.data?.interfaces}
        node={node.node}
        known={known}
      />
    </Section>
  );
}

/** 노드 하나의 판. `cap`·`node`가 없으면(용량·물리 응답에 없는 노드) 그 칸을 건너뛴다. */
export function NodeDetail({
  cap,
  physical,
  capacity,
  rails,
  port,
  onSelect,
}: {
  cap?: NodeCapacity;
  physical?: NodePhysical;
  capacity: Capacity;
  rails: readonly NetRail[];
  /** 포트를 골랐으면 그 이름(네트워크 칸만 보인다) */
  port?: string;
  onSelect(s: MapSelection): void;
}) {
  const { t } = useTranslation();
  const id = cap?.id ?? physical?.id;
  const name = cap?.node ?? physical?.node ?? "";
  const vms = (useList("vm").data ?? []).filter(
    (vm) => vm.status.node === id && PLACED.includes(vm.status.phase),
  );
  const history = useNodeHistory(name, "hour", !port && !!cap?.online);
  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-2 pr-8">
        <h2 className="truncate text-base font-semibold">
          {port
            ? t("physical.panel.port", { node: name, port })
            : t("physical.panel.node", { node: name })}
        </h2>
        {port && id && (
          <button
            type="button"
            className="text-xs underline-offset-4 hover:underline"
            onClick={() => onSelect({ kind: "node", id })}
          >
            {t("physical.panel.wholeNode")}
          </button>
        )}
      </div>
      {cap && !cap.online && (
        <p className="text-sm text-muted-foreground">{t("physical.table.offline")}</p>
      )}
      {!port && cap && (
        <>
          <CpuSection cap={cap} vms={vms} nodeName={name} history={history} />
          <MemorySection cap={cap} vms={vms} history={history} />
          <StorageSection cap={cap} shared={capacity.shared_pools} />
        </>
      )}
      {physical ? (
        <NetworkSection node={physical} rails={rails} vms={vms} highlight={port} />
      ) : (
        <p className="text-sm text-muted-foreground">{t("physical.network.unknown")}</p>
      )}
    </div>
  );
}
