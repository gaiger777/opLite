import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { Vm, Volume } from "@/api/types";
import { CopyButton } from "@/components/CopyButton";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { FactsLine } from "@/components/FactsLine";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { useFolderPaths } from "@/folders/useFolderPaths";
import {
  deleteCommand,
  type K8sCluster,
  PVC_LABEL,
  roleOf,
  SERVICE_LABEL,
} from "@/kubernetes/model";
import { type LoadBalancer, listenerName } from "@/lb/lb";
import { formatBytes, formatMib } from "@/lib/format";
import { VmPhaseBadge } from "@/vms/VmPhaseBadge";

const LINK = "underline-offset-4 hover:underline";

/** 긴 레이블 값(PVC·서비스 `<ns>/<이름>`)은 말줄임(전체는 풍선) — 서랍 안 표를 옆으로 밀지 않게 */
function Truncated({ text }: { text: string | undefined }) {
  return text ? (
    <span title={text} className="block max-w-56 truncate">
      {text}
    </span>
  ) : (
    "—"
  );
}

/**
 * k8s 클러스터 하나(설계 §12 T2 — 넓은 서랍, 주소 `?cluster=<이름>`): 노드 VM 표(역할·상태·노드·vCPU·메모리), PV 표(PVC 이름
 * 레이블·크기·풀·붙은 VM), 서비스 LB 표(서비스 이름·VIP·리스너)와 지우기 안내(관리 클러스터의 `kubectl delete cluster`). 읽기 전용 —
 * 이름은 각 화면으로 잇는다.
 */
export function ClusterDrawer({ cluster, onClose }: { cluster: K8sCluster; onClose(): void }) {
  const { t } = useTranslation();
  const nodes = useList("node");
  const vms = useList("vm");
  const folderPath = useFolderPaths();
  const nodeName = useMemo(() => new Map(nodes.data?.map((n) => [n.id, n.name])), [nodes.data]);
  // 볼륨을 디스크로 단 VM(이름) — 볼륨 화면과 같이 VM 스펙의 디스크로 본다
  const userOf = useMemo(() => {
    const users = new Map<string, Vm>();
    for (const vm of vms.data ?? []) {
      for (const disk of vm.spec.disks ?? []) {
        if (!users.has(disk.volume)) {
          users.set(disk.volume, vm);
        }
      }
    }
    return users;
  }, [vms.data]);
  const vmLink = (vm: Vm) => (
    <Link
      to={`/vms/${encodeURIComponent(vm.name)}`}
      title={vm.name}
      className={`block max-w-64 truncate ${LINK}`}
    >
      {vm.name}
    </Link>
  );

  const vmColumns: Column<Vm>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (vm) => vm.name,
      className: "font-medium",
      cell: vmLink,
    },
    {
      id: "role",
      header: t("kubernetes.drawer.role"),
      value: (vm) => roleOf(vm),
      cell: (vm) => t(`kubernetes.role.${roleOf(vm)}`),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (vm) => vm.status.phase,
      cell: (vm) => <VmPhaseBadge vm={vm} />,
    },
    {
      id: "node",
      header: t("common.node"),
      cell: (vm) => {
        const id = vm.status.node ?? vm.spec.node;
        return id ? (nodeName.get(id) ?? id.slice(-8)) : "—";
      },
    },
    {
      id: "vcpus",
      header: t("vms.vcpus"),
      numeric: true,
      priority: 2,
      cell: (vm) => (vm.spec.cpu.sockets ?? 1) * vm.spec.cpu.cores,
    },
    {
      id: "memory",
      header: t("vms.memory"),
      numeric: true,
      priority: 2,
      cell: (vm) => formatMib(vm.spec.memory_mib),
    },
  ];

  const pvColumns: Column<Volume>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (v) => v.name,
      className: "font-medium",
      cell: (v) => (
        <Link
          to={`/volumes?q=${encodeURIComponent(v.name)}`}
          title={v.name}
          className={`block max-w-48 truncate ${LINK}`}
        >
          {v.name}
        </Link>
      ),
    },
    {
      id: "pvc",
      header: t("kubernetes.drawer.pvc"),
      value: (v) => v.labels?.[PVC_LABEL] ?? "",
      cell: (v) => <Truncated text={v.labels?.[PVC_LABEL]} />,
    },
    {
      id: "size",
      header: t("volumes.size"),
      numeric: true,
      value: (v) => v.spec.size_bytes,
      cell: (v) => formatBytes(v.spec.size_bytes),
    },
    {
      id: "pool",
      header: t("volumes.pool"),
      priority: 3.5,
      cell: (v) => v.spec.pool,
    },
    {
      id: "vm",
      header: t("kubernetes.drawer.attachedTo"),
      cell: (v) => {
        const vm = userOf.get(v.name);
        return vm ? vmLink(vm) : "—";
      },
    },
    {
      id: "state",
      header: t("common.state"),
      priority: 3.5,
      cell: (v) => (
        <StatusChip
          tone={v.status.phase === "ready" ? "success" : "info"}
          busy={v.status.phase !== "ready"}
        >
          {t(`volumes.phase.${v.status.phase}`)}
        </StatusChip>
      ),
    },
  ];

  const lbColumns: Column<LoadBalancer>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (l) => l.name,
      className: "font-medium",
      cell: (l) => (
        <Link
          to={`/load-balancers?open=${encodeURIComponent(l.id)}`}
          title={l.name}
          className={`block max-w-56 truncate ${LINK}`}
        >
          {l.name}
        </Link>
      ),
    },
    {
      id: "service",
      header: t("kubernetes.drawer.service"),
      value: (l) => l.labels?.[SERVICE_LABEL] ?? "",
      cell: (l) => <Truncated text={l.labels?.[SERVICE_LABEL]} />,
    },
    {
      id: "vip",
      header: t("lb.vip"),
      cell: (l) => <span className="font-mono">{l.spec.external?.ip ?? l.spec.vip ?? "—"}</span>,
    },
    {
      id: "listeners",
      header: t("lb.listeners"),
      priority: 2,
      className: "font-mono text-xs",
      cell: (l) => l.spec.listeners.map(listenerName).join(", "),
    },
  ];

  const command = deleteCommand(cluster);
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="xl" className="gap-0 overflow-y-auto">
        <SheetHeader className="pr-12">
          <SheetTitle className="min-w-0 truncate text-lg">
            {t("kubernetes.drawer.title", { name: cluster.name })}
          </SheetTitle>
          <SheetDescription asChild>
            <div className="flex flex-col gap-1">
              <span>{t("kubernetes.drawer.description")}</span>
              <FactsLine
                facts={[
                  {
                    label: t("kubernetes.columns.controlPlane"),
                    value: cluster.controlPlanes,
                    showLabel: true,
                  },
                  {
                    label: t("kubernetes.columns.workers"),
                    value: cluster.workers,
                    showLabel: true,
                  },
                  {
                    label: t("kubernetes.columns.running"),
                    value: t("kubernetes.runningOf", {
                      running: cluster.running,
                      total: cluster.vms.length,
                    }),
                    showLabel: true,
                  },
                  {
                    label: t("kubernetes.columns.folder"),
                    value:
                      cluster.folder !== undefined &&
                      (cluster.folder === null ? "/" : folderPath(cluster.folder)),
                    showLabel: true,
                  },
                ]}
              />
            </div>
          </SheetDescription>
        </SheetHeader>
        <div className="flex flex-col gap-6 px-4 pb-6">
          <Section title={t("kubernetes.drawer.vms")}>
            <DataTable
              id="kubernetes-vms"
              pageSize={10}
              label={t("kubernetes.drawer.vms")}
              rows={cluster.vms}
              columns={vmColumns}
              rowId={(vm) => vm.id}
              rowName={(vm) => vm.name}
              empty={t("kubernetes.drawer.noVms")}
              columnMenu={false}
              expand={false}
            />
          </Section>
          <Section title={t("kubernetes.drawer.pvs")}>
            <DataTable
              id="kubernetes-pvs"
              pageSize={10}
              label={t("kubernetes.drawer.pvs")}
              rows={cluster.pvs}
              columns={pvColumns}
              rowId={(v) => v.id}
              rowName={(v) => v.name}
              empty={t("kubernetes.drawer.noPvs")}
              columnMenu={false}
              expand={false}
            />
          </Section>
          <Section title={t("kubernetes.drawer.lbs")}>
            <DataTable
              id="kubernetes-lbs"
              pageSize={10}
              label={t("kubernetes.drawer.lbs")}
              rows={cluster.lbs}
              columns={lbColumns}
              rowId={(l) => l.id}
              rowName={(l) => l.name}
              empty={t("kubernetes.drawer.noLbs")}
              columnMenu={false}
              expand={false}
            />
          </Section>
          <Section title={t("kubernetes.drawer.deleteTitle")} card>
            <div className="flex flex-col gap-3 text-sm">
              <p className="break-keep text-muted-foreground">{t("kubernetes.drawer.deleteHow")}</p>
              <div className="flex min-w-0 items-center gap-2">
                <code className="min-w-0 flex-1 rounded-md bg-muted px-2 py-1.5 font-mono text-xs break-all">
                  {command}
                </code>
                <CopyButton text={command} label={t("kubernetes.drawer.copy")} />
              </div>
            </div>
          </Section>
        </div>
      </SheetContent>
    </Sheet>
  );
}
