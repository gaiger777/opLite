import { lazy, Suspense, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, Navigate, useLocation, useParams, useSearchParams } from "react-router";

import { useList } from "@/api/live";
import { useApiScope } from "@/api/client";
import { useTaskIndex } from "@/api/taskIndex";
import type { Node, Vm } from "@/api/types";
import { objectTarget, type Privilege } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { MetricCharts } from "@/charts/MetricChart";
import { NODE_CHARTS, useNodeHistory } from "@/charts/metrics";
import { NodePressure } from "@/charts/Pressure";
import { RangePicker } from "@/charts/RangePicker";
import { useTimeRange } from "@/charts/useTimeRange";
import { DetailTabsList } from "@/components/DetailTabsList";
import { ListPending } from "@/components/ListPending";
import { useRows } from "@/components/Pager";
import { NodeCpuSection } from "@/cpu/NodeCpuSection";
import { NodeGpuTab } from "@/gpu/tabs";
import { useConfigMenu } from "@/declarative/ConfigMenu";
import { NodeTopologySection } from "@/numa/NodeTopologySection";
import { TableMessage } from "@/components/TableMessage";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Tabs, TabsContent } from "@/components/ui/tabs";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatMib } from "@/lib/format";
import { NodeHeader } from "@/nodes/NodeHeader";
import { NodeOverview, useNodeTasks, vmsOn } from "@/nodes/NodeOverview";
import { NodeDhcpSection } from "@/nodes/NodeDhcpSection";
import { NodeSdnSection } from "@/nodes/NodeSdnSection";
import { hasSecurityTab, NodeSecurityTab } from "@/nodes/NodeSecurity";
import { TaskTable } from "@/tasks/TaskTable";
import { BULK_PRIVILEGE, bulkPossible } from "@/vms/bulk";
import { VmBulkDialog } from "@/vms/VmBulkDialog";
import { ftCopyCells } from "@/vms/ft/copyRow";
import { ftCopyNode } from "@/vms/ft/model";
import { vcpus } from "@/vms/vcpus";
import { VmPhaseBadge } from "@/vms/VmPhaseBadge";

/**
 * 노드 상세(`/nodes/:name`, 계획 85-4 틀 T2): 머리(사실 한 줄) 아래 탭 — VM 상세와 같은 차례로 개요 · 모니터 · 하드웨어(부품
 * 건강, 계획 82) · CPU(계획 63) · NUMA(계획 64) · 네트워크(SDN, 계획 66) · 보안(계획 105·170) · VM · 기록(작업·변경 기록).
 */
export function NodeDetailPage() {
  const { t } = useTranslation();
  const { name = "" } = useParams();
  const location = useLocation();
  const nodes = useList("node");
  const vms = useList("vm");
  // 옛 탭 주소(`?tab=metrics`)는 새 탭으로 넘긴다 — 저장해 둔 링크·작업 알림이 그대로 열린다
  const moved = legacyTab(location.search);
  if (moved !== null) {
    return (
      <Navigate replace to={{ pathname: location.pathname, search: moved, hash: location.hash }} />
    );
  }
  if (!nodes.data) {
    return <ListPending error={nodes.error} />;
  }
  const node = nodes.data.find((n) => n.name === name);
  if (!node) {
    return (
      <div className="flex flex-col items-start gap-2">
        <h1 className="text-xl font-semibold">{t("nodes.notFound", { name })}</h1>
        <Link to="/nodes" className="text-sm underline">
          {t("nodes.backToList")}
        </Link>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-4">
      <NodeHeader node={node} vms={vms.data ? vmsOn(node, vms.data).length : undefined} />
      <NodeTabs node={node} />
    </div>
  );
}

export const NODE_TABS = [
  "overview",
  "monitor",
  "hardware",
  "cpu",
  "numa",
  "network",
  "security",
  "logs",
  "vms",
  "history",
] as const;

/** 원격 들어가기(계획 90-4 — `fleet/remoteRoutes.ts`)의 탭: CPU·NUMA·네트워크·로그 탭은 중계 허용 목록 밖의 경로를 읽는다 */
const REMOTE_NODE_TABS: readonly (typeof NODE_TABS)[number][] = [
  "overview",
  "monitor",
  "hardware",
  "vms",
  "history",
];

/** 옛 탭 값 → 새 탭(계획 85-4 전의 `metrics`) */
const MOVED: Record<string, (typeof NODE_TABS)[number]> = { metrics: "monitor" };

/** 옛 `?tab=` 주소가 갈 쿼리(`?tab=monitor&range=…`). 넘길 것이 없으면 `null` */
export function legacyTab(search: string): string | null {
  const params = new URLSearchParams(search);
  const to = MOVED[params.get("tab") ?? ""];
  if (!to) {
    return null;
  }
  params.set("tab", to);
  return `?${params.toString()}`;
}

/** 하드웨어 탭(계획 82-6 — 부품 건강·BMC)은 늦게 읽는 조각이다(문구도 그때 받는다). */
// USB 장치(계획 187)는 문구와 함께 따로 받는다.
const NodeUsbSection = lazy(async () => {
  const [section] = await Promise.all([
    import("@/usb/NodeUsbSection"),
    import("@/usb/strings").then((x) => x.loadUsbStrings()),
  ]);
  return section;
});
// FC 포트(계획 189)의 문구는 SAN 묶음에 있다.
const NodeFcSection = lazy(async () => {
  const [section] = await Promise.all([
    import("@/storage/NodeFcSection"),
    import("@/storage/sanStrings").then((x) => x.loadSanStrings()),
  ]);
  return section;
});
const HardwareTab = lazy(async () => {
  const [m] = await Promise.all([
    import("@/hardware/HardwareTab"),
    import("@/hardware/strings").then((s) => s.loadHardwareStrings()),
  ]);
  return { default: m.HardwareTab };
});

/** 로그 탭(계획 138-1)도 늦게 읽는 조각이다(문구도 그때 받는다). */
const NodeLogsTab = lazy(async () => {
  const [m] = await Promise.all([
    import("@/nodeLogs/NodeLogsTab"),
    import("@/nodeLogs/strings").then((s) => s.loadNodeLogsStrings()),
  ]);
  return { default: m.NodeLogsTab };
});

/**
 * 탭은 주소 `?tab=`에 둔다. 닫힌 탭은 그리지 않으므로 하드웨어 탭의 10초 폴링은 그 탭이 열려 있을 때만 돈다. 위트니스는 VM을
 * 돌리지 않아 하드웨어·CPU·NUMA·VM 탭이 뜻이 없지만 탭 자리는 같게 둔다(각 탭이 까닭을 말한다).
 */
function NodeTabs({ node }: { node: Node }) {
  const { t } = useTranslation();
  const [params, setParams] = useSearchParams();
  // 원격 들어가기(계획 90-4)에서는 중계 허용 목록 밖을 읽는 탭(CPU·NUMA·네트워크)이 없다
  const local = useApiScope() === null;
  // 로그 탭(계획 138-1)은 노드 설정을 바꿀 수 있는 사람(루트 `cluster.admin`)만 — 다른 사용자의 VM 이름·IP가 섞인다
  const admin = usePermissions().has("cluster.admin");
  const base = (local ? NODE_TABS : NODE_TABS.filter((id) => REMOTE_NODE_TABS.includes(id))).filter(
    (id) => (id !== "logs" || admin) && (id !== "security" || hasSecurityTab(node)),
  );
  // GPU 탭(계획 94-8a)은 노드가 GPU를 알릴 때만 하드웨어 뒤에 있다(원격 들어가기는 중계 허용 목록 밖이라 없다)
  const tabs: readonly string[] =
    local && node.status.gpus
      ? base.flatMap((id) => (id === "hardware" ? [id, "gpu"] : [id]))
      : base;
  const tab = tabs.find((id) => id === params.get("tab")) ?? "overview";
  const select = (value: string) =>
    setParams(
      (p) => {
        if (value === "overview") p.delete("tab");
        else p.set("tab", value);
        return p;
      },
      { replace: true },
    );
  return (
    <Tabs value={tab} onValueChange={select}>
      {/* 휴대폰에서는 앞의 탭 5개까지 + "더 보기"(탭 여덟이 옆으로 밀리던 것 — 계획 85-8) */}
      <DetailTabsList
        tabs={tabs.map((id) => ({ id, label: t(`nodes.tab.${id}`) }))}
        value={tab}
        onSelect={select}
      />
      <TabsContent value="overview">
        <NodeOverview node={node} />
      </TabsContent>
      <TabsContent value="monitor">
        <NodeMetrics node={node} />
      </TabsContent>
      <TabsContent value="hardware" className="flex flex-col gap-6">
        <Suspense fallback={<ListPending error={null} />}>
          <HardwareTab node={node} />
          {(node.status.san?.fc ?? []).length > 0 && <NodeFcSection node={node} />}
          <NodeUsbSection node={node} />
        </Suspense>
      </TabsContent>
      {tabs.includes("gpu") && (
        <TabsContent value="gpu">
          <Suspense fallback={<ListPending error={null} />}>
            <NodeGpuTab node={node} />
          </Suspense>
        </TabsContent>
      )}
      <TabsContent value="cpu">
        <NodeCpuSection node={node} />
      </TabsContent>
      <TabsContent value="numa">
        <NodeTopologySection node={node} />
      </TabsContent>
      <TabsContent value="network" className="flex flex-col gap-6">
        <NodeSdnSection node={node} />
        <NodeDhcpSection node={node} />
      </TabsContent>
      {tabs.includes("security") && (
        <TabsContent value="security">
          <NodeSecurityTab node={node} />
        </TabsContent>
      )}
      {tabs.includes("logs") && (
        <TabsContent value="logs">
          <Suspense fallback={<ListPending error={null} />}>
            <NodeLogsTab node={node} />
          </Suspense>
        </TabsContent>
      )}
      <TabsContent value="vms">
        <NodeVms node={node} />
      </TabsContent>
      <TabsContent value="history">
        <NodeHistory node={node} />
      </TabsContent>
    </Tabs>
  );
}

function NodeMetrics({ node }: { node: Node }) {
  const { t } = useTranslation();
  const [range, setRange] = useTimeRange();
  // 위트니스는 지표를 기록하지 않는다(API도 409).
  const history = useNodeHistory(node.id, range, !node.spec.witness);
  return (
    <section aria-labelledby="node-metrics" className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="node-metrics" className="font-medium">
          {t("metrics.title")}
        </h2>
        {!node.spec.witness && <RangePicker value={range} onChange={setRange} />}
      </div>
      {node.spec.witness ? (
        <p className="text-sm text-muted-foreground">{t("metrics.witness")}</p>
      ) : (
        <>
          <NodePressure node={node.name} />
          <MetricCharts
            specs={NODE_CHARTS}
            series={history.data}
            range={range}
            query={history}
            wide
          />
        </>
      )}
    </section>
  );
}

/**
 * VM 탭: 이 노드의 VM. 옮길 권한이 있으면 VM을 골라(모두 고르기 포함) 한 번에 다른 노드로 옮긴다(계획 148). 옮기기는 VM 목록의
 * 일괄 대화상자 그대로다(대상 노드 목록에서 이 노드는 뺀다). 노드를 유지보수로 두지는 않는다.
 */
function NodeVms({ node }: { node: Node }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const vms = useList("vm");
  const nodes = useList("node");
  const tasks = useTaskIndex();
  const here = vmsOn(node, vms.data ?? []);
  // 다른 노드에서 도는 이중화 VM의 Secondary도 이 노드의 자원을 쓴다. 옮기기의 대상은 아니다.
  const copies = (vms.data ?? []).filter((vm) => ftCopyNode(vm) === node.id);
  // 고른 VM은 id로만 둔다. 이 노드를 떠난 VM은 고른 것에서 빠진다.
  const [selected, setSelected] = useState<ReadonlySet<string>>(() => new Set());
  const [bulk, setBulk] = useState<string[] | null>(null);
  const selectable = perms.anywhere(BULK_PRIVILEGE.migrate) && perms.reads("node");
  const chosen = here.filter((vm) => selected.has(vm.id));
  const allowed = (vm: Vm, privilege: Privilege) => perms.has(privilege, objectTarget("vm", vm));
  const ctx = { tasks, nodes: nodes.data ?? [], snapshotVms: new Set<string>(), allowed };
  // 대상 노드는 대화상자에서 고르므로 노드와 상관없는 까닭만 센다(VM 목록의 일괄 막대와 같다).
  const able = chosen.filter((vm) => bulkPossible(vm, "migrate", ctx)).length;
  const label = t("vms.bulk.action.migrate");
  const toggle = (vm: Vm, on: boolean) => {
    const next = new Set(selected);
    if (on) next.add(vm.id);
    else next.delete(vm.id);
    setSelected(next);
  };
  const { rows, pager } = useRows("node-vms", [...here, ...copies]);
  // 모두 고르기는 공용 표처럼 지금 페이지의 VM이다.
  const shown = rows.filter((vm) => !copies.includes(vm));
  const all = shown.length > 0 && shown.every((vm) => selected.has(vm.id));
  return (
    <section aria-labelledby="node-vms" className="flex flex-col gap-2">
      <h2 id="node-vms" className="font-medium">
        {t("nav.vms")}
      </h2>
      {selectable && (
        // 고른 수를 읽어 주는 곳은 늘 있어야 한다(고르기 전에는 화면에서 숨긴다 — 공용 표와 같다).
        <div
          role={chosen.length > 0 ? "region" : undefined}
          aria-label={chosen.length > 0 ? t("table.bulk") : undefined}
          className={
            chosen.length > 0
              ? "flex flex-wrap items-center gap-2 rounded-[10px] border border-brand/25 bg-brand-soft px-3 py-2 text-sm text-brand-fg"
              : "sr-only"
          }
        >
          <span aria-live="polite" className="font-medium">
            {chosen.length > 0 ? t("table.selected", { count: chosen.length }) : ""}
          </span>
          {chosen.length > 0 && (
            <Button
              size="sm"
              variant="outline"
              disabled={able === 0}
              aria-label={t("vms.bulk.button", {
                action: label,
                able,
                blocked: chosen.length - able,
              })}
              onClick={() => setBulk(chosen.map((vm) => vm.id))}
            >
              {label}
              <span aria-hidden className="text-xs tabular-nums opacity-70">
                {able}/{chosen.length}
              </span>
            </Button>
          )}
        </div>
      )}
      <Table aria-labelledby="node-vms">
        <TableHeader>
          <TableRow>
            {selectable && (
              <TableHead className="w-8">
                <Checkbox
                  aria-label={t("table.selectAll")}
                  checked={all || (chosen.length > 0 && "indeterminate")}
                  disabled={shown.length === 0}
                  onCheckedChange={(v) => {
                    const next = new Set(selected);
                    shown.forEach((vm) => (v === true ? next.add(vm.id) : next.delete(vm.id)));
                    setSelected(next);
                  }}
                />
              </TableHead>
            )}
            <TableHead>{t("common.name")}</TableHead>
            <TableHead>{t("common.state")}</TableHead>
            <TableHead>{t("vms.vcpus")}</TableHead>
            <TableHead>{t("vms.memory")}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {here.length === 0 && copies.length === 0 && (
            <TableMessage colSpan={selectable ? 5 : 4} query={vms} empty={t("nodes.noVms")} />
          )}
          {shown.map((vm) => (
            <TableRow key={vm.id} data-state={selected.has(vm.id) ? "selected" : undefined}>
              {selectable && (
                <TableCell>
                  <Checkbox
                    aria-label={t("table.select", { name: vm.name })}
                    checked={selected.has(vm.id)}
                    onCheckedChange={(v) => toggle(vm, v === true)}
                  />
                </TableCell>
              )}
              <TableCell className="font-medium">
                <Link
                  to={`/vms/${encodeURIComponent(vm.name)}`}
                  className="underline-offset-4 hover:underline"
                >
                  {vm.name}
                </Link>
              </TableCell>
              <TableCell>
                <VmPhaseBadge vm={vm} />
              </TableCell>
              <TableCell>{vcpus(vm)}</TableCell>
              <TableCell>{formatMib(vm.spec.memory_mib)}</TableCell>
            </TableRow>
          ))}
          {rows.slice(shown.length).map((vm) => {
            const cells = ftCopyCells(t, vm);
            return (
              <TableRow key={`${vm.id}-copy`} className="text-muted-foreground">
                {selectable && <TableCell />}
                <TableCell className="font-medium" title={t("vms.ftList.about")}>
                  <span className="inline-flex items-center gap-2">
                    <Link
                      to={`/vms/${encodeURIComponent(vm.name)}`}
                      className="underline-offset-4 hover:underline"
                    >
                      {vm.name}
                    </Link>
                    <Badge variant="outline">{t("vms.ftList.secondary")}</Badge>
                  </span>
                </TableCell>
                <TableCell>{cells.phase}</TableCell>
                <TableCell>{cells.cpu}</TableCell>
                <TableCell>{cells.memory}</TableCell>
              </TableRow>
            );
          })}
        </TableBody>
      </Table>
      {pager}
      {bulk && (
        <VmBulkDialog
          action="migrate"
          ids={bulk}
          source={node.id}
          onClose={() => setBulk(null)}
          onStarted={() => setSelected(new Set())}
        />
      )}
    </section>
  );
}

/** "기록" 탭(틀 T5): 이 노드의 작업(그 노드에서 돈 것과 그 노드가 대상인 것, 새것부터)과 "변경 기록" 서랍 */
function NodeHistory({ node }: { node: Node }) {
  const { t } = useTranslation();
  const mine = useNodeTasks(node);
  const config = useConfigMenu(
    useMemo(() => ({ kind: "node", id: node.id, name: node.name }), [node.id, node.name]),
  );
  return (
    <div className="flex flex-col gap-2 pt-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="node-tasks" className="text-[15px] font-semibold">
          {t("vms.history.tasks")}
        </h2>
        <Button variant="outline" size="sm" onClick={() => config.open("history")}>
          {t("vms.history.config")}
        </Button>
      </div>
      <TaskTable tasks={mine} labelledBy="node-tasks" />
      {config.host}
    </div>
  );
}
