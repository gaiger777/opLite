import { Lock, Plus } from "lucide-react";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { StoragePool } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { FolderSelect, useNewFolder } from "@/folders/FolderSelect";
import { isManagedPool, useCeph } from "@/ceph/ceph";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { CreateSheet, FormSection } from "@/components/CreateSheet";
import { PageHeader } from "@/components/PageHeader";
import { ViewToggle } from "@/layout/PageTabs";
import { ListPending } from "@/components/ListPending";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { PinButton } from "@/components/PinButton";
import { RowActions, useOpener } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { UsageBar } from "@/components/UsageBar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useCreateParam } from "@/lib/createParam";
import { useDrawerParam, useDrawerTarget } from "@/lib/drawerParam";
import { pairText } from "@/physical/disks";
import {
  cephNameError,
  cephUserError,
  fullestCapacity,
  iscsiPortalError,
  iscsiTargetError,
  lvmNameError,
  nfsExportError,
  nfsOptionsError,
  nfsServerError,
  poolCapacity,
  poolHealth,
  poolLocation,
  type PoolHealth,
  poolNodes,
  rbdConfError,
  zfsDatasetError,
} from "@/storage/pools";
import { PoolHealthChip } from "@/storage/PoolHealthChip";
import { chapBody, chapErrors, clusterHas, EMPTY_CHAP, ISCSI_CHAP } from "@/storage/san";
import { ChapFields, PortalList } from "@/storage/SanParts";
import { useSanStrings } from "@/storage/sanStrings";
import {
  BackupsSharedIcon,
  POOL_PARAM,
  type PoolTab,
  PoolSheet,
  scopeText,
} from "@/storage/PoolSheet";
import { validName } from "@/vms/form";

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
  const [creating, setCreating] = useState(false);
  const [deleting, setDeleting] = useState<StoragePool | null>(null);
  const drawer = useDrawerParam(POOL_PARAM);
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
  useCreateParam(() => setCreating(true), create);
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
            primary={{
              id: "open",
              label: t("table.open"),
              onSelect: (el) => open(pool, el),
            }}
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
            <ViewToggle />
            {create && (
              <Button onClick={() => setCreating(true)}>
                <Plus />
                {t("pools.createTitle")}
              </Button>
            )}
          </>
        }
      />
      <DataTable
        id="pools"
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
            action={
              create && (
                <Button onClick={() => setCreating(true)}>
                  <Plus />
                  {t("pools.createTitle")}
                </Button>
              )
            }
          />
        }
        labelledBy="pools-title"
        state={state}
        search={(pool) => `${pool.name} ${poolLocation(pool)}`}
        pageSize="fit"
        keys
      />
      {creating && <CreatePoolDialog onClose={() => setCreating(false)} />}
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

type Kind = StoragePool["spec"]["backend"]["kind"];

function CreatePoolDialog({ onClose }: { onClose(): void }) {
  const api = useApi();
  const { t } = useTranslation();
  const folder = useNewFolder("storage", "storage.config");
  const nodes = useList("node");
  const [name, setName] = useState("");
  const [kind, setKind] = useState<Kind>("dir");
  const [path, setPath] = useState("");
  const [shared, setShared] = useState(false);
  const [backups, setBackups] = useState(false);
  const [nfsServer, setNfsServer] = useState("");
  const [nfsExport, setNfsExport] = useState("");
  const [nfsOptions, setNfsOptions] = useState("");
  const [vg, setVg] = useState("");
  const [thinpool, setThinpool] = useState("");
  const [dataset, setDataset] = useState("");
  const [cephPool, setCephPool] = useState("");
  const [namespace, setNamespace] = useState("");
  const [cephUser, setCephUser] = useState("");
  const [cephConf, setCephConf] = useState("");
  const [iscsi, setIscsi] = useState(false);
  const [portal, setPortal] = useState("");
  const [target, setTarget] = useState("");
  // 계획 91: 추가 포털·CHAP(모든 노드가 `iscsi-chap`을 알 때만 — 옛 서버면 칸을 숨기고 보내지 않는다). 비밀은 이 상태에만 있다.
  const sanFields = useSanStrings() && clusterHas(nodes.data, ISCSI_CHAP);
  const [portals, setPortals] = useState<string[]>([]);
  const [chapOn, setChapOn] = useState(false);
  const [chap, setChap] = useState(EMPTY_CHAP);
  const [chapFound, setChapFound] = useState<ReturnType<typeof chapErrors>>({});
  const [chosen, setChosen] = useState<string[]>([]);
  const [errors, setErrors] = useState<Record<string, string>>({});

  async function submit() {
    const found: Record<string, string> = {};
    if (!validName(name)) {
      found.name = "forms.name";
    }
    if (kind === "dir" && !path.startsWith("/")) {
      found.path = "pools.errors.path";
    }
    if (kind === "nfs") {
      const server = nfsServerError(nfsServer);
      if (server) {
        found.server = server;
      }
      const exportError = nfsExportError(nfsExport);
      if (exportError) {
        found.export = exportError;
      }
      const optionsError = nfsOptions === "" ? undefined : nfsOptionsError(nfsOptions);
      if (optionsError) {
        found.options = optionsError;
      }
    }
    if (kind === "lvm-thin") {
      const vgError = lvmNameError(vg);
      if (vgError) {
        found.vg = vgError;
      }
      const thinpoolError = lvmNameError(thinpool);
      if (thinpoolError) {
        found.thinpool = thinpoolError;
      }
    }
    if (kind === "lvm-shared") {
      const vgError = lvmNameError(vg);
      if (vgError) {
        found.vg = vgError;
      }
      // iSCSI를 고르지 않았으면 포털·타깃은 보지 않고 보내지도 않는다.
      const portalError = iscsi ? iscsiPortalError(portal) : undefined;
      if (portalError) {
        found.portal = portalError;
      }
      const targetError = iscsi ? iscsiTargetError(target) : undefined;
      if (targetError) {
        found.target = targetError;
      }
      const chapProblems = iscsi && sanFields && chapOn ? chapErrors(chap) : {};
      setChapFound(chapProblems);
      if (Object.keys(chapProblems).length > 0) {
        found.chap = "san.chap.title";
      }
    }
    if (kind === "zfs") {
      const datasetError = zfsDatasetError(dataset);
      if (datasetError) {
        found.dataset = datasetError;
      }
    }
    if (kind === "rbd") {
      const poolError = cephNameError(cephPool);
      if (poolError) {
        found.cephPool = poolError;
      }
      // 네임스페이스·사용자·conf는 비우면 보내지 않는다(Ceph 기본값).
      const namespaceError = namespace === "" ? undefined : cephNameError(namespace);
      if (namespaceError) {
        found.namespace = namespaceError;
      }
      const userError = cephUser === "" ? undefined : cephUserError(cephUser);
      if (userError) {
        found.cephUser = userError;
      }
      const confError = cephConf === "" ? undefined : rbdConfError(cephConf);
      if (confError) {
        found.cephConf = confError;
      }
    }
    // 고른 뒤에 목록에서 빠진 노드는 보내지 않는다.
    const known = chosen.filter((id) => nodes.data?.some((n) => n.id === id));
    // 고른 노드가 모두 빠졌으면 빈 목록(모든 노드)으로 보내지 않는다.
    // 빠진 노드는 고른 목록에서도 지워, 다시 보내면 모든 노드로 만들 수 있게 한다.
    if (chosen.length > 0 && known.length === 0) {
      found.nodes = "pools.errors.nodesGone";
      setChosen(known);
    }
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    // NFS·RBD·공유 LVM 풀의 `shared`는 보내지 않는다(서버가 늘 공유로 둔다). 빈 옵션은 커널 기본값이다.
    // LVM-thin·ZFS 풀은 노드 로컬이라 `shared`를 보내지 않는다.
    const sharedDir = kind === "dir" && shared;
    const backend =
      kind === "dir"
        ? { kind, path }
        : kind === "lvm-thin"
          ? { kind, vg, thinpool }
          : kind === "zfs"
            ? { kind, dataset }
            : kind === "lvm-shared"
              ? {
                  kind,
                  vg,
                  ...(iscsi && {
                    iscsi: {
                      portal,
                      target,
                      // 새 칸은 쓸 때만 보낸다(옛 꼴 그대로 — 계획 91 완료 기준 1)
                      ...(sanFields && portals.length > 0 && { portals }),
                      ...(sanFields && chapOn && { chap: chapBody(chap) }),
                    },
                  }),
                }
              : kind === "rbd"
                ? {
                    kind,
                    pool: cephPool,
                    ...(namespace !== "" && { namespace }),
                    ...(cephUser !== "" && { user: cephUser }),
                    ...(cephConf !== "" && { conf: cephConf }),
                  }
                : {
                    kind,
                    server: nfsServer,
                    export: nfsExport,
                    ...(nfsOptions !== "" && { options: nfsOptions }),
                  };
    // 디렉터리·NFS 풀만 백업을 담는다. 끈 풀은 보내지 않는다.
    const backupPool = (kind === "dir" || kind === "nfs") && backups;
    const spec = {
      backend,
      nodes: known,
      ...(sharedDir && { shared: true }),
      ...(backupPool && { backups: true }),
    };
    await call(
      api.POST("/storage-pools", {
        body: { name, spec: { ...spec, ...(folder.value && { folder: folder.value }) } },
      }),
    );
    toast.success(t("pools.created", { name }));
  }

  return (
    <CreateSheet
      // 보관·복사 칸이 많다 — 1440에서도 칸이 두 줄로 나란히 들어 서랍 안 스크롤이 없다
      size="xl"
      title={t("pools.createTitle")}
      description={t("pools.createDescription")}
      submitLabel={t("common.create")}
      onClose={onClose}
      onSubmit={submit}
    >
      <FormSection title={t("forms.section.basics")}>
        <FolderSelect id="pool-folder" state={folder} />
        <Field
          id="pool-name"
          label={t("common.name")}
          error={errors.name}
          help={t("help.pools.name")}
        >
          {(a11y) => (
            <Input
              id="pool-name"
              value={name}
              onChange={(e) => setName(e.target.value)}
              {...a11y}
            />
          )}
        </Field>
        <Field
          id="pool-kind"
          label={t("pools.kind")}
          help={t(`pools.kindHint.${kind}`)}
          info="pools.kind"
        >
          {(a11y) => (
            <NativeSelect
              id="pool-kind"
              className="w-full"
              value={kind}
              onChange={(e) => setKind(e.target.value as Kind)}
              {...a11y}
            >
              <NativeSelectOption value="dir">{t("pools.kinds.dir")}</NativeSelectOption>
              <NativeSelectOption value="nfs">{t("pools.kinds.nfs")}</NativeSelectOption>
              <NativeSelectOption value="lvm-thin">{t("pools.kinds.lvm-thin")}</NativeSelectOption>
              <NativeSelectOption value="zfs">{t("pools.kinds.zfs")}</NativeSelectOption>
              <NativeSelectOption value="rbd">{t("pools.kinds.rbd")}</NativeSelectOption>
              <NativeSelectOption value="lvm-shared">
                {t("pools.kinds.lvm-shared")}
              </NativeSelectOption>
            </NativeSelect>
          )}
        </Field>
      </FormSection>
      <FormSection title={t("pools.connection")}>
        {kind === "lvm-thin" && (
          <>
            <Field id="pool-vg" label={t("pools.vg")} error={errors.vg} help={t("help.pools.vg")}>
              {(a11y) => (
                <Input
                  id="pool-vg"
                  placeholder="vg0"
                  value={vg}
                  onChange={(e) => setVg(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="pool-thinpool"
              label={t("pools.thinpool")}
              error={errors.thinpool}
              help={t("help.pools.thinpool")}
              info="pools.thinpool"
            >
              {(a11y) => (
                <Input
                  id="pool-thinpool"
                  placeholder="thinpool"
                  value={thinpool}
                  onChange={(e) => setThinpool(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
          </>
        )}
        {kind === "lvm-shared" && (
          <>
            <Field
              id="pool-vg"
              label={t("pools.vg")}
              error={errors.vg}
              help={t("help.pools.sharedVg")}
            >
              {(a11y) => (
                <Input
                  id="pool-vg"
                  placeholder="san"
                  value={vg}
                  onChange={(e) => setVg(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
            {/* FC·멀티패스처럼 노드가 이미 LUN을 보면 로그인하지 않는다. */}
            <div className="flex flex-col gap-1.5">
              <div className="flex items-center gap-2">
                <Checkbox
                  id="pool-iscsi"
                  checked={iscsi}
                  onCheckedChange={(v) => {
                    setIscsi(v === true);
                    // 바꾸면 포털·타깃의 앞 오류는 맞지 않으므로 지운다.
                    setErrors((prev) => {
                      const next = { ...prev };
                      delete next.portal;
                      delete next.target;
                      return next;
                    });
                  }}
                  aria-describedby="pool-iscsi-hint"
                />
                <Label htmlFor="pool-iscsi">{t("pools.iscsi")}</Label>
              </div>
              <p id="pool-iscsi-hint" className="text-xs text-muted-foreground">
                {t("pools.iscsiHint")}
              </p>
            </div>
            {iscsi && (
              <>
                <Field
                  id="pool-portal"
                  label={t("pools.portal")}
                  error={errors.portal}
                  help={t("pools.portalHint")}
                >
                  {(a11y) => (
                    <Input
                      id="pool-portal"
                      placeholder="san.lan:3260"
                      value={portal}
                      onChange={(e) => setPortal(e.target.value)}
                      {...a11y}
                    />
                  )}
                </Field>
                <Field
                  id="pool-target"
                  label={t("pools.target")}
                  error={errors.target}
                  help={t("pools.targetHint")}
                >
                  {(a11y) => (
                    <Input
                      id="pool-target"
                      placeholder="iqn.2003-01.org.example:storage"
                      value={target}
                      onChange={(e) => setTarget(e.target.value)}
                      {...a11y}
                    />
                  )}
                </Field>
                {sanFields && (
                  <>
                    <PortalList
                      id="pool-portals"
                      portals={portals}
                      primary={portal}
                      onChange={setPortals}
                    />
                    <div className="flex flex-col gap-1.5">
                      <div className="flex items-center gap-2">
                        <Checkbox
                          id="pool-chap"
                          checked={chapOn}
                          onCheckedChange={(v) => setChapOn(v === true)}
                          aria-describedby="pool-chap-hint"
                        />
                        <Label htmlFor="pool-chap">{t("san.chap.enable")}</Label>
                      </div>
                      <p id="pool-chap-hint" className="text-xs text-muted-foreground">
                        {t("san.chap.enableHint")}
                      </p>
                    </div>
                    {chapOn && <ChapFields value={chap} onChange={setChap} errors={chapFound} />}
                  </>
                )}
              </>
            )}
          </>
        )}
        {kind === "zfs" && (
          <Field
            id="pool-dataset"
            label={t("pools.dataset")}
            error={errors.dataset}
            help={t("help.pools.dataset")}
          >
            {(a11y) => (
              <Input
                id="pool-dataset"
                placeholder="tank/opl"
                value={dataset}
                onChange={(e) => setDataset(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
        )}
        {kind === "rbd" && (
          <>
            <Field
              id="pool-ceph-pool"
              label={t("pools.cephPool")}
              error={errors.cephPool}
              help={t("help.pools.cephPool")}
            >
              {(a11y) => (
                <Input
                  id="pool-ceph-pool"
                  placeholder="rbd"
                  value={cephPool}
                  onChange={(e) => setCephPool(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="pool-namespace"
              label={t("pools.namespace")}
              error={errors.namespace}
              help={t("help.pools.namespace")}
            >
              {(a11y) => (
                <Input
                  id="pool-namespace"
                  value={namespace}
                  onChange={(e) => setNamespace(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="pool-ceph-user"
              label={t("pools.cephUser")}
              error={errors.cephUser}
              help={t("pools.cephUserHint")}
            >
              {(a11y) => (
                <Input
                  id="pool-ceph-user"
                  value={cephUser}
                  onChange={(e) => setCephUser(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="pool-ceph-conf"
              label={t("pools.cephConf")}
              error={errors.cephConf}
              help={t("pools.cephConfHint")}
            >
              {(a11y) => (
                <Input
                  id="pool-ceph-conf"
                  value={cephConf}
                  onChange={(e) => setCephConf(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
          </>
        )}
        {kind === "dir" && (
          <>
            <Field
              id="pool-path"
              label={t("pools.path")}
              error={errors.path}
              help={t("pools.pathHint")}
            >
              {(a11y) => (
                <Input
                  id="pool-path"
                  placeholder="/var/lib/orbivisor/pool"
                  value={path}
                  onChange={(e) => setPath(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
            {/* 밖에서 마운트한 공유 디렉터리. 공유가 아닌 풀의 VM은 볼륨이 있는 노드에서만 돈다. */}
            <div className="flex flex-col gap-1.5">
              <div className="flex items-center gap-2">
                <Checkbox
                  id="pool-shared"
                  checked={shared}
                  onCheckedChange={(v) => setShared(v === true)}
                  aria-describedby="pool-shared-hint"
                />
                <Label htmlFor="pool-shared">{t("pools.shared")}</Label>
              </div>
              <p id="pool-shared-hint" className="text-xs text-muted-foreground">
                {t("pools.sharedHint")}
              </p>
            </div>
          </>
        )}
        {kind === "nfs" && (
          <>
            <Field
              id="pool-server"
              label={t("pools.server")}
              error={errors.server}
              help={t("pools.serverHint")}
            >
              {(a11y) => (
                <Input
                  id="pool-server"
                  placeholder="nas.lan"
                  value={nfsServer}
                  onChange={(e) => setNfsServer(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="pool-export"
              label={t("pools.export")}
              error={errors.export}
              help={t("pools.exportHint")}
            >
              {(a11y) => (
                <Input
                  id="pool-export"
                  placeholder="/srv/vm"
                  value={nfsExport}
                  onChange={(e) => setNfsExport(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="pool-options"
              label={t("pools.options")}
              error={errors.options}
              help={t("pools.optionsHint")}
            >
              {(a11y) => (
                <Input
                  id="pool-options"
                  value={nfsOptions}
                  onChange={(e) => setNfsOptions(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
          </>
        )}
        {(kind === "dir" || kind === "nfs") && (
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center gap-2">
              <Checkbox
                id="pool-backups"
                checked={backups}
                onCheckedChange={(v) => setBackups(v === true)}
                aria-describedby="pool-backups-hint"
              />
              <Label htmlFor="pool-backups">{t("pools.storeBackups")}</Label>
            </div>
            <p id="pool-backups-hint" className="text-xs text-muted-foreground">
              {t("pools.storeBackupsHint")}
            </p>
          </div>
        )}
      </FormSection>
      <FormSection title={t("pools.nodes")}>
        <fieldset
          className="flex flex-col gap-2"
          aria-describedby={errors.nodes ? "pool-nodes-error" : undefined}
        >
          {/* 구획 제목이 이름을 보인다 — 묶음 이름은 읽어 주기에만 */}
          <legend className="sr-only">{t("pools.nodes")}</legend>
          {!nodes.isSuccess && <ListPending error={nodes.error} />}
          {(nodes.data ?? []).map((node) => (
            <div key={node.id} className="flex items-center gap-2">
              <Checkbox
                id={`pool-node-${node.id}`}
                checked={chosen.includes(node.id)}
                onCheckedChange={(v) =>
                  setChosen((c) =>
                    v === true ? [...c, node.id] : c.filter((id) => id !== node.id),
                  )
                }
              />
              <Label htmlFor={`pool-node-${node.id}`}>{node.name}</Label>
            </div>
          ))}
          <p className="text-xs text-muted-foreground">{t("pools.nodesHint")}</p>
          {errors.nodes && (
            <p id="pool-nodes-error" className="text-xs text-destructive">
              {t(errors.nodes)}
            </p>
          )}
        </fieldset>
      </FormSection>
    </CreateSheet>
  );
}
