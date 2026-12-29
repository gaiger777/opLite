import { Lock, Plus, SlidersHorizontal } from "lucide-react";
import { lazy, Suspense, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { StoragePool } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { isManagedPool, useCeph } from "@/ceph/ceph";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { PinButton } from "@/components/PinButton";
import { RowActions, useOpener } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { UsageBar } from "@/components/UsageBar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { useCreateParam } from "@/lib/createParam";
import { useDrawerParam, useDrawerTarget } from "@/lib/drawerParam";
import { pairText } from "@/physical/disks";
import { usePageViews } from "@/layout/pageViews";
import { KindGuide } from "@/storage/kinds/KindGuide";
import { usePoolKindStrings } from "@/storage/kinds/strings";
import {
  fullestCapacity,
  poolCapacity,
  poolHealth,
  poolLocation,
  type PoolHealth,
  poolNodes,
} from "@/storage/pools";
import { PoolHealthChip } from "@/storage/PoolHealthChip";
import {
  BackupsSharedIcon,
  POOL_PARAM,
  type PoolTab,
  PoolSheet,
  scopeText,
} from "@/storage/PoolSheet";

/** 풀 만들기 작성기(늦게 받는 조각 — 문구와 함께) */
const PoolCreate = lazy(() => import("@/storage/create/load").then((m) => m.loadPoolCreate()));

/** 스토리지 균형 보기(계획 192 — 늦게 받는 조각, 문구와 함께) */
const BalanceView = lazy(() =>
  import("@/storage/balance/strings").then((m) => m.loadBalanceView()),
);

/** 상태 열의 정렬 값(클수록 심각) */
const HEALTH_RANK: Record<PoolHealth, number> = {
  ready: 0,
  unknown: 1,
  partial: 2,
  offline: 3,
  notReady: 3,
};

/**
 * 스토리지 풀 목록(계획 85 틀 T1, 진단 §3.5): 이름 · 상태 · 종류 · 범위 · 사용(가장 찬 노드 — 노드마다는 펼침과 서랍) · 볼륨 수 ·
 * 쓰임 칩 · [열기] ⋯. 공유·백업 스위치와 잠금 정책·권한은 상세 서랍(`?pool=<이름>`)의 설정·권한 탭에 있다.
 */
export function PoolsPage() {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const pools = useList("storage-pool");
  const volumes = useList("volume");
  const backups = useList("backup");
  const nodes = useList("node");
  const ceph = useCeph();
  // 만들기 작성기(늦게 받음): 비슷하게 만들기의 원본·프리셋
  const [creating, setCreating] = useState<{ from?: string; preset?: string } | null>(null);
  const [deleting, setDeleting] = useState<StoragePool | null>(null);
  const drawer = useDrawerParam(POOL_PARAM);
  // 스토리지 균형의 설정 서랍
  const [balancing, setBalancing] = useState(false);
  // 풀 목록 · 균형 · 종류 안내(계획 116 — 화면의 보기, 머리 아래 분할 단추)
  const [params] = useSearchParams();
  const kindStrings = usePoolKindStrings();
  // 균형의 상태는 루트 `cluster.read`로 읽는다.
  const balance = perms.has("cluster.read");
  const tab = params.get("tab");
  const view = kindStrings && (tab === "guide" || (tab === "balance" && balance)) ? tab : "list";
  usePageViews(
    kindStrings
      ? [
          { id: "list", label: t("poolKinds.views.list") },
          ...(balance ? [{ id: "balance", label: t("poolKinds.views.balance") }] : []),
          { id: "guide", label: t("poolKinds.views.guide") },
        ]
      : [],
    view,
  );
  const opener = useOpener();
  const openedPool = useDrawerTarget(drawer, pools.data, {
    back: opener.back,
    opener: opener.ref,
    fallback: "pools-title",
    missing: (name) => t("pools.notFound", { name }),
  });
  // 백업 풀이 VM 디스크 풀(백업 풀이 아닌 풀)과 같은 디스크에 있다 — 백업 풀의 줄에만 조용히 말한다
  const backupsMixed = (pool: StoragePool, others: string[]) =>
    pool.spec.backups === true &&
    others.some((name) => pools.data?.find((p) => p.name === name)?.spec.backups !== true);
  // 풀 만들기는 노드 자원(경로·VG·데이터셋·Ceph·NFS)을 쓰므로 루트 `cluster.admin`만(설계 §18 리뷰 1). 폴더의
  // `storage.config`는 그 폴더 풀의 바꾸기·지우기만 덮는다(계획 62 — 풀마다 폴더가 다르다).
  const create = perms.has("cluster.admin");
  const writes = (pool: StoragePool) =>
    perms.has("storage.config", objectTarget("storage-pool", pool));
  const delegates = (pool: StoragePool) =>
    perms.has("permission.modify", objectTarget("storage-pool", pool));
  useCreateParam(({ from, preset }) => setCreating({ from, preset }), create, pools.isSuccess);
  const state = useTableState("pools");

  const nodeList = useMemo(() => nodes.data ?? [], [nodes.data]);
  // 볼륨 목록을 다 읽기 전에는 모른다(undefined).
  const volumeCount = (pool: StoragePool) =>
    volumes.isSuccess ? volumes.data.filter((v) => v.spec.pool === pool.name).length : undefined;
  const backupCount = (pool: StoragePool) =>
    backups.isSuccess ? backups.data.filter((b) => b.spec.pool === pool.name).length : undefined;
  const open = (pool: StoragePool, el: HTMLElement, tab?: PoolTab) =>
    opener.from(el, () => drawer.open(pool.name, tab));

  const columns: Column<StoragePool>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (pool) => pool.name,
      className: "font-medium",
      cell: (pool) => (
        <span className="inline-flex min-w-0 items-center gap-1">
          <button
            type="button"
            title={pool.name}
            className="max-w-48 truncate rounded-sm underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
            onClick={(e) => open(pool, e.currentTarget)}
          >
            {pool.name}
          </button>
          <PinButton
            resource={{ kind: "storage-pool", id: pool.id, name: pool.name }}
            shortcut={false}
          />
        </span>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      // 심각한 차례로 정렬한다(이름 차례가 아니라): 준비 안 됨·오프라인 > 일부 > 모름 > 준비됨
      value: (pool) => HEALTH_RANK[poolHealth(poolNodes(pool, nodeList)).health],
      cell: (pool) =>
        nodes.isSuccess ? <PoolHealthChip {...poolHealth(poolNodes(pool, nodeList))} /> : "—",
    },
    {
      id: "kind",
      header: t("pools.kind"),
      priority: 2,
      value: (pool) => pool.spec.backend.kind,
      cell: (pool) => (
        <span className="inline-flex items-center gap-2">
          {t(`pools.kinds.${pool.spec.backend.kind}`)}
          {/* Orbivisor가 세운 Ceph의 풀(Ceph 화면에서 만듦) */}
          {isManagedPool(pool, ceph.data) && (
            <Badge variant="outline">{t("pools.managedCeph")}</Badge>
          )}
        </span>
      ),
    },
    {
      id: "scope",
      header: t("pools.scope.title"),
      priority: 3,
      cell: (pool) => scopeText(t, pool, poolNodes(pool, nodeList).length),
    },
    {
      id: "location",
      header: t("pools.location"),
      className: "font-mono text-xs",
      priority: 5,
      cell: (pool) => poolLocation(pool),
    },
    {
      id: "usage",
      header: t("pools.usage"),
      value: (pool) => {
        const c = fullestCapacity(poolCapacity(pool, nodeList));
        return c && c.total > 0 ? (c.total - c.free) / c.total : -1;
      },
      cell: (pool) => {
        const caps = poolCapacity(pool, nodeList);
        const c = fullestCapacity(caps);
        if (!c) {
          return "—";
        }
        const used = c.total - c.free;
        // 같은 디스크(파일시스템)를 나눠 쓰는 풀의 사용은 디스크 전체의 사용이다 — 풀끼리 더하지 않는다. 표시는 숫자를
        // 보인 노드(가장 찬 노드)의 것만 말한다(리뷰 1 — 다른 노드에서만 디스크를 나눠 써도 이 숫자에는 붙이지 않는다).
        const sameDisk = c.sharedWith.length > 0;
        return (
          // 노드마다 다르면 가장 찬 노드의 값(이름은 풍선 — 노드마다는 펼침·서랍)
          <span
            className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5"
            title={caps.length > 1 ? t("pools.fullestNode", { node: c.node }) : undefined}
          >
            <UsageBar
              label={pool.name}
              value={used}
              total={c.total}
              text={pairText(used, c.total)}
              className="w-64 max-w-full"
            />
            {sameDisk && (
              <span
                data-disk-wide
                title={t("pools.diskWideHint", {
                  pools: c.sharedWith.join("·"),
                })}
                className="text-xs whitespace-nowrap text-muted-foreground"
              >
                {t("pools.diskWide")}
              </span>
            )}
            {sameDisk && backupsMixed(pool, c.sharedWith) && <BackupsSharedIcon />}
          </span>
        );
      },
    },
    {
      // 노드마다의 사용(펼침에만) — 로컬 풀은 노드마다 다르다
      id: "perNode",
      header: t("pools.perNode"),
      priority: 4,
      cell: (pool) => {
        const caps = poolCapacity(pool, nodeList);
        return caps.length === 0 ? (
          "—"
        ) : (
          <ul className="flex flex-col gap-0.5">
            {caps.map((c) => (
              <li key={c.node ?? ""} className="tabular-nums">
                {c.node && `${c.node}: `}
                {pairText(c.total - c.free, c.total)}
                {c.sharedWith.length > 0 && (
                  <span className="text-xs text-muted-foreground">
                    {" · "}
                    {t("disk.sameDisk", { pools: c.sharedWith.join("·") })}
                  </span>
                )}
              </li>
            ))}
          </ul>
        );
      },
    },
    {
      id: "volumes",
      header: t("pools.volumes"),
      numeric: true,
      priority: 3,
      value: (pool) => volumeCount(pool) ?? -1,
      cell: (pool) => volumeCount(pool) ?? "—",
    },
    {
      id: "uses",
      header: t("pools.uses"),
      priority: 3.5,
      cell: (pool) => {
        const used = volumeCount(pool);
        return (
          <span className="inline-flex items-center gap-1">
            {(!pool.spec.backups || (used !== undefined && used > 0)) && (
              <StatusChip tone="neutral">{t("pools.useVmDisks")}</StatusChip>
            )}
            {pool.spec.backups && (
              <StatusChip tone="info" icon={pool.spec.backup_lock_days ? Lock : undefined}>
                {pool.spec.backup_lock_days
                  ? t("pools.useBackupsLocked", { count: pool.spec.backup_lock_days })
                  : t("pools.useBackups")}
              </StatusChip>
            )}
          </span>
        );
      },
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (pool) => {
        const used = volumeCount(pool);
        const held = backupCount(pool);
        // 볼륨이나 백업이 남은 풀은 서버가 지우지 않는다 — 까닭을 메뉴에서 말한다.
        const deleteReason =
          used === undefined || held === undefined
            ? t("pools.reason.unknown")
            : used > 0
              ? t("pools.inUse")
              : held > 0
                ? t("pools.reason.backups")
                : null;
        return (
          <RowActions
            name={pool.name}
            similar={
              create ? (el) => opener.from(el, () => setCreating({ from: pool.name })) : null
            }
            items={[
              {
                id: "settings",
                label: t("pools.tab.settings"),
                onSelect: (el) => open(pool, el, "settings"),
              },
              delegates(pool) && {
                id: "permissions",
                label: t("nav.permissions"),
                onSelect: (el) => open(pool, el, "permissions"),
              },
              writes(pool) && {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                reason: deleteReason,
                onSelect: (el) => opener.from(el, () => setDeleting(pool)),
              },
            ]}
          />
        );
      },
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="pools-title"
        nav="/storage-pools"
        help="pools"
        intro={t("help.pools.intro")}
        actions={
          <>
            {view === "balance" && perms.can("write", "settings") && (
              <Button
                variant="outline"
                onClick={(e) => opener.from(e.currentTarget, () => setBalancing(true))}
              >
                <SlidersHorizontal />
                {t("placement.settingsButton")}
              </Button>
            )}
            {create && (
              <Button onClick={() => setCreating({})}>
                <Plus />
                {t("pools.createTitle")}
              </Button>
            )}
          </>
        }
      />
      {view === "guide" ? (
        <KindGuide canCreate={create} />
      ) : view === "balance" ? (
        <Suspense fallback={null}>
          <BalanceView
            editing={balancing}
            returnFocus={opener.ref}
            onClose={() => setBalancing(false)}
          />
        </Suspense>
      ) : (
        <DataTable
          id="pools"
          // 줄을 누르면 연다(계획 110-6 — 줄마다 "열기" 단추를 두지 않는다)
          onRowOpen={(pool, el) => open(pool, el)}
          rows={pools.data ?? []}
          columns={columns}
          rowId={(pool) => pool.id}
          rowName={(pool) => pool.name}
          query={pools}
          empty={t("pools.empty")}
          emptyState={
            <EmptyState
              title={t("pools.empty")}
              description={t("help.pools.empty")}
              diagram="storageSharing"
              help="pools.page"
            />
          }
          labelledBy="pools-title"
          state={state}
          search={(pool) => `${pool.name} ${poolLocation(pool)}`}
          pageSize="fit"
          keys
        />
      )}
      {creating && (
        <Suspense fallback={null}>
          <PoolCreate
            from={pools.data?.find((p) => p.name === creating.from || p.id === creating.from)}
            preset={creating.preset}
            onClose={() => setCreating(null)}
          />
        </Suspense>
      )}
      {openedPool && (
        <PoolSheet
          pool={openedPool}
          tab={drawer.tab}
          onTab={drawer.setTab}
          onClose={drawer.close}
        />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("pools.deleteTitle", { name: deleting?.name })}
        description={t("pools.deleteDescription")}
        confirmLabel={t("common.delete")}
        impact={
          deleting
            ? [
                [volumeCount(deleting), "impact.volumes"] as const,
                [backupCount(deleting), "impact.backups"] as const,
              ].flatMap(([count, key]) => (count === undefined ? [] : [t(key, { count })]))
            : undefined
        }
        onConfirm={async () => {
          const pool = deleting!;
          await call(api.DELETE("/storage-pools/{key}", { params: { path: { key: pool.id } } }));
          toast.success(t("pools.deleted", { name: pool.name }));
        }}
      />
    </div>
  );
}
