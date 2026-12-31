// 가리키기·초점 카드(계획 70 §10.1): 그림 위에 떠 있는 작은 카드(`pointer-events: none`, 화면 읽기에는 숨김 — 같은 글이
// 원소의 `aria-label`이다). 노드는 상태 칩·CPU·메모리 막대·할당·VM 수·로컬 풀·하드웨어(계획 82)·경보, VM은 상태·vCPU·메모리·노드·HA·옮기기.
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";

import type { Vm } from "@/api/types";
import type { MapScene, NodeItem } from "@/clusterMap/layout";
import { alertName, type ClusterModel, isHa, type MapNode } from "@/clusterMap/model";
import { StatusChip } from "@/components/StatusChip";
import { HardwareMini } from "@/hardware/HardwareChip";
import { formatCapacity, formatMib } from "@/lib/format";
import { ftCopyCells } from "@/vms/ft/copyRow";
import { ftCopyMib, ftCopyNode } from "@/vms/ft/model";

function Meter({ label, pct }: { label: string; pct: number | null }) {
  const tone = pct === null ? "" : pct >= 90 ? "bg-danger" : pct >= 70 ? "bg-warning" : "bg-brand";
  return (
    <div className="flex items-center gap-2">
      <span className="w-14 text-muted-foreground">{label}</span>
      <span className="h-1.5 flex-1 overflow-hidden rounded-full bg-muted">
        {pct !== null && (
          <span className={`block h-full ${tone}`} style={{ width: `${Math.min(100, pct)}%` }} />
        )}
      </span>
      <span className="w-10 text-right tabular-nums">
        {pct === null ? "—" : `${Math.round(pct)}%`}
      </span>
    </div>
  );
}

export function NodeCard({ node, item }: { node: MapNode; item: NodeItem }) {
  const { t } = useTranslation();
  const c = item.counts;
  const total = c.running + c.stopped + c.failed + c.busy;
  return (
    <div className="flex flex-col gap-1.5">
      <p className="text-sm font-semibold">{node.name}</p>
      <div className="flex flex-wrap gap-1">
        {node.standby ? (
          <StatusChip tone="neutral">{t("clusterMap.label.standby")}</StatusChip>
        ) : (
          <StatusChip tone={node.online ? "success" : "danger"}>
            {t(node.online ? "dashboard.nodeOnline" : "dashboard.nodeOffline")}
          </StatusChip>
        )}
        {node.maintenance && <StatusChip tone="warning">{t("dashboard.maintenance")}</StatusChip>}
        {node.frozen && <StatusChip tone="info">{t("nodes.frozen")}</StatusChip>}
        {node.witness && <StatusChip tone="neutral">{t("dashboard.witness")}</StatusChip>}
        {node.leader && <StatusChip tone="info">{t("clusterMap.label.leader")}</StatusChip>}
      </div>
      {!node.witness && (
        <>
          {node.load ? (
            <>
              <Meter label={t("clusterMap.card.cpu")} pct={node.load.cpu} />
              <Meter label={t("clusterMap.card.memory")} pct={node.load.mem} />
            </>
          ) : (
            <p className="text-muted-foreground">{t("clusterMap.label.loadUnknown")}</p>
          )}
          <p>
            {t("clusterMap.card.size", {
              cpus: node.cpus,
              memory: formatCapacity(node.memoryMib),
            })}
            {node.allocatedPct !== null &&
              ` · ${t("clusterMap.card.allocated", { pct: node.allocatedPct })}`}
          </p>
          <p>
            {t("clusterMap.card.vms", { running: c.running, total })}
            {node.hiddenVms > 0 &&
              ` · ${t("clusterMap.label.hiddenCount", { count: node.hiddenVms })}`}
            {item.copies > 0 && ` · ${t("clusterMap.label.copies", { count: item.copies })}`}
            {node.templates > 0 &&
              ` · ${t("clusterMap.card.templates", { count: node.templates })}`}
          </p>
          {node.pools.length > 0 && (
            <p>
              {t("clusterMap.card.pools")}:{" "}
              {node.pools
                .map((p) =>
                  p.ready
                    ? `${p.name} ${p.usedPct ?? "—"}%`
                    : `${p.name} (${t("clusterMap.card.notReady")})`,
                )
                .join(", ")}
            </p>
          )}
        </>
      )}
      {!node.witness && <HardwareMini hw={node.hardware} />}
      {node.fenceError !== null && (
        <p className="font-medium text-danger-fg">
          {t("clusterMap.label.fenceFailed")}: {node.fenceError}
        </p>
      )}
      {node.alerts > 0 && (
        <div>
          <p className="font-medium text-danger-fg">
            {t("clusterMap.label.alerts", { count: node.alerts })}
          </p>
          <ul className="list-disc pl-4">
            {node.alertList.slice(0, 3).map((a, i) => (
              <li key={i}>{alertName(t, a)}</li>
            ))}
          </ul>
          <p className="text-muted-foreground">{t("clusterMap.card.alertsHint")}</p>
        </div>
      )}
    </div>
  );
}

export function VmCard({
  vm,
  nodeName,
  progress,
  copy = false,
}: {
  vm: Vm;
  nodeName(id: string | null | undefined): string;
  progress: number | null;
  /** 무중단 이중화의 대기 VM 타일 */
  copy?: boolean;
}) {
  const { t } = useTranslation();
  const phase = vm.status.phase;
  const tone =
    phase === "running"
      ? "success"
      : phase === "failed"
        ? "danger"
        : phase === "stopped"
          ? "neutral"
          : "info";
  const m = vm.status.migration;
  const node = nodeName(vm.status.node ?? vm.spec.node);
  const standby = ftCopyNode(vm);
  return (
    <div className="flex flex-col gap-1.5">
      <p className="text-sm font-semibold">{vm.name}</p>
      <div className="flex flex-wrap gap-1">
        {copy ? (
          <>
            <StatusChip tone="neutral">{t("vms.ftList.secondary")}</StatusChip>
            {ftCopyCells(t, vm).phase}
          </>
        ) : (
          <StatusChip tone={tone}>{t(`vms.phase.${phase}`)}</StatusChip>
        )}
        {isHa(vm) && <StatusChip tone="neutral">{t("clusterMap.label.ha")}</StatusChip>}
      </div>
      <p>
        {t("clusterMap.card.vmSize", {
          vcpus: (vm.spec.cpu.sockets ?? 1) * vm.spec.cpu.cores,
          // 대기 노드는 체크포인트의 사본까지 두 배를 예약한다
          memory: formatMib(copy ? ftCopyMib(vm) : vm.spec.memory_mib),
        })}
      </p>
      <p>
        {standby
          ? t("vms.ftList.pair", { active: node, standby: nodeName(standby) })
          : t("clusterMap.label.onNode", { node })}
      </p>
      {m && (
        <p className="font-medium text-info-fg">
          {progress !== null
            ? t("clusterMap.label.movingPct", { node: nodeName(m.node), progress })
            : t("clusterMap.label.moving", { node: nodeName(m.node) })}
        </p>
      )}
    </div>
  );
}

/** 화살표·"+N" 따위: 화면 읽기 이름 그대로 */
export function TextCard({ text }: { text: string }) {
  return <p>{text}</p>;
}

/** 가리키기 카드에 쓰는 것 */
interface CardCtx {
  scene: MapScene;
  nodesByKey: ReadonlyMap<string, MapNode>;
  vms: readonly Vm[] | undefined;
  model: ClusterModel | null;
  /** 포트·레일 카드(네트워크 조각이 오기 전에는 null) */
  net(key: string): ReactNode;
  /** 화면 읽기 이름 */
  label(key: string): string | undefined;
}

/** 열쇠 → 가리키기 카드: 노드, VM 타일, 포트·레일, 그 밖에는 화면 읽기 이름 */
export function mapCard(key: string, ctx: CardCtx): ReactNode {
  const { scene, model } = ctx;
  const node = ctx.nodesByKey.get(key);
  const item = scene.byKey.get(key);
  if (node && item) {
    return <NodeCard node={node} item={item} />;
  }
  const tile = scene.tiles.get(key);
  // `vm`이 있는 칸: VM, 옮겨 오는 VM, 이중화의 대기 VM
  if (tile?.cell.vm) {
    const vm = ctx.vms?.find((v) => v.id === tile.cell.vm);
    if (vm) {
      return (
        <VmCard
          vm={vm}
          nodeName={(id) => model?.nodes.find((n) => n.id === id)?.name ?? "—"}
          progress={
            model?.moves.find((m) => m.vm === vm.id && m.kind === "migration")?.progress ?? null
          }
          copy={tile.cell.kind === "copy"}
        />
      );
    }
  }
  const net = ctx.net(key);
  if (net) {
    return net;
  }
  const text = ctx.label(key);
  return text ? <TextCard text={text} /> : null;
}
