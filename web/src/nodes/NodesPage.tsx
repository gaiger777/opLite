import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useCluster, useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { Node, Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { cephRoles, useCeph } from "@/ceph/ceph";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { PageHeader } from "@/components/PageHeader";
import { RowActions } from "@/components/RowActions";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { UsageBar } from "@/components/UsageBar";
import { useNodeLive } from "@/dashboard/usage";
import { usePowerPhases } from "@/energy/api";
import { PhaseChip } from "@/energy/PhaseChip";
import { openHelp } from "@/help/help";
import { formatCapacity, formatMib } from "@/lib/format";
import { nodeGpuChip } from "@/gpu/use/gate";
import { failingChecks } from "@/ha-checks/checks";
import { useAddNode } from "@/nodes/JoinDialogs";
import { nodeNow } from "@/nodes/live";
import { isFrozen, labelText, useNodeActions, vmCount } from "@/nodes/NodeActions";
import { NodeInterfacesDialog } from "@/nodes/NodeInterfacesDialog";
import { NodePeek } from "@/nodes/NodePeek";
import { NodeUpdatesDialog } from "@/nodes/NodeUpdatesDialog";
import { ThisNode } from "@/nodes/ThisNode";
import { trustCapable, useNodeTrustList, VERDICT_TONE } from "@/nodes/trust";
import { NodeSdnCell } from "@/sdn/chips";
import { autoRecord, sdnBuiltin, strayNodes, useSdn } from "@/sdn/sdn";
import { PoolStatus } from "@/storage/PoolStatus";
import { TaskErrorText } from "@/tasks/TaskErrorText";
import { useTopologyUsage } from "@/numa/numa";
import { type HintKey, stateHint } from "@/stateHints/stateHint";
import { replicasOn } from "@/vms/replication";

/** 그 노드가 복제본을 둔 VM의 수. 누르면 VM 이름과 복제 상태를 펼친다. */
function ReplicasCell({ node, vms }: { node: Node; vms: Vm[] }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const replicas = replicasOn(node.id, vms);
  if (replicas.length === 0) {
    return <>0</>;
  }
  const list = `node-${node.id}-replicas`;
  return (
    <>
      <Button
        variant="ghost"
        size="sm"
        aria-expanded={open}
        aria-controls={list}
        aria-label={t("nodes.replicasOpen", { name: node.name, count: replicas.length })}
        onClick={() => setOpen(!open)}
      >
        {replicas.length}
      </Button>
      {open && (
        <ul id={list} className="text-xs">
          {replicas.map(({ vm, state }) => (
            <li key={vm.id}>
              {vm.name} · {t(`vms.replication.state.${state}`)}
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

/** 배지 버튼의 접근 이름에 넣는 확인 상태 */
function updatesState(
  t: ReturnType<typeof useTranslation>["t"],
  updates: NonNullable<Node["status"]["updates"]>,
): string {
  if (updates.error) {
    return t("nodes.updates.stateFailed");
  }
  if (!updates.checked_at) {
    return t("nodes.updates.stateNotChecked");
  }
  return t("nodes.updates.stateCount", {
    n: `${updates.packages.length}${updates.truncated ? "+" : ""}`,
  });
}

/** 올릴 수 있는 패키지 수. 확인이 실패했으면 경고, 아직 확인하지 않았으면 비어 있다. */
function UpdatesBadge({ updates }: { updates: NonNullable<Node["status"]["updates"]> }) {
  const { t } = useTranslation();
  if (updates.error) {
    return <Badge variant="destructive">{t("nodes.updates.failedBadge")}</Badge>;
  }
  if (!updates.checked_at) {
    return <span className="text-muted-foreground">—</span>;
  }
  const count = `${updates.packages.length}${updates.truncated ? "+" : ""}`;
  return <Badge variant={updates.packages.length > 0 ? "default" : "outline"}>{count}</Badge>;
}

/** 노드의 HA 검사 결과 배지: 실패한 검사 수, 아니면 degraded나 정상. 제목에 실패·degraded 검사의 이름과 오류 */
function ChecksBadge({ node }: { node: Node }) {
  const { t } = useTranslation();
  const checks = node.status.checks ?? [];
  const failing = failingChecks(node);
  const degraded = checks.filter((c) => c.state === "degraded");
  const title = [...failing, ...degraded]
    .map((c) => (c.error ? `${c.name}: ${c.error}` : c.name))
    .join("\n");
  if (failing.length > 0) {
    return (
      <Badge variant="destructive" title={title}>
        {t("nodes.checksFailing", { count: failing.length })}
      </Badge>
    );
  }
  if (degraded.length > 0) {
    return (
      <Badge variant="secondary" title={title}>
        {t("nodes.checkState.degraded")}
      </Badge>
    );
  }
  return <Badge variant="outline">{t("nodes.checkState.ok")}</Badge>;
}

/** 배지 버튼의 접근 이름에 넣는 검사 상태 */
function checksState(t: ReturnType<typeof useTranslation>["t"], node: Node): string {
  const checks = node.status.checks ?? [];
  const failing = failingChecks(node);
  if (failing.length > 0) {
    return t("nodes.checksFailing", { count: failing.length });
  }
  if (checks.length === 0) {
    return t("nodes.checksNone");
  }
  return t(
    checks.some((c) => c.state === "degraded")
      ? "nodes.checkState.degraded"
      : "nodes.checkState.ok",
  );
}

type Member = components["schemas"]["MemberView"];

/** "8.7 / 32 GiB" — 단위가 같으면 앞의 단위를 뺀다(좁은 열) */
function usedOfText(used: number, total: number): string {
  const a = formatCapacity(used);
  const b = formatCapacity(total);
  const unit = (s: string) => s.split(" ").at(-1);
  return unit(a) === unit(b) ? `${a.split(" ")[0]} / ${b}` : `${a} / ${b}`;
}

/** 상태 칸의 칩 하나: 오프라인(얼림) > 유지보수 > 온라인 */
function nodeState(node: Node): { key: string; tone: StatusTone; hint?: HintKey } {
  if (!node.status.online) {
    return isFrozen(node)
      ? { key: "nodes.frozen", tone: "info", hint: "node.frozen" }
      : { key: "dashboard.nodeOffline", tone: "danger", hint: "node.offline" };
  }
  return node.spec.maintenance
    ? { key: "dashboard.maintenance", tone: "warning", hint: "node.maintenance" }
    : { key: "dashboard.nodeOnline", tone: "success" };
}

const STATE_KEYS = [
  "dashboard.nodeOnline",
  "dashboard.nodeOffline",
  "dashboard.maintenance",
  "nodes.frozen",
] as const;

/**
 * 노드 상태 칩을 늘 같은 폭의 자리에(가장 긴 상태 글의 폭 — 작업 목록의 `TaskStateSlot`과 같은 방법): 실시간 상태가 바뀌어도
 * 상태 열이 늘었다 줄었다 하지 않는다.
 */
function NodeStateSlot({ node }: { node: Node }) {
  const { t } = useTranslation();
  const state = nodeState(node);
  return (
    <span data-state-slot className="inline-grid shrink-0 justify-items-start align-middle">
      {STATE_KEYS.map((key) => (
        <span
          key={key}
          aria-hidden
          data-label={t(key)}
          className="invisible col-start-1 row-start-1 inline-flex h-0 min-w-max gap-1.5 overflow-hidden px-2 text-xs font-medium whitespace-nowrap before:size-1.5 before:shrink-0 after:content-[attr(data-label)]"
        />
      ))}
      <span className="col-start-1 row-start-1">
        <StatusChip tone={state.tone} hint={state.hint && stateHint(state.hint)}>
          {t(state.key)}
        </StatusChip>
      </span>
    </span>
  );
}

/** 클러스터 역할: 리더 · 투표 멤버 · 예비 멤버 · 관찰 노드(+ 위트니스). 멤버를 모르면(클러스터 읽기 없음) 위트니스만 */
function RoleCell({
  node,
  member,
  leader,
}: {
  node: Node;
  member?: Member;
  leader?: string | null;
}) {
  const { t } = useTranslation();
  // 위트니스는 늘 투표 멤버다 — 역할 대신 "투표 전용 노드" 한 낱말(줄이 두 줄로 늘지 않게)
  if (node.spec.witness) {
    return <span className="whitespace-nowrap">{t("dashboard.witness")}</span>;
  }
  if (!member) {
    return <span className="text-muted-foreground">—</span>;
  }
  return (
    <span className="whitespace-nowrap">
      {member.id === leader ? t("cluster.leader") : t(`cluster.${member.role}`)}
    </span>
  );
}

export function NodesPage() {
  const { t } = useTranslation();
  const nodes = useList("node");
  const vms = useList("vm");
  const perms = usePermissions();
  // 멤버·리더·온라인은 감시할 수 없으므로 10초마다 다시 읽는다(옛 클러스터 화면과 같은 질의). 루트 `cluster.read`가 없으면
  // 묻지 않는다(403을 되풀이하지 않게 — 역할·클러스터 주소 열은 "—")
  const cluster = useCluster(perms.has("cluster.read"));
  const members = new Map((cluster.data?.members ?? []).map((m) => [m.id, m]));
  // 아직 Node가 없는 멤버(합류 중 — 노드가 등록하기 전): 표의 줄이 될 수 없어 머리 아래 한 줄로 알린다(리뷰 1)
  const joining =
    nodes.data && cluster.data
      ? (cluster.data.members ?? []).filter((m) => !nodes.data.some((n) => n.id === m.id))
      : [];
  const ceph = useCeph();
  // CPU·메모리 사용 열: 홈 노드 카드와 같은 5초 지표(`/metrics/nodes`, 루트 `cluster.read`)
  const live = useNodeLive(perms.has("cluster.read"));
  const addNode = useAddNode();
  // 전용 CPU·hugepages 열(계획 64)은 한 번 읽는다(루트 `cluster.read`).
  const usage = useTopologyUsage(perms.has("cluster.read"));
  const usageOf = (node: Node) => usage.data?.nodes.find((n) => n.node === node.name);
  // 중앙 역할을 알린 노드가 있을 때만 `GET /sdn`으로 남은 중앙 DB인지 본다(리뷰 2 웹 I-3). 모든 노드가 `sdn-builtin`을 알면
  // 자동 설치 기록(칩)도 본다(계획 92-4).
  const sdn = useSdn(
    false,
    perms.reads("sdn") &&
      (!!nodes.data?.some((n) => n.status.sdn?.central) || sdnBuiltin(nodes.data)),
  );
  const strays = strayNodes(sdn.data);
  // 전원 단계(계획 93-7): 모든 노드가 `dpm`을 알고 유지보수 노드가 있을 때만 `GET /dpm`을 묻는다
  const phases = usePowerPhases(nodes.data);
  // 호스트 신뢰(계획 105): 위트니스 아닌 모든 노드가 `host-trust`를 알 때만 묻고, 모드가 off면 열이 없다
  const trust = useNodeTrustList(trustCapable(nodes.data));
  const trustOf = new Map((trust.data?.items ?? []).map((v) => [v.id, v]));
  const actions = useNodeActions();
  const [showingUpdates, setShowingUpdates] = useState<Node | null>(null);
  const [showingInterfaces, setShowingInterfaces] = useState<Node | null>(null);
  // 셀 단추에서 연 대화상자를 닫으면 그 단추로 포커스를 돌린다(메뉴는 `actions.trigger`).
  const trigger = actions.trigger;
  const rememberTrigger = actions.rememberTrigger;
  /** 줄 동작(`RowActions`)의 단추를 누르면 그 단추를 기억한다 — 메뉴 항목이 연 대화상자가 닫히면 ⋯로 돌아간다 */
  const rememberButton = (e: React.SyntheticEvent) => {
    const button = (e.target as HTMLElement).closest("button");
    if (button) {
      actions.remember(button);
    }
  };
  const state = useTableState("nodes");

  const columns: Column<Node>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (node) => node.name,
      className: "font-medium whitespace-nowrap",
      cell: (node) => (
        <>
          {/* 긴 호스트 이름은 말줄임(올리면 전체) — VM 목록과 같다. 좁은 화면에서 표가 가로로 밀리지 않게 */}
          <Link
            to={`/nodes/${encodeURIComponent(node.name)}`}
            title={node.name}
            className="inline-block max-w-28 truncate align-bottom xl:max-w-32 underline-offset-4 hover:underline"
          >
            {node.name}
          </Link>
          {node.id === cluster.data?.node && (
            <>
              {" "}
              <ThisNode />
            </>
          )}
        </>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (node) => (node.status.online ? (node.spec.maintenance ? 1 : 2) : 0),
      // 칩 하나(오프라인·얼림 > 유지보수 > 온라인)를 고정 폭 자리에 — 상태가 바뀌어도 열이 움직이지 않는다. 리더는 얼린 노드의 HA
      // VM을 옮기지 않는다(돌아오면 그 노드에서 켠다).
      // 전원 단계(계획 93-7): 대기·깨우는 중인 노드는 꺼진 것이 뜻한 바라 오프라인 칩 대신 단계 칩, 그 밖의 단계는 옆에 덧붙인다
      cell: (node) => {
        const phase = phases.get(node.id)?.phase;
        if (phase === "standby" || phase === "waking") return <PhaseChip phase={phase} />;
        return (
          <>
            <NodeStateSlot node={node} />
            {phase && (
              <>
                {" "}
                <PhaseChip phase={phase} />
              </>
            )}
          </>
        );
      },
    },
    {
      id: "role",
      header: t("cluster.role"),
      priority: 3.25,
      value: (node) =>
        node.id === cluster.data?.leader ? 0 : (members.get(node.id)?.voter ?? false) ? 1 : 2,
      cell: (node) => (
        <RoleCell node={node} member={members.get(node.id)} leader={cluster.data?.leader} />
      ),
    },
    {
      id: "cpu-use",
      header: t("nodes.cpuUse"),
      value: (node) => nodeNow(live.data, node)?.cpu ?? -1,
      cell: (node) => {
        const now = nodeNow(live.data, node);
        return now?.cpu != null ? (
          <UsageBar label={`${node.name} ${t("nodes.cpuUse")}`} value={now.cpu} total={100} />
        ) : (
          <span className="text-muted-foreground">—</span>
        );
      },
    },
    {
      id: "memory-use",
      header: t("nodes.memoryUse"),
      value: (node) => {
        const now = nodeNow(live.data, node);
        return now?.memUsed != null && now.memTotal ? now.memUsed / now.memTotal : -1;
      },
      cell: (node) => {
        const now = nodeNow(live.data, node);
        return now?.memUsed != null && now.memTotal ? (
          <UsageBar
            label={`${node.name} ${t("nodes.memoryUse")}`}
            value={now.memUsed}
            total={now.memTotal}
            text={usedOfText(now.memUsed, now.memTotal)}
          />
        ) : (
          <span className="text-muted-foreground">—</span>
        );
      },
    },
    {
      id: "vms",
      header: t("nodes.vms"),
      numeric: true,
      value: (node) => (vms.isSuccess ? vmCount(node, vms.data) : -1),
      // VM 목록을 다 읽기 전에는 모른다.
      cell: (node) => (vms.isSuccess ? vmCount(node, vms.data) : "—"),
    },
    ...(trust.data && trust.data.mode !== "off"
      ? [
          {
            id: "trust",
            header: t("nodes.trust.column"),
            priority: 2,
            value: (node: Node) => trustOf.get(node.id)?.verdict ?? "",
            cell: (node: Node) => {
              const view = trustOf.get(node.id);
              return view ? (
                <StatusChip
                  tone={VERDICT_TONE[view.verdict]}
                  hint={
                    view.verdict !== "trusted" && (
                      <>
                        {view.reason} {stateHint(`trust.${view.verdict}`)}
                      </>
                    )
                  }
                >
                  {t(`nodes.trust.verdict.${view.verdict}`)}
                </StatusChip>
              ) : (
                <span className="text-muted-foreground">—</span>
              );
            },
          } satisfies Column<Node>,
        ]
      : []),
    // GPU 칩(계획 94-8b, `2× A100 · MIG`)은 GPU를 알린 노드가 하나라도 있을 때만 열로 — 없는 클러스터는 계획 94 전과 같은 표
    ...(nodes.data?.some((n) => nodeGpuChip(n) !== "")
      ? [
          {
            id: "gpu",
            header: t("vms.gpu"),
            priority: 3.5,
            value: nodeGpuChip,
            cell: (node: Node) => {
              const chip = nodeGpuChip(node);
              return chip ? (
                <Badge variant="outline" className="whitespace-nowrap">
                  {chip}
                </Badge>
              ) : (
                <span className="text-muted-foreground">—</span>
              );
            },
          } satisfies Column<Node>,
        ]
      : []),
    {
      id: "cluster-address",
      header: t("cluster.clusterAddress"),
      className: "font-mono text-xs",
      priority: 5,
      value: (node) => members.get(node.id)?.cluster_address ?? "",
      cell: (node) => {
        const m = members.get(node.id);
        return m ? (
          <>
            {m.cluster_address}
            {/* 둘째 링크부터(넘어갈 링크)는 우선 링크 아래 작게 */}
            {m.cluster_addresses.slice(1).map((link) => (
              <div key={link} className="text-muted-foreground">
                {link}
              </div>
            ))}
          </>
        ) : (
          "—"
        );
      },
    },
    {
      id: "address",
      header: t("nodes.address"),
      value: (node) => node.spec.address,
      className: "font-mono text-xs",
      // 노드 상세 머리의 사실 줄에 있다 — 목록에서는 펼침에만
      priority: 4,
      cell: (node) => node.spec.address,
    },
    {
      id: "version",
      header: t("nodes.version"),
      className: "font-mono text-xs",
      priority: 3.5,
      // 옛 버전으로 등록한 노드는 모른다.
      cell: (node) => node.status.version ?? "—",
    },
    {
      id: "updates",
      header: t("nodes.updates.column"),
      priority: 4,
      // 업데이트를 확인하지 않는 노드(위트니스, 꺼 둔 노드)는 `updates`가 없다.
      cell: (node) =>
        node.status.updates ? (
          <Button
            variant="ghost"
            size="sm"
            aria-label={t("nodes.updates.open", {
              name: node.name,
              state: updatesState(t, node.status.updates),
            })}
            onPointerDown={rememberTrigger}
            onKeyDown={rememberTrigger}
            onClick={() => setShowingUpdates(node)}
          >
            <UpdatesBadge updates={node.status.updates} />
          </Button>
        ) : (
          "—"
        ),
    },
    {
      id: "underlay",
      header: t("nodes.underlay"),
      className: "font-mono text-xs",
      priority: 4,
      // VXLAN 패킷을 주고받는 주소. 위트니스와 정하지 못한 노드는 없다.
      cell: (node) => node.status.underlay ?? "—",
    },
    {
      id: "hypervisor",
      header: t("nodes.hypervisor"),
      priority: 4,
      cell: (node) => (
        <>
          {node.status.hypervisor}
          {/* 실행 중 vCPU·메모리 핫플러그. 디스크·NIC는 이 기록이 있는 모든 노드가 한다. 옛 노드·위트니스는 없다. */}
          {node.status.hotplug && (
            <span className="block text-xs text-muted-foreground">
              {t("nodes.hotplug", {
                cpu: t(node.status.hotplug.cpu ? "nodes.yes" : "nodes.no"),
                memory: t(node.status.hotplug.memory ? "nodes.yes" : "nodes.no"),
              })}
            </span>
          )}
          {/* KVM 노드가 /dev/vhost-net을 열 수 있으면(계획 139-1). 없으면 QEMU가 패킷을 나른다. */}
          {node.status.vhost_net && (
            <span className="block text-xs text-muted-foreground">{t("nodes.vhostNet")}</span>
          )}
        </>
      ),
    },
    {
      id: "arch",
      header: t("nodes.arch"),
      priority: 4,
      // 옛 버전으로 등록한 노드는 모른다.
      cell: (node) => node.status.arch ?? "—",
    },
    {
      id: "firmware",
      header: t("nodes.firmware"),
      priority: 4,
      // TPM·Secure Boot 능력. 옛 노드는 알리지 않고(모름), 위트니스는 VM을 돌리지 않는다. 아래 줄은 VM QEMU의 격리(계획 98).
      cell: (node) =>
        node.spec.witness ? (
          "—"
        ) : (
          <>
            {node.status.firmware_caps ? (
              t("nodes.firmwareCaps", {
                tpm: t(node.status.firmware_caps.tpm ? "nodes.yes" : "nodes.no"),
                secureBoot: t(node.status.firmware_caps.secure_boot ? "nodes.yes" : "nodes.no"),
              })
            ) : (
              <span className="text-muted-foreground">{t("nodes.firmwareUnknown")}</span>
            )}
            {node.status.qemu_isolation?.error ? (
              <span className="block text-xs text-destructive">
                {t("nodes.qemuIsolationError", { error: node.status.qemu_isolation.error })}
              </span>
            ) : (
              node.status.qemu_isolation && (
                <span className="block text-xs text-muted-foreground">
                  {t("nodes.qemuIsolation", {
                    seccomp: t(node.status.qemu_isolation.seccomp ? "nodes.yes" : "nodes.no"),
                    user: node.status.qemu_isolation.user ?? "root",
                  })}
                  {/* SELinux 노드만(계획 98-6): 가르면 "예", 가를 수 없으면 까닭 */}
                  {node.status.qemu_isolation.mcs
                    ? t("nodes.qemuIsolationSelinux")
                    : node.status.qemu_isolation.mcs_error &&
                      t("nodes.qemuIsolationSelinuxOff", {
                        error: node.status.qemu_isolation.mcs_error,
                      })}
                </span>
              )
            )}
            {/* 부채널·메모리(계획 99): 새 노드만 알린다 */}
            {node.status.qemu_isolation?.core_scheduling && (
              <span className="block text-xs text-muted-foreground">
                {t("nodes.qemuIsolationMemory", {
                  core: t(`nodes.coreScheduling_${node.status.qemu_isolation.core_scheduling}`),
                  ksm: t(node.status.qemu_isolation.ksm ? "nodes.yes" : "nodes.no"),
                  fpr: t(node.status.qemu_isolation.free_page_reporting ? "nodes.yes" : "nodes.no"),
                })}
              </span>
            )}
            {/* 디스크 암호화 키(계획 103): 가진 KEK 수와 받지 못한 공급자의 까닭. 공급자가 있을 때만 알린다. */}
            <CryptoLines node={node} />
          </>
        ),
    },
    {
      id: "fencing",
      header: t("nodes.fencing"),
      priority: 5,
      // 펜싱이 꺼진 노드(위트니스 포함)는 HA VM을 돌리지 않는다.
      cell: (node) => (
        <>
          {node.status.ha ? (
            <>
              {t(`nodes.fencingMode.${node.status.ha.fencing}`)}
              {/* `[ha] profile`이 정한, 리더가 이 노드의 HA VM을 옮기기까지의 시간 */}
              <span className="block text-xs text-muted-foreground">
                {t("nodes.recoverAfter", { secs: node.status.ha.recover_after_secs })}
              </span>
            </>
          ) : (
            "—"
          )}
          {/* 이웃 노드가 이 노드의 BMC·명령으로 전원을 읽지 못했다. */}
          {node.status.fence_check?.error && (
            <>
              <Badge variant="destructive">{t("nodes.fenceUnreachable")}</Badge>
              {/* 읽지 못한 까닭: 마우스로만 보이는 title 대신 글로(계획 77-1 리뷰 I5) */}
              <TaskErrorText
                text={node.status.fence_check.error}
                subject={node.name}
                className="mt-0.5"
              />
            </>
          )}
        </>
      ),
    },
    {
      id: "checks",
      header: t("nodes.checks"),
      priority: 3.5,
      // HA 검사를 하지 않는 노드(위트니스, 옛 버전)는 결과도 인터페이스도 없다.
      cell: (node) =>
        (node.status.checks ?? []).length > 0 || (node.status.interfaces ?? []).length > 0 ? (
          <Button
            variant="ghost"
            size="sm"
            aria-label={t("nodes.interfaces.open", {
              name: node.name,
              state: checksState(t, node),
            })}
            onPointerDown={rememberTrigger}
            onKeyDown={rememberTrigger}
            onClick={() => setShowingInterfaces(node)}
          >
            {(node.status.checks ?? []).length > 0 ? <ChecksBadge node={node} /> : "—"}
          </Button>
        ) : (
          "—"
        ),
    },
    {
      id: "cpus",
      header: t("nodes.cpus"),
      value: (node) => node.status.cpus,
      priority: 4,
      cell: (node) => node.status.cpus,
    },
    {
      id: "memory",
      header: t("nodes.memory"),
      value: (node) => node.status.memory_mib,
      priority: 4,
      cell: (node) => formatCapacity(node.status.memory_mib),
    },
    {
      id: "dedicated",
      header: t("numa.columns.dedicated"),
      priority: 4,
      value: (node) => usageOf(node)?.dedicated_used ?? -1,
      // 고정할 수 없거나(macOS·위트니스·옛 노드) 전용 CPU가 없는 노드는 비어 있다.
      cell: (node) => {
        const u = usageOf(node);
        return u && u.dedicated_total > 0
          ? t("numa.node.usedOf", { used: u.dedicated_used, total: u.dedicated_total })
          : "—";
      },
    },
    {
      id: "hugepages",
      header: t("numa.columns.hugepages"),
      priority: 4,
      cell: (node) => {
        const pools = usageOf(node)?.hugepages ?? [];
        return pools.length === 0
          ? "—"
          : pools.map((p) => (
              <span key={p.size} className="block">
                {t("numa.columns.pages", {
                  size: p.size,
                  used: formatMib(p.used_mib),
                  total: formatMib(p.total_mib),
                })}
              </span>
            ));
      },
    },
    {
      id: "sdn",
      header: t("nodes.sdn"),
      priority: 4,
      // OVN chassis 상태와 중앙이면 NB Raft 역할(계획 65). SDN을 세우지 않은 노드는 없다.
      cell: (node) => (
        <NodeSdnCell
          sdn={node.status.sdn}
          stray={strays.has(node.id)}
          auto={autoRecord(sdn.data, node.id)}
        />
      ),
    },
    {
      id: "bridges",
      header: t("nodes.bridges"),
      className: "font-mono text-xs",
      priority: 4,
      cell: (node) => node.status.bridges.map((b) => b.name).join(", ") || "—",
    },
    {
      id: "pools",
      header: t("nodes.pools"),
      priority: 4,
      cell: (node) =>
        Object.keys(node.status.pools).length === 0
          ? "—"
          : Object.entries(node.status.pools)
              .sort(([a], [b]) => a.localeCompare(b))
              .map(([name, state]) => (
                <PoolStatus key={name} name={name} state={state} offline={!node.status.online} />
              )),
    },
    {
      id: "labels",
      header: t("nodes.labels"),
      className: "font-mono text-xs",
      priority: 4,
      // 배치 규칙의 노드 태그(`zone=rack-a`)가 보는 레이블
      cell: (node) => labelText(node.labels) || "—",
    },
    {
      id: "replicas",
      header: t("nodes.replicas"),
      priority: 4,
      // 그 노드가 대상인 복제(VM 목록으로 센다)
      cell: (node) => (vms.isSuccess ? <ReplicasCell node={node} vms={vms.data} /> : "—"),
    },
    {
      id: "ceph",
      header: t("nodes.ceph"),
      className: "font-mono text-xs",
      priority: 4,
      // 관리 Ceph에서 이 노드가 맡은 데몬(mon·mgr·osd)
      cell: (node) => cephRoles(ceph.data, node.id).join(", ") || "—",
    },
  ];
  // 루트 admin이나 유지보수를 위임받은 사람(계획 101 — 그 노드의 `node.maintain`). 줄마다 권한대로 보인다.
  if (actions.write || perms.anywhere("node.maintain")) {
    columns.push({
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      // 주 동작 "유지보수"(유지보수 중이면 "유지보수 끝") + ⋯(비우기·업데이트·인터페이스·디스크·레이블·펜스·얼림 풀기·제거).
      // 메뉴에서 연 대화상자가 닫히면 그 줄의 단추로 포커스를 돌린다(`actions.trigger`).
      cell: (node) =>
        (actions.write || actions.maintains(node)) && (
          <span onPointerDownCapture={rememberButton} onKeyDownCapture={rememberButton}>
            <RowActions
              name={node.name}
              primary={{
                id: "maintenance",
                label: t(
                  node.spec.maintenance ? "nodes.maintenance.end" : "nodes.maintenance.short",
                ),
                onSelect: (el) => {
                  actions.remember(el);
                  actions.toggleMaintenance(node);
                },
              }}
              menu={actions.items(node, { maintenance: false })}
            />
          </span>
        ),
    });
  }
  const voters = (cluster.data?.members ?? []).filter((m) => m.voter);
  const quorum = cluster.data && voters.length > 0 && (
    // 과반 그림·역할 설명(옛 클러스터 화면의 그림과 문단)은 도움말 서랍에(계획 85-4)
    <button
      type="button"
      onClick={() =>
        openHelp({
          topic: "cluster.page",
          label: t("nodes.quorumHelp"),
          line: t("help.cluster.intro"),
        })
      }
      className="rounded text-sm text-muted-foreground underline decoration-dotted underline-offset-4 outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
    >
      {t("nodes.quorum", {
        name: cluster.data.name,
        up: voters.filter((m) => m.online).length,
        total: voters.length,
      })}
    </button>
  );

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="nodes-title"
        nav="/nodes"
        badge={quorum}
        help="nodes"
        intro={t("help.nodes.intro")}
        actions={addNode.button}
      />
      {joining.length > 0 && (
        <p role="status" className="text-sm text-muted-foreground">
          {t("nodes.joining", {
            count: joining.length,
            names: joining.map((m) => m.name || m.id.slice(-8)).join(", "),
          })}
        </p>
      )}
      <DataTable
        id="nodes"
        rows={nodes.data ?? []}
        columns={columns}
        rowId={(node) => node.id}
        rowName={(node) => node.name}
        query={nodes}
        empty={t("dashboard.noNodes")}
        labelledBy="nodes-title"
        state={state}
        search={(node) => `${node.name} ${node.spec.address}`}
        rowHref={(node) => `/nodes/${encodeURIComponent(node.name)}`}
        peek={(node) => (
          <NodePeek node={node} vms={vms.isSuccess ? vmCount(node, vms.data) : undefined} />
        )}
        // 넓은 창: 줄을 누르면 목록 옆에 상세 판(계획 110-6)
        dock
        keys
      />
      {showingUpdates && (
        <NodeUpdatesDialog
          node={showingUpdates}
          returnFocus={trigger}
          onClose={() => setShowingUpdates(null)}
        />
      )}
      {showingInterfaces && (
        <NodeInterfacesDialog
          node={showingInterfaces}
          returnFocus={trigger}
          onClose={() => setShowingInterfaces(null)}
        />
      )}
      {actions.dialogs}
      {addNode.dialogs}
    </div>
  );
}

/** 노드의 디스크 암호화 키 줄(계획 103 — `status.crypto`): 준비된 KEK 수, 받지 못한 공급자마다 까닭(빨강) */
function CryptoLines({ node }: { node: Node }) {
  const { t } = useTranslation();
  const crypto = node.status.crypto;
  if (!crypto) {
    return null;
  }
  return (
    <>
      {(crypto.ready_keks?.length ?? 0) > 0 && (
        <span className="block text-xs text-muted-foreground">
          {t("encryption.nodeReady", { count: crypto.ready_keks?.length ?? 0 })}
        </span>
      )}
      {(crypto.provider_errors ?? []).map((e) => (
        <span key={e.provider} className="block text-xs text-destructive">
          {t("encryption.nodeError", { provider: e.provider, error: e.error })}
        </span>
      ))}
    </>
  );
}
