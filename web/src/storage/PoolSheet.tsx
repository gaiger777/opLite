import type { TFunction } from "i18next";
import { Lock, TriangleAlert } from "lucide-react";
import { Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { ApiError, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { StoragePool, Volume } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { PolicyConfirmDialog } from "@/backups/BackupGuard";
import { MAX_LOCK_DAYS, policyDaysError } from "@/backups/locks";
import { isManagedPool, useCeph } from "@/ceph/ceph";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { FactsLine } from "@/components/FactsLine";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { PinButton } from "@/components/PinButton";
import { Section } from "@/components/Section";
import { UsageBar } from "@/components/UsageBar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { Switch } from "@/components/ui/switch";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { codeMessage, errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { PermissionsPanel } from "@/permissions/lazyPanel";
import { BackupsShared } from "@/physical/BackupsShared";
import { pairText } from "@/physical/disks";
import { KindDiagram } from "@/storage/kinds/KindDiagram";
import { usePoolKindStrings } from "@/storage/kinds/strings";
import { hasImportFolder, importFiles, POOL_IMPORT_FILES } from "@/storage/importFolder";
import { isShared, poolCapacity, poolHealth, poolLocation, poolNodes } from "@/storage/pools";
import { clusterHas } from "@/storage/san";
import { PoolStatus } from "@/storage/PoolStatus";
import { PoolHealthChip } from "@/storage/PoolHealthChip";
import { LockHostClash, SanNodeFacts, SanSettings } from "@/storage/SanParts";
import { useSanStrings } from "@/storage/sanStrings";
import { poolWipe, VOLUME_WIPE, WIPE_MODES, type WipeMode } from "@/storage/wipe";

/** 풀 상세 서랍의 주소 키(`/storage-pools?pool=local`) */
export const POOL_PARAM = "pool";
export const POOL_TABS = ["overview", "disks", "settings", "permissions"] as const;
export type PoolTab = (typeof POOL_TABS)[number];

/** 백업을 담을 수 있는 종류(디렉터리·NFS) */
export function holdsBackups(pool: StoragePool): boolean {
  return pool.spec.backend.kind === "dir" || pool.spec.backend.kind === "nfs";
}

/** "로컬 · 노드 2개" / "공유 · 노드 3개" */
export function scopeText(t: TFunction, pool: StoragePool, nodes: number): string {
  return t(isShared(pool) ? "pools.scope.shared" : "pools.scope.local", { count: nodes });
}

/**
 * 풀 상세(계획 85 틀 T2 규칙 5 — 넓은 서랍, 주소 `?pool=<이름>`): 개요(노드마다 상태·사용 — 같은 디스크를 나눠 쓰면 디스크 전체의
 * 사용이라고 말한다) · 디스크(이 풀의 볼륨) · 설정(공유·백업 스위치와 설명, 잠금 정책) · 권한. 목록 줄의 스위치·권한 단추가 여기로
 * 왔다(진단 §3.5).
 */
export function PoolSheet({
  pool,
  tab,
  onTab,
  onClose,
}: {
  pool: StoragePool;
  tab: string | null;
  onTab(tab: PoolTab): void;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const nodes = useList("node");
  const ceph = useCeph();
  const delegates = perms.has("permission.modify", objectTarget("storage-pool", pool));
  const tabs = POOL_TABS.filter((id) => id !== "permissions" || delegates);
  const current: PoolTab = tabs.find((id) => id === tab) ?? "overview";
  const list = poolNodes(pool, nodes.data ?? []);
  const { health, ready, total } = poolHealth(list);
  const kindStrings = usePoolKindStrings();
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="xl" className="overflow-y-auto">
        <div className="flex items-start gap-4 px-4 pt-4 pr-12">
          <div className="flex min-w-0 flex-1 flex-col gap-2">
            <div className="flex min-w-0 flex-wrap items-center gap-2">
              <SheetTitle className="min-w-0 truncate text-lg">{pool.name}</SheetTitle>
              <PinButton
                resource={{ kind: "storage-pool", id: pool.id, name: pool.name }}
                shortcut={false}
              />
              {nodes.isSuccess && <PoolHealthChip health={health} ready={ready} total={total} />}
            </div>
            <SheetDescription asChild>
              <div>
                <FactsLine
                  facts={[
                    { label: t("pools.kind"), value: t(`pools.kinds.${pool.spec.backend.kind}`) },
                    {
                      label: t("pools.location"),
                      value: <span className="font-mono text-xs">{poolLocation(pool)}</span>,
                    },
                    { label: t("pools.scope.title"), value: scopeText(t, pool, total) },
                    {
                      label: t("pools.managedCeph"),
                      value: isManagedPool(pool, ceph.data) && (
                        <Badge variant="outline">{t("pools.managedCeph")}</Badge>
                      ),
                    },
                  ]}
                />
              </div>
            </SheetDescription>
          </div>
          {/* 이 종류가 디스크를 어디에 두는지(계획 116 — 설계 §3) */}
          {kindStrings && (
            <KindDiagram
              kind={pool.spec.backend.kind}
              shared={isShared(pool)}
              className="hidden h-auto w-64 shrink-0 sm:block"
            />
          )}
        </div>
        <Tabs
          value={current}
          onValueChange={(value) => onTab(value as PoolTab)}
          className="px-4 pb-4"
        >
          <TabsList>
            {tabs.map((id) => (
              <TabsTrigger key={id} value={id}>
                {t(`pools.tab.${id}`)}
              </TabsTrigger>
            ))}
          </TabsList>
          <TabsContent value="overview">
            <PoolOverview pool={pool} />
          </TabsContent>
          <TabsContent value="disks">
            <PoolDisks pool={pool} />
          </TabsContent>
          <TabsContent value="settings">
            <PoolSettings pool={pool} />
          </TabsContent>
          {delegates && (
            <TabsContent value="permissions">
              <Suspense fallback={null}>
                <PermissionsPanel target={objectTarget("storage-pool", pool)} label={pool.name} />
              </Suspense>
            </TabsContent>
          )}
        </Tabs>
      </SheetContent>
    </Sheet>
  );
}

function PoolOverview({ pool }: { pool: StoragePool }) {
  const { t } = useTranslation();
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const volumes = useList("volume");
  const backups = useList("backup");
  const nodeList = nodes.data ?? [];
  const caps = poolCapacity(pool, nodeList);
  const shared = isShared(pool);
  const volumeCount = volumes.isSuccess
    ? volumes.data.filter((v) => v.spec.pool === pool.name).length
    : undefined;
  const backupCount = backups.isSuccess
    ? backups.data.filter((b) => b.spec.pool === pool.name).length
    : undefined;
  // 백업 풀이 VM 디스크 풀(백업 풀이 아닌 풀)과 같은 디스크에 있다
  const backupsMixed = (others: string[]) =>
    pool.spec.backups === true &&
    others.some((name) => pools.data?.find((p) => p.name === name)?.spec.backups !== true);
  const capOf = (name: string) => (shared ? caps[0] : caps.find((c) => c.node === name));
  // 공유 LVM: 노드마다 이니시에이터·세션·VG UUID·잠금·host_id와 host_id 겹침 띠(계획 91 — 문구는 늦게 받는 `san` 묶음)
  const san = useSanStrings() && pool.spec.backend.kind === "lvm-shared";
  const list = poolNodes(pool, nodeList);
  // 가져오기 폴더(계획 97): 파일 풀이고 모든 노드가 알면 그 폴더와 파일 수
  const folder =
    hasImportFolder(pool) && clusterHas(nodeList, POOL_IMPORT_FILES)
      ? [...importFiles([pool], nodeList, false), ...importFiles([pool], nodeList, true)].length
      : undefined;
  return (
    <div className="flex flex-col gap-5 pt-2">
      <Section
        level={3}
        title={t("pools.overview.nodes")}
        description={(pool.spec.nodes ?? []).length === 0 ? t("pools.allNodes") : undefined}
      >
        {san && <LockHostClash nodes={list} />}
        <ul className="flex flex-col divide-y rounded-lg border">
          {list.map((n) => {
            const c = !n.offline && n.state?.ready ? capOf(n.name) : undefined;
            return (
              <li
                key={n.id}
                data-pool-node={n.name}
                className="grid grid-cols-1 gap-x-4 gap-y-1 px-3 py-2 text-sm sm:grid-cols-[minmax(10rem,16rem)_minmax(0,1fr)]"
              >
                <PoolStatus name={n.name} state={n.state} offline={n.offline} />
                {c ? (
                  <div className="flex min-w-0 flex-col gap-0.5">
                    <UsageBar
                      label={t("pools.usageOf", { name: pool.name, node: n.name })}
                      value={c.total - c.free}
                      total={c.total}
                      text={pairText(c.total - c.free, c.total)}
                    />
                    {(c.data !== undefined || c.sharedWith.length > 0 || c.device) && (
                      <p data-pool-disk className="text-xs text-muted-foreground">
                        {[
                          !shared && c.device && t("pools.overview.device", { device: c.device }),
                          c.data !== undefined && t("disk.poolData", { size: formatBytes(c.data) }),
                          c.sharedWith.length > 0 &&
                            t("disk.sameDisk", { pools: c.sharedWith.join("·") }),
                        ]
                          .filter(Boolean)
                          .join(" · ")}
                      </p>
                    )}
                    {c.sharedWith.length > 0 && backupsMixed(c.sharedWith) && <BackupsShared />}
                  </div>
                ) : (
                  <span className="text-muted-foreground">—</span>
                )}
                {san && !n.offline && (
                  <SanNodeFacts
                    pool={pool.id}
                    node={n}
                    state={n.state}
                    portals={
                      pool.spec.backend.kind === "lvm-shared"
                        ? 1 + (pool.spec.backend.iscsi?.portals?.length ?? 0)
                        : 1
                    }
                  />
                )}
              </li>
            );
          })}
        </ul>
        {caps.some((c) => c.sharedWith.length > 0) && (
          // 같은 디스크(파일시스템)의 풀은 사용·남은 공간이 디스크 전체의 값이다 — 풀끼리 더하지 않는다
          <p data-disk-note className="text-xs text-muted-foreground">
            {t("disk.forecastPoolShared", {
              total: formatBytes(caps.find((c) => c.sharedWith.length > 0)!.total),
              pools: caps.find((c) => c.sharedWith.length > 0)!.sharedWith.join("·"),
            })}
          </p>
        )}
      </Section>
      <Section level={3} title={t("pools.overview.contents")}>
        <FactsLine
          facts={[
            {
              label: t("pools.volumes"),
              showLabel: true,
              value: volumeCount ?? "—",
            },
            {
              label: t("pools.backups"),
              showLabel: true,
              value: pool.spec.backups ? (backupCount ?? "—") : t("pools.backupsNotStored"),
            },
            {
              label: t("pools.lockTitleShort"),
              showLabel: true,
              value: pool.spec.backups
                ? pool.spec.backup_lock_days
                  ? t("pools.lockDays", { count: pool.spec.backup_lock_days })
                  : t("pools.lockOff")
                : null,
            },
            {
              label: t("pools.wipe.title"),
              showLabel: true,
              value: t(`pools.wipe.mode.${poolWipe(pool)}`),
            },
            {
              label: t("pools.importFolder"),
              showLabel: true,
              value:
                folder === undefined
                  ? null
                  : t("pools.importFolderValue", {
                      count: folder,
                      path:
                        pool.spec.backend.kind === "dir"
                          ? `${pool.spec.backend.path.replace(/\/$/, "")}/import`
                          : "import/",
                    }),
            },
          ]}
        />
      </Section>
    </div>
  );
}

function PoolDisks({ pool }: { pool: StoragePool }) {
  const { t } = useTranslation();
  const volumes = useList("volume");
  const vms = useList("vm");
  const rows = (volumes.data ?? []).filter((v) => v.spec.pool === pool.name);
  const userOf = (volume: Volume) =>
    vms.data?.find((vm) => vm.spec.disks?.some((d) => d.volume === volume.name));
  const columns: Column<Volume>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (v) => v.name,
      className: "font-medium",
      cell: (v) => (
        <Link
          to={`/volumes?q=${encodeURIComponent(v.name)}`}
          className="underline-offset-4 hover:underline"
        >
          {v.name}
        </Link>
      ),
    },
    {
      id: "size",
      header: t("volumes.size"),
      numeric: true,
      value: (v) => v.spec.size_bytes,
      cell: (v) => (v.spec.size_bytes > 0 ? formatBytes(v.spec.size_bytes) : "—"),
    },
    {
      id: "allocated",
      header: t("volumes.allocated"),
      numeric: true,
      value: (v) => v.status.allocated_bytes ?? -1,
      cell: (v) => (v.status.allocated_bytes != null ? formatBytes(v.status.allocated_bytes) : "—"),
    },
    {
      id: "vm",
      header: t("volumes.vm"),
      cell: (v) => {
        const vm = userOf(v);
        return vm ? (
          <Link
            to={`/vms/${encodeURIComponent(vm.name)}`}
            className="underline-offset-4 hover:underline"
          >
            {vm.name}
          </Link>
        ) : (
          "—"
        );
      },
    },
  ];
  return (
    <div className="pt-2">
      <DataTable
        id="pool-volumes"
        label={t("pools.disksOf", { name: pool.name })}
        rows={rows}
        columns={columns}
        rowId={(v) => v.id}
        rowName={(v) => v.name}
        query={volumes}
        empty={t("pools.noDisks")}
        columnMenu={false}
        expand={false}
      />
    </div>
  );
}

/** 설정 한 줄: 이름·설명(왼쪽) + 스위치·값(오른쪽) */
function SettingRow({
  id,
  title,
  description,
  control,
  children,
}: {
  id: string;
  title: string;
  description: string;
  control: React.ReactNode;
  children?: React.ReactNode;
}) {
  return (
    <div className="flex flex-col gap-1 py-3 first:pt-0 last:pb-0">
      <div className="flex items-start justify-between gap-4">
        <div className="flex min-w-0 flex-col gap-0.5">
          <span id={id} className="text-sm font-medium">
            {title}
          </span>
          <p className="text-[13px] text-muted-foreground">{description}</p>
        </div>
        <div className="shrink-0">{control}</div>
      </div>
      {children}
    </div>
  );
}

function PoolSettings({ pool }: { pool: StoragePool }) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const backups = useList("backup");
  // 공유 여부는 노드의 저장소를 묶는 일이라 루트 `cluster.admin`이다(계획 62 리뷰 2, 서버도 같다).
  const admin = perms.has("cluster.admin");
  const writes = perms.has("storage.config", objectTarget("storage-pool", pool));
  const held = backups.isSuccess
    ? backups.data.filter((b) => b.spec.pool === pool.name).length
    : undefined;
  const [sharing, setSharing] = useState<boolean | null>(null);
  const [sharingOpen, setSharingOpen] = useState(false);
  const [locking, setLocking] = useState(false);
  const dir = pool.spec.backend.kind === "dir";
  const san = useSanStrings();
  const nodes = useList("node");
  const wipe = poolWipe(pool);
  const wipeKnown = clusterHas(nodes.data, VOLUME_WIPE);

  // 지울 때 데이터 지우기(계획 127-5)는 확인 없이 바꾼다(앞으로 지우는 디스크에만 쓰인다).
  async function setWipe(mode: WipeMode) {
    try {
      await call(
        api.PATCH("/storage-pools/{key}", {
          params: { path: { key: pool.id } },
          body: { wipe_on_delete: mode },
        }),
      );
      toast.success(
        t("pools.wipe.changed", { name: pool.name, mode: t(`pools.wipe.mode.${mode}`) }),
      );
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  }

  // 백업 표시는 확인 없이 바꾼다. 백업이 남은 풀은 끌 수 없다(서버가 409).
  async function setBackups(on: boolean) {
    try {
      await call(
        api.PATCH("/storage-pools/{key}", {
          params: { path: { key: pool.id } },
          body: { backups: on },
        }),
      );
      toast.success(t(on ? "pools.backupsOn" : "pools.backupsOff", { name: pool.name }));
    } catch (err) {
      // pool_in_use는 지우기와 뜻이 달라 이 동작의 문구로 보인다.
      toast.error(
        err instanceof ApiError
          ? codeMessage(t, err.code, err.message, "pools.backupsErrors")
          : errorMessage(t, err),
      );
    }
  }

  return (
    <div className="flex flex-col divide-y pt-3">
      <SettingRow
        id="pool-sharing"
        title={t("pools.shared")}
        description={
          dir
            ? t("pools.settings.sharedDir")
            : t(isShared(pool) ? "pools.settings.alwaysShared" : "pools.settings.alwaysLocal")
        }
        control={
          dir && admin ? (
            <Switch
              aria-label={t("pools.sharedNamed", { name: pool.name })}
              checked={isShared(pool)}
              onCheckedChange={(shared) => {
                setSharing(shared);
                setSharingOpen(true);
              }}
            />
          ) : (
            <span className="text-sm">
              {t(isShared(pool) ? "pools.sharedState" : "pools.localState")}
            </span>
          )
        }
      >
        {dir && !admin && (
          <p className="text-xs text-muted-foreground">{t("pools.settings.sharedAdminOnly")}</p>
        )}
      </SettingRow>
      <SettingRow
        id="pool-backups"
        title={t("pools.storeBackups")}
        description={
          holdsBackups(pool) ? t("pools.storeBackupsHint") : t("pools.settings.noBackupKind")
        }
        control={
          writes && holdsBackups(pool) ? (
            <Switch
              aria-label={t("pools.backupsNamed", { name: pool.name })}
              checked={pool.spec.backups === true}
              onCheckedChange={(on) => void setBackups(on)}
            />
          ) : (
            <span className="text-sm">{pool.spec.backups ? t("pools.backupsState") : "—"}</span>
          )
        }
      >
        {held !== undefined && held > 0 && (
          <p className="text-xs text-muted-foreground">
            {t("pools.holdsBackups", { count: held })} · {t("pools.settings.backupsKeep")}
          </p>
        )}
      </SettingRow>
      {pool.spec.backups && (
        <SettingRow
          id="pool-lock"
          title={t("pools.lockEdit")}
          description={t("pools.lockDescription")}
          control={
            <span className="inline-flex items-center gap-2 text-sm">
              {pool.spec.backup_lock_days ? (
                <span className="inline-flex items-center gap-1">
                  <Lock aria-hidden className="size-3" />
                  {t("pools.lockDays", { count: pool.spec.backup_lock_days })}
                </span>
              ) : (
                t("pools.lockOff")
              )}
              {/* 정책은 그 풀의 백업을 모두 잠가 되돌릴 수 없다 — 손 잠금처럼 루트 `backup.lock`도 든다(서버도 같다). */}
              {writes && perms.has("backup.lock") && (
                <Button
                  variant="outline"
                  size="sm"
                  aria-label={t("pools.lockEditNamed", { name: pool.name })}
                  onClick={() => setLocking(true)}
                >
                  {t("pools.lockChange")}
                </Button>
              )}
            </span>
          }
        />
      )}
      <SettingRow
        id="pool-wipe"
        title={t("pools.wipe.title")}
        description={t("pools.wipe.help")}
        control={
          // `none`이 아닌 값은 모든 노드가 알아야 받는다(서버 409) — 모르면 지금 값만 보인다.
          writes && (wipeKnown || wipe !== "none") ? (
            <NativeSelect
              aria-labelledby="pool-wipe"
              value={wipe}
              onChange={(e) => void setWipe(e.target.value as WipeMode)}
            >
              {WIPE_MODES.filter((m) => wipeKnown || m === "none" || m === wipe).map((m) => (
                <NativeSelectOption key={m} value={m}>
                  {t(`pools.wipe.mode.${m}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          ) : (
            <span className="text-sm">{t(`pools.wipe.mode.${wipe}`)}</span>
          )
        }
      >
        {wipe !== "none" && (
          <p className="text-xs text-muted-foreground">{t(`pools.wipe.detail.${wipe}`)}</p>
        )}
      </SettingRow>
      {san && <SanSettings pool={pool} />}
      {locking && <PoolLockDialog pool={pool} onClose={() => setLocking(false)} />}
      <ConfirmDialog
        open={sharingOpen}
        onOpenChange={setSharingOpen}
        title={t(sharing ? "pools.makeSharedTitle" : "pools.makeLocalTitle", {
          name: pool.name,
        })}
        description={
          sharing
            ? t("pools.makeSharedDescription", { path: poolLocation(pool) })
            : t("pools.makeLocalDescription")
        }
        confirmLabel={t(sharing ? "pools.makeShared" : "pools.makeLocal")}
        onConfirm={async () => {
          const shared = sharing === true;
          try {
            await call(
              api.PATCH("/storage-pools/{key}", {
                params: { path: { key: pool.id } },
                body: { shared },
              }),
            );
          } catch (err) {
            // pool_in_use는 지우기와 뜻이 달라 이 동작의 문구로 보인다.
            throw err instanceof ApiError
              ? new Error(codeMessage(t, err.code, err.message, "pools.sharingErrors"))
              : err;
          }
          toast.success(t(shared ? "pools.madeShared" : "pools.madeLocal", { name: pool.name }));
        }}
      />
    </div>
  );
}

/** 목록 "사용" 칸 옆의 주의: 백업이 VM 디스크와 같은 디스크에 있다(글은 풍선·읽어 주기) */
export function BackupsSharedIcon() {
  const { t } = useTranslation();
  return (
    <span title={t("disk.backupsShared")} className="inline-flex shrink-0">
      <TriangleAlert aria-hidden className="size-3.5 text-warning" />
      <span className="sr-only">{t("disk.backupsShared")}</span>
    </span>
  );
}

/**
 * 백업 풀의 잠금 정책 날 수(계획 78 `backup_lock_days`): 비면 끔. 정책은 늘리기·켜기만 되므로(서버 409
 * `lock_policy_decrease`) 지금 값보다 작게 고르지 못하고 줄일 수 없다는 경고를 보인다. 켜면 이미 있는 백업도 곧바로 잠기므로
 * 저장 전에 몇 개가 언제까지 잠기는지 보이고 풀 이름을 치게 한다(리뷰 1 웹 중요 1).
 */
function PoolLockDialog({ pool, onClose }: { pool: StoragePool; onClose(): void }) {
  const api = useApi();
  const { t } = useTranslation();
  const current = pool.spec.backup_lock_days;
  const [days, setDays] = useState(current ? String(current) : "");
  const [confirming, setConfirming] = useState(false);
  const error = policyDaysError(days, current);
  const unchanged = days.trim() === (current ? String(current) : "");

  async function submit() {
    if (!error) {
      setConfirming(true);
    }
    return false;
  }

  return (
    <FormDialog
      title={t("pools.lockTitle", { name: pool.name })}
      description={t("pools.lockDescription")}
      submitLabel={t("common.save")}
      submitDisabled={unchanged || error !== null}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field
        id="pool-lock-days"
        label={t("pools.lockLabel")}
        error={error ?? undefined}
        errorValues={current ? { days: String(current) } : undefined}
        help={t(current ? "help.pools.lockSet" : "help.pools.lock", { days: current })}
        info="backupStores.immutable"
      >
        {(a11y) => (
          <Input
            id="pool-lock-days"
            type="number"
            inputMode="numeric"
            min={current ?? 1}
            max={MAX_LOCK_DAYS}
            placeholder={t("backupStores.immutablePlaceholder")}
            value={days}
            onChange={(e) => setDays(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <p className="rounded-md border border-warning/40 bg-warning-soft px-3 py-2 text-xs text-warning-fg">
        {t("backups.policy.warning")}
      </p>
      {confirming && (
        <PolicyConfirmDialog
          open
          target={{ kind: "pool", name: pool.name }}
          days={Number(days.trim())}
          onOpenChange={setConfirming}
          onConfirm={async () => {
            await call(
              api.PATCH("/storage-pools/{key}", {
                params: { path: { key: pool.id } },
                body: { backup_lock_days: Number(days.trim()) },
              }),
            );
            toast.success(t("pools.lockSaved", { name: pool.name, count: Number(days.trim()) }));
            onClose();
          }}
        />
      )}
    </FormDialog>
  );
}
