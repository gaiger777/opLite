// 스토리지 › 공유 폴더(계획 194): 여러 VM이 함께 쓰는 폴더를 CephFS·NFS 풀에 만든다. 쓰기는 `storage.allocate`, VM에 붙이기는 VM의
// 하드웨어 탭에서 한다. 크기 제한과 스냅샷은 Orbivisor가 만든 CephFS에서만 된다.
import { useQueryClient } from "@tanstack/react-query";
import { FolderSync, Plus, Trash2 } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CreateSheet } from "@/components/CreateSheet";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { PageHeader } from "@/components/PageHeader";
import { useRows } from "@/components/Pager";
import { useOpener } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { useClusterFeature } from "@/flows/feature";
import { FolderSelect, useNewFolder } from "@/folders/FolderSelect";
import { formatBytes } from "@/lib/format";
import { validName } from "@/lib/validName";
import {
  managedFs,
  type SharedFolder,
  shareErrors,
  shareLimits,
  sharePools,
  SHARES_FEATURE,
  SHARES_KEY,
  shareState,
  type ShareValues,
  usersOf,
  useShares,
} from "@/shares/shares";
import { stateHint } from "@/stateHints/stateHint";
import { trackTask } from "@/tasks/tasks";

const TONE = { ready: "success", creating: "info", deleting: "info", failed: "danger" } as const;
const GIB = 1024 ** 3;

export function SharesPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const old = useClusterFeature(SHARES_FEATURE) === "no";
  const queryClient = useQueryClient();
  const shares = useShares(!old);
  const pools = useList("storage-pool");
  const vms = useList("vm");
  const state = useTableState("shares");
  const opener = useOpener();
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<SharedFolder | null>(null);
  const [deleting, setDeleting] = useState<SharedFolder | null>(null);
  // 스냅샷 서랍은 살아 있는 목록에서 찾아 지금 목록을 보인다.
  const [snapshots, setSnapshots] = useState<string | null>(null);
  const open = shares.data?.find((s) => s.id === snapshots);
  const managed = (s: SharedFolder) => managedFs(pools.data?.find((p) => p.name === s.spec.pool));
  const can = (s: SharedFolder) => perms.has("storage.allocate", objectTarget("shared-folder", s));
  const users = (s: SharedFolder) => usersOf(s.name, vms.data ?? []);

  const columns: Column<SharedFolder>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (s) => s.name,
      className: "font-medium",
      cell: (s) => s.name,
    },
    {
      id: "state",
      header: t("common.state"),
      value: shareState,
      cell: (s) => (
        <div className="flex max-w-72 flex-col items-start gap-1 whitespace-normal">
          <StatusChip
            tone={TONE[shareState(s)]}
            hint={shareState(s) === "failed" && stateHint("share.failed")}
          >
            {t(`shares.state.${shareState(s)}`)}
          </StatusChip>
          {s.status.error && (
            <span className="text-xs text-muted-foreground">{s.status.error}</span>
          )}
        </div>
      ),
    },
    { id: "pool", header: t("volumes.pool"), value: (s) => s.spec.pool, cell: (s) => s.spec.pool },
    {
      id: "used",
      header: t("shares.used"),
      numeric: true,
      value: (s) => s.status.used_bytes ?? -1,
      cell: (s) => {
        const used = s.status.used_bytes;
        const limit = s.spec.quota_bytes;
        if (used === undefined) {
          return limit ? `— / ${formatBytes(limit)}` : "—";
        }
        return limit ? `${formatBytes(used)} / ${formatBytes(limit)}` : formatBytes(used);
      },
    },
    {
      id: "vms",
      header: t("shares.vms"),
      value: (s) => users(s).length,
      cell: (s) =>
        users(s)
          .map((vm) => vm.name)
          .join(", ") || "—",
    },
    {
      id: "snapshots",
      header: t("shares.snapshots"),
      priority: 2,
      value: (s) => s.status.snapshots?.length ?? 0,
      cell: (s) => {
        if (!managed(s)) {
          return "—";
        }
        const plan = s.spec.snapshots;
        return (
          <div className="flex flex-col">
            <span className="tabular-nums">{s.status.snapshots?.length ?? 0}</span>
            {plan && (
              <span className="text-xs text-muted-foreground">
                {t("shares.plan", { hours: plan.every_hours, keep: plan.keep })}
              </span>
            )}
          </div>
        );
      },
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (s) => (
        <ConfigRowActions
          target={{ kind: "shared-folder", id: s.id, name: s.name }}
          primary={
            can(s) &&
            managed(s) &&
            !s.status.deleting && {
              id: "edit",
              label: t("table.edit"),
              onSelect: (el) => opener.from(el, () => setEditing(s)),
            }
          }
          items={[
            managed(s) && {
              id: "snapshots",
              label: t("shares.snapshots"),
              onSelect: (el) => opener.from(el, () => setSnapshots(s.id)),
            },
            can(s) && {
              id: "delete",
              label: t("common.delete"),
              destructive: true,
              reason: users(s).length > 0 ? t("shares.inUse") : undefined,
              onSelect: (el) => opener.from(el, () => setDeleting(s)),
            },
          ]}
        />
      ),
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="shares-title"
        nav="/shares"
        intro={t("shares.intro")}
        actions={
          perms.anywhere("storage.allocate") &&
          !old && (
            <Button onClick={() => setCreating(true)}>
              <Plus />
              {t("shares.create")}
            </Button>
          )
        }
      />
      {old ? (
        <EmptyState icon={FolderSync} title={t("shares.old")} description={t("shares.oldHint")} />
      ) : (
        <DataTable
          id="shares"
          labelledBy="shares-title"
          rows={shares.data ?? []}
          columns={columns}
          rowId={(s) => s.id}
          rowName={(s) => s.name}
          query={shares}
          state={state}
          search={(s) => `${s.name} ${s.spec.pool}`}
          empty={t("shares.empty")}
          emptyState={
            <EmptyState
              icon={FolderSync}
              help="shares.page"
              title={t("shares.empty")}
              description={t("shares.emptyHint")}
            />
          }
        />
      )}
      {creating && <ShareSheet onClose={() => setCreating(false)} />}
      {editing && (
        <ShareSheet
          share={editing}
          onClose={() => {
            setEditing(null);
            opener.back();
          }}
        />
      )}
      {open && (
        <SnapshotsSheet
          share={open}
          write={can(open)}
          onClose={() => {
            setSnapshots(null);
            opener.back();
          }}
        />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("shares.deleteTitle", { name: deleting?.name })}
        description={t("shares.deleteHint")}
        confirmLabel={t("common.delete")}
        typeToConfirm={deleting?.name}
        onConfirm={async () => {
          const s = deleting!;
          const task = await call(
            api.DELETE("/shares/{key}", {
              params: { path: { key: s.id }, header: { "If-Match": s.revision } },
            }),
          );
          trackTask(task, t("tasks.op.share-delete", { target: s.name }));
          await queryClient.invalidateQueries({ queryKey: SHARES_KEY });
        }}
      />
    </div>
  );
}

/** 생성, 또는 `share`의 크기 제한·스냅샷 일정 수정 */
function ShareSheet({ share, onClose }: { share?: SharedFolder; onClose(): void }) {
  const { t } = useTranslation();
  const id = useId();
  const queryClient = useQueryClient();
  const pools = sharePools(useList("storage-pool").data ?? []);
  const folder = useNewFolder("storage", "storage.allocate");
  const [name, setName] = useState("");
  const [chosen, setChosen] = useState("");
  const [tried, setTried] = useState(false);
  const quota = share?.spec.quota_bytes;
  const plan = share?.spec.snapshots;
  const shownLimit = quota ? String(+(quota / GIB).toFixed(3)) : "";
  const [v, setV] = useState<ShareValues>({
    limit: shownLimit,
    scheduled: !!plan,
    hours: String(plan?.every_hours ?? 24),
    keep: String(plan?.keep ?? 7),
  });
  const set = (patch: Partial<ShareValues>) => setV((o) => ({ ...o, ...patch }));
  // 크기 제한과 스냅샷이 되는 풀을 먼저 고른다.
  const poolName = share?.spec.pool ?? (chosen || (pools.find(managedFs) ?? pools[0])?.name || "");
  const managed = managedFs(pools.find((p) => p.name === poolName));
  const errors = {
    name: !share && !validName(name) ? "forms.name" : undefined,
    pool: !share && poolName === "" ? "shares.errors.pool" : undefined,
    ...(managed ? shareErrors(v) : {}),
  } as Record<"name" | "pool" | "limit" | "hours" | "keep", string | undefined>;
  const error = (key: keyof typeof errors) => (tried ? errors[key] : undefined);

  const input = (key: "limit" | "hours" | "keep", label: string, help?: string) => (
    <Field id={`${id}-${key}`} label={label} help={help} error={error(key)}>
      {(a11y) => (
        <Input
          id={`${id}-${key}`}
          autoComplete="off"
          inputMode="decimal"
          value={v[key]}
          onChange={(e) => set({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );

  return (
    <CreateSheet
      title={share ? t("shares.editTitle", { name: share.name }) : t("shares.create")}
      submitLabel={share ? t("common.save") : t("shares.create")}
      onClose={onClose}
      onSubmit={async () => {
        setTried(true);
        if (Object.values(errors).some(Boolean)) {
          return false;
        }
        const limits = shareLimits(v);
        if (share) {
          // 보인 값은 반올림한 것이다. 고치지 않았으면 보내지 않는다.
          const body: Partial<typeof limits> = { ...limits };
          if (v.limit === shownLimit) delete body.quota_bytes;
          const task = await call(
            api.PATCH("/shares/{key}", {
              params: { path: { key: share.id }, header: { "If-Match": share.revision } },
              body,
            }),
          );
          trackTask(task, t("tasks.op.share-update", { target: share.name }));
        } else {
          const { quota_bytes, snapshots } = limits;
          const task = await call(
            api.POST("/shares", {
              body: {
                name,
                spec: {
                  pool: poolName,
                  ...(folder.value && { folder: folder.value }),
                  ...(managed && quota_bytes !== null && { quota_bytes }),
                  ...(managed && snapshots && { snapshots }),
                },
              },
            }),
          );
          trackTask(task, t("tasks.op.share-create", { target: name }));
        }
        await queryClient.invalidateQueries({ queryKey: SHARES_KEY });
      }}
    >
      {!share && (
        <>
          <Field id={`${id}-name`} label={t("common.name")} error={error("name")}>
            {(a11y) => (
              <Input
                id={`${id}-name`}
                autoComplete="off"
                value={name}
                onChange={(e) => setName(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
          <FolderSelect id={`${id}-folder`} state={folder} />
          <Field
            id={`${id}-pool`}
            label={t("volumes.pool")}
            help={pools.length === 0 ? t("shares.noPool") : managed ? undefined : t("shares.plain")}
            error={error("pool")}
          >
            {(a11y) => (
              <NativeSelect
                id={`${id}-pool`}
                className="w-full"
                value={poolName}
                disabled={pools.length === 0}
                onChange={(e) => setChosen(e.target.value)}
                {...a11y}
              >
                {pools.map((p) => (
                  <NativeSelectOption key={p.id} value={p.name}>
                    {`${p.name} (${p.spec.backend.kind === "nfs" ? "NFS" : "CephFS"})`}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
        </>
      )}
      {managed && (
        <>
          {input("limit", t("shares.limit"), t("shares.limitHint"))}
          <label className="flex items-start gap-2 text-sm">
            <input
              type="checkbox"
              className="mt-0.5"
              checked={v.scheduled}
              onChange={(e) => set({ scheduled: e.target.checked })}
            />
            <span className="flex flex-col">
              {t("shares.scheduled")}
              <span className="text-xs text-muted-foreground">{t("shares.scheduledHint")}</span>
            </span>
          </label>
          {v.scheduled && (
            <div className="grid grid-cols-2 gap-4">
              {input("hours", t("shares.hours"))}
              {input("keep", t("shares.keep"))}
            </div>
          )}
        </>
      )}
      <p className="text-sm text-muted-foreground">{t("shares.noBackup")}</p>
    </CreateSheet>
  );
}

function SnapshotsSheet({
  share,
  write,
  onClose,
}: {
  share: SharedFolder;
  write: boolean;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const queryClient = useQueryClient();
  const opener = useOpener();
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [tried, setTried] = useState(false);
  const [deleting, setDeleting] = useState<string | null>(null);
  const list = [...(share.status.snapshots ?? [])].sort((a, b) => b.created_at - a.created_at);
  const { rows, pager } = useRows("share-snapshots", list);
  return (
    <Sheet open onOpenChange={(o) => !o && onClose()}>
      <SheetContent size="lg">
        <SheetTitle>{t("shares.snapshotsOf", { name: share.name })}</SheetTitle>
        <SheetDescription>{t("shares.snapshotsHint")}</SheetDescription>
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-4 pb-4">
          {write && (
            <Button
              variant="outline"
              size="sm"
              className="self-end"
              disabled={!share.status.ready || !!share.status.deleting}
              onClick={(e) => opener.from(e.currentTarget, () => setAdding(true))}
            >
              <Plus />
              {t("shares.takeSnapshot")}
            </Button>
          )}
          {list.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("shares.noSnapshots")}</p>
          ) : (
            <Table aria-label={t("shares.snapshots")}>
              <TableHeader>
                <TableRow>
                  <TableHead>{t("common.name")}</TableHead>
                  <TableHead>{t("shares.takenAt")}</TableHead>
                  {write && (
                    <TableHead>
                      <span className="sr-only">{t("vms.actions")}</span>
                    </TableHead>
                  )}
                </TableRow>
              </TableHeader>
              <TableBody>
                {rows.map((s) => (
                  <TableRow key={s.name}>
                    <TableCell>
                      {s.name}
                      {s.scheduled && (
                        <span className="block text-xs text-muted-foreground">
                          {t("shares.bySchedule")}
                        </span>
                      )}
                    </TableCell>
                    <TableCell>
                      <Stamp time={new Date(s.created_at)} />
                    </TableCell>
                    {write && (
                      <TableCell className="text-right">
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          aria-label={t("shares.deleteSnapshotNamed", { name: s.name })}
                          onClick={(e) => opener.from(e.currentTarget, () => setDeleting(s.name))}
                        >
                          <Trash2 />
                        </Button>
                      </TableCell>
                    )}
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          )}
          {pager}
        </div>
        {adding && (
          <CreateSheet
            title={t("shares.takeSnapshot")}
            submitLabel={t("shares.takeSnapshot")}
            returnFocus={opener.ref}
            onClose={() => {
              setAdding(false);
              setName("");
              setTried(false);
            }}
            onSubmit={async () => {
              setTried(true);
              if (!validName(name)) {
                return false;
              }
              const task = await call(
                api.POST("/shares/{key}/snapshots", {
                  params: { path: { key: share.id } },
                  body: { name },
                }),
              );
              trackTask(task, t("tasks.op.share-snapshot-create", { target: share.name, name }));
              await queryClient.invalidateQueries({ queryKey: SHARES_KEY });
            }}
          >
            <Field
              id={`${id}-snapshot`}
              label={t("common.name")}
              error={tried && !validName(name) ? "forms.name" : undefined}
            >
              {(a11y) => (
                <Input
                  id={`${id}-snapshot`}
                  autoComplete="off"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
          </CreateSheet>
        )}
        <ConfirmDialog
          open={deleting !== null}
          onOpenChange={(o) => !o && setDeleting(null)}
          returnFocus={opener.ref}
          title={t("shares.deleteSnapshotTitle", { name: deleting })}
          description={t("shares.deleteSnapshotHint")}
          confirmLabel={t("common.delete")}
          onConfirm={async () => {
            const task = await call(
              api.DELETE("/shares/{key}/snapshots/{name}", {
                params: { path: { key: share.id, name: deleting! } },
              }),
            );
            trackTask(
              task,
              t("tasks.op.share-snapshot-delete", { target: share.name, name: deleting }),
            );
            await queryClient.invalidateQueries({ queryKey: SHARES_KEY });
          }}
        />
      </SheetContent>
    </Sheet>
  );
}
