import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { Cpu, Pencil, Plus, Trash2 } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList, useSettings } from "@/api/live";
import type { Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { formatValue } from "@/charts/format";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { UsageBar } from "@/components/UsageBar";
import {
  GPU_POOLS_KEY,
  GPUS_KEY,
  type GpuPool,
  type GpuRow,
  useGpuPools,
  useGpus,
} from "@/gpu/api";
import {
  deviceName,
  isNpu,
  nodeNotReady,
  poolDevices,
  poolErrorText,
  poolModels,
} from "@/gpu/model";
import { PoolDialog } from "@/gpu/PoolDialog";
import { patchSettings, settingsError } from "@/settings/save";

// 노드 그룹 대화상자(같은 늦은 조각 묶음 — 문구는 GPU 화면과 함께 받는다)
const NodeGroupDialog = lazy(() =>
  import("@/nodeGroups/NodeGroupDialog").then((m) => ({ default: m.NodeGroupDialog })),
);

/** GPU 표의 줄 id */
const rowId = (row: GpuRow) => `${row.node}/${row.device.address}`;

/**
 * GPU 개요(인프라 › 노드와 클러스터의 탭 — 설계 §10.5): 풀 카드(방식·모델·프로필별 쓰임), 클러스터 GPU 표, 준비 안 된 노드
 * (노드 GPU 탭의 점검으로). 누구나(`cluster.read`) 보고 `cluster.admin`만 풀·그룹을 만든다.
 */
export function GpuPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const gpus = useGpus();
  const pools = useGpuPools();
  const nodes = useList("node");
  const queryClient = useQueryClient();
  const opener = useOpener();
  const [editing, setEditing] = useState<{ pool: GpuPool | null }>();
  const [deleting, setDeleting] = useState<GpuPool | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [grouping, setGrouping] = useState(false);

  const rows = gpus.data ?? [];
  const poolList = [...(pools.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));
  const loaded = gpus.isSuccess && pools.isSuccess;
  const nothing = loaded && rows.length === 0 && poolList.length === 0;
  const notReady = notReadyNodes(t, nodes.data ?? [], poolList);

  const createPool = (el: HTMLElement) => opener.from(el, () => setEditing({ pool: null }));
  const createGroup = (el: HTMLElement) => opener.from(el, () => setGrouping(true));

  const columns: Column<GpuRow>[] = [
    {
      id: "node",
      header: t("gpu.table.node"),
      value: (row) => row.node_name,
      className: "font-medium",
      cell: (row) => (
        <Link to={`/nodes/${encodeURIComponent(row.node_name)}?tab=gpu`} className="underline">
          {row.node_name}
        </Link>
      ),
    },
    {
      id: "address",
      header: t("gpu.table.address"),
      value: (row) => row.device.address,
      cell: (row) => <span className="font-mono text-xs">{row.device.address}</span>,
    },
    {
      id: "model",
      header: t("gpu.table.model"),
      value: (row) => deviceName(row.device),
      cell: (row) => (
        <span className="flex flex-wrap items-center gap-1">
          {deviceName(row.device)}
          {isNpu(row.device) && <Badge variant="outline">{t("gpu.kind.npu")}</Badge>}
          {row.device.vf_of && <Badge variant="outline">{t("gpu.table.vf")}</Badge>}
        </span>
      ),
    },
    {
      id: "driver",
      header: t("gpu.table.driver"),
      value: (row) => row.device.driver ?? "",
      priority: 3,
      cell: (row) => row.device.driver ?? "—",
    },
    {
      id: "pool",
      header: t("gpu.table.pool"),
      value: (row) => row.pool ?? "",
      cell: (row) => row.pool ?? "—",
    },
    {
      id: "vms",
      header: t("gpu.table.vms"),
      cell: (row) =>
        row.uses?.length ? (
          <span className="flex flex-wrap gap-x-2">
            {row.uses.map((use) => (
              <Link
                key={`${use.vm}-${use.assignment.vgpu?.uuid ?? use.assignment.mig?.gi ?? ""}`}
                to={`/vms/${encodeURIComponent(use.vm_name)}?tab=gpu`}
                className="underline"
              >
                {use.vm_name}
              </Link>
            ))}
          </span>
        ) : (
          "—"
        ),
    },
    {
      id: "util",
      header: t("gpu.table.util"),
      numeric: true,
      value: (row) => row.sample?.util ?? -1,
      cell: (row) => formatValue(row.sample?.util, "percent"),
    },
    {
      id: "memory",
      header: t("gpu.table.memory"),
      numeric: true,
      priority: 3,
      value: (row) => row.sample?.fb_used_mib ?? -1,
      cell: (row) =>
        row.sample?.fb_used_mib === undefined
          ? "—"
          : `${formatValue(row.sample.fb_used_mib, "mib")} / ${formatValue(row.sample.fb_total_mib, "mib")}`,
    },
    {
      id: "temp",
      header: t("gpu.table.temp"),
      numeric: true,
      priority: 3,
      value: (row) => row.sample?.temp_c ?? -1,
      cell: (row) => formatValue(row.sample?.temp_c, "celsius"),
    },
    {
      id: "power",
      header: t("gpu.table.power"),
      numeric: true,
      priority: 3,
      value: (row) => row.sample?.power_w ?? -1,
      cell: (row) => formatValue(row.sample?.power_w, "watts"),
    },
  ];

  return (
    <div className="flex flex-col gap-6">
      <PageHeader
        id="gpu-title"
        nav="/gpu"
        intro={t("gpu.pageHint")}
        actions={
          admin && (
            <>
              <Button variant="outline" onClick={(e) => createGroup(e.currentTarget)}>
                {t("gpu.createGroup")}
              </Button>
              <Button disabled={!loaded} onClick={(e) => createPool(e.currentTarget)}>
                <Plus />
                {t("gpu.pool.create")}
              </Button>
            </>
          )
        }
      />
      {!loaded && (gpus.isError || pools.isError || gpus.isPending || pools.isPending) ? (
        <ListPending error={gpus.error ?? pools.error} />
      ) : nothing ? (
        <EmptyState
          icon={Cpu}
          title={t("gpu.empty")}
          description={t("gpu.emptyHint")}
          action={
            admin && (
              <Button variant="outline" onClick={(e) => createGroup(e.currentTarget)}>
                {t("gpu.createGroup")}
              </Button>
            )
          }
        />
      ) : (
        <>
          <Section title={t("gpu.pools")} description={t("gpu.poolsHint")}>
            {poolList.length === 0 ? (
              <p className="text-sm text-muted-foreground">{t("gpu.pool.empty")}</p>
            ) : (
              <ul className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
                {poolList.map((pool) => (
                  <PoolCard
                    key={pool.id}
                    pool={pool}
                    rows={rows}
                    admin={admin}
                    onEdit={(el) => opener.from(el, () => setEditing({ pool }))}
                    onDelete={(el) =>
                      opener.from(el, () => {
                        setDeleting(pool);
                        setDeleteOpen(true);
                      })
                    }
                  />
                ))}
              </ul>
            )}
          </Section>
          <MovePolicySection admin={admin} />
          <Section title={t("gpu.devices")}>
            <DataTable
              id="gpus"
              label={t("gpu.devices")}
              rows={rows}
              columns={columns}
              rowId={rowId}
              rowName={(row) => `${row.node_name} ${row.device.address}`}
              query={gpus}
              search={(row) =>
                `${row.node_name} ${row.device.address} ${deviceName(row.device)} ${row.pool ?? ""}`
              }
              empty={t("gpu.noDevices")}
              columnMenu={false}
            />
          </Section>
          {notReady.length > 0 && (
            <Section title={t("gpu.notReady")} description={t("gpu.notReadyHint")}>
              <ul className="flex flex-col divide-y rounded-lg border">
                {notReady.map((item) => (
                  <li
                    key={`${item.node}-${item.reason}`}
                    className="flex flex-wrap items-center justify-between gap-2 px-4 py-2.5 text-sm"
                  >
                    <span className="flex min-w-0 flex-col">
                      <span className="font-medium">{item.node}</span>
                      <span className="break-words text-muted-foreground">{item.reason}</span>
                    </span>
                    <Link
                      to={`/nodes/${encodeURIComponent(item.node)}?tab=gpu`}
                      className="text-sm underline"
                      aria-label={t("gpu.openCheckOf", { node: item.node })}
                    >
                      {t("gpu.openCheck")}
                    </Link>
                  </li>
                ))}
              </ul>
            </Section>
          )}
        </>
      )}
      {editing && (
        <PoolDialog
          pool={editing.pool}
          rows={rows}
          returnFocus={opener.ref}
          onClose={() => setEditing(undefined)}
        />
      )}
      {grouping && (
        <Suspense fallback={null}>
          <NodeGroupDialog
            group={null}
            gpuPreset
            returnFocus={opener.ref}
            onClose={() => setGrouping(false)}
          />
        </Suspense>
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener.ref}
        title={t("gpu.pool.deleteTitle", { name: deleting?.name })}
        description={t("gpu.pool.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const pool = deleting!;
          try {
            await call(api.DELETE("/gpu-pools/{key}", { params: { path: { key: pool.id } } }));
          } catch (err) {
            throw new Error(poolErrorText(t, err), { cause: err });
          }
          await Promise.all([
            queryClient.invalidateQueries({ queryKey: GPU_POOLS_KEY }),
            queryClient.invalidateQueries({ queryKey: GPUS_KEY }),
          ]);
          toast.success(t("gpu.pool.deleted", { name: pool.name }));
        }}
      />
    </div>
  );
}

/** 준비 안 된 노드: GPU 찾기가 IOMMU·vfio·오류로 막힌 노드와 풀 상태가 `ready: false`인 노드(까닭과 함께) */
function notReadyNodes(
  t: TFunction,
  nodes: readonly Node[],
  pools: readonly GpuPool[],
): { node: string; reason: string }[] {
  const out: { node: string; reason: string }[] = [];
  for (const node of nodes) {
    const why = nodeNotReady(node);
    if (why) {
      out.push({
        node: node.name,
        reason:
          why === "error"
            ? t("gpu.reason.error", { error: node.status.gpus?.error ?? "" })
            : t(`gpu.reason.${why}`),
      });
    }
  }
  for (const pool of pools) {
    for (const n of pool.status.nodes ?? []) {
      if (!n.ready) {
        out.push({
          node: n.node,
          reason: t("gpu.reason.pool", { pool: pool.name, error: n.error ?? "" }),
        });
      }
    }
  }
  return out.sort((a, b) => a.node.localeCompare(b.node));
}

function PoolCard({
  pool,
  rows,
  admin,
  onEdit,
  onDelete,
}: {
  pool: GpuPool;
  rows: readonly GpuRow[];
  admin: boolean;
  onEdit(el: HTMLElement): void;
  onDelete(el: HTMLElement): void;
}) {
  const { t } = useTranslation();
  const models = poolModels(pool, rows);
  const nodes = pool.status.nodes ?? [];
  const ready = nodes.filter((n) => n.ready).length;
  const capacity = pool.status.capacity ?? [];
  const titleId = `gpu-pool-${pool.id}`;
  return (
    <li
      aria-labelledby={titleId}
      data-slot="gpu-pool-card"
      className="flex min-w-0 flex-col gap-3 rounded-xl border bg-card p-4"
    >
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex min-w-0 flex-col gap-1">
          <h3 id={titleId} className="truncate font-semibold">
            {pool.name}
          </h3>
          <span className="flex flex-wrap items-center gap-1.5">
            <Badge variant="outline">{t(`gpu.mode.${pool.spec.mode}`)}</Badge>
            {!pool.spec.enabled && <StatusChip tone="neutral">{t("gpu.pool.disabled")}</StatusChip>}
          </span>
        </div>
        {admin && (
          <div className="flex shrink-0 gap-1">
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={t("gpu.pool.editNamed", { name: pool.name })}
              onClick={(e) => onEdit(e.currentTarget)}
            >
              <Pencil />
            </Button>
            <Button
              variant="ghost"
              size="icon-sm"
              aria-label={t("common.deleteNamed", { name: pool.name })}
              onClick={(e) => onDelete(e.currentTarget)}
            >
              <Trash2 />
            </Button>
          </div>
        )}
      </div>
      <p className="text-sm break-words text-muted-foreground">
        {t("gpu.pool.summary", {
          models: models.join(", ") || "—",
          count: poolDevices(pool, rows),
        })}
      </p>
      {capacity.length > 0 ? (
        <ul className="flex flex-col gap-1.5" aria-label={t("gpu.pool.usage")}>
          {capacity.map((c) => (
            <li key={c.profile ?? "-"} className="flex min-w-0 flex-col gap-0.5">
              <span className="truncate text-xs font-medium">
                {c.profile ?? t("gpu.pool.wholeDevice")}
              </span>
              <UsageBar
                kind="alloc"
                label={`${pool.name} ${c.profile ?? t("gpu.pool.wholeDevice")}`}
                value={c.used}
                total={c.total}
                text={`${c.used} / ${c.total}`}
              />
            </li>
          ))}
        </ul>
      ) : (
        <p className="text-xs text-muted-foreground">{t("gpu.pool.noCapacity")}</p>
      )}
      {nodes.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("gpu.pool.ready", { ready, total: nodes.length })}
        </p>
      )}
      {(pool.status.warnings ?? []).map((w) => (
        <p key={w} className="text-xs break-words text-warning-fg">
          {w}
        </p>
      ))}
    </li>
  );
}

const POLICIES = ["block", "restart", "stop"] as const;
type Policy = (typeof POLICIES)[number];

/**
 * 클러스터 기본 GPU 이동 정책(설정 `gpu_policy`): 정책이 없는 GPU VM을 비우기·DPM·HA 되돌아가기가 어떻게 다루나. VM의 정책이
 * 먼저다. admin만 바꾸고, 설정을 읽을 수 없으면 보이지 않는다.
 */
function MovePolicySection({ admin }: { admin: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const [saving, setSaving] = useState(false);
  if (!settings.data) {
    return null;
  }
  const current: Policy = settings.data.spec.gpu_policy ?? "block";
  const change = async (next: Policy) => {
    setSaving(true);
    try {
      await patchSettings(queryClient, settings.data.revision, { gpu_policy: next });
      toast.success(t("gpu.policy.saved", { name: t(`gpu.policy.name.${next}`) }));
    } catch (err) {
      toast.error(settingsError(t, err));
    } finally {
      setSaving(false);
    }
  };
  return (
    <Section title={t("gpu.policy.title")} description={t("gpu.policy.hint")}>
      <div className="flex max-w-md flex-col gap-1.5">
        <label htmlFor="gpu-default-policy" className="text-sm font-medium">
          {t("gpu.policy.label")}
        </label>
        <NativeSelect
          id="gpu-default-policy"
          value={current}
          disabled={!admin || saving}
          aria-describedby="gpu-default-policy-hint"
          onChange={(e) => void change(e.target.value as Policy)}
        >
          {POLICIES.map((p) => (
            <NativeSelectOption key={p} value={p}>
              {t(`gpu.policy.name.${p}`)}
            </NativeSelectOption>
          ))}
        </NativeSelect>
        <p id="gpu-default-policy-hint" className="text-xs text-muted-foreground">
          {t(`gpu.policy.desc.${current}`)}
        </p>
      </div>
    </Section>
  );
}
