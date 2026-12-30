import { useQueryClient } from "@tanstack/react-query";
import { Lock, Plus } from "lucide-react";
import { lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { RansomwareHelpButton } from "@/backups/RansomwareHelp";
import { LastGc, LastVerify, StorePhase } from "@/backupStores/chips";
import { StoreSheet } from "@/backupStores/StoreSheet";
import {
  type BackupStore,
  backendText,
  dedupRatio,
  formatRatio,
  isS3,
  refreshStores,
  shortFingerprint,
  useBackupStores,
} from "@/backupStores/stores";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { HintText } from "@/components/Hint";
import { PageHeader } from "@/components/PageHeader";
import { RowActions, useOpener } from "@/components/RowActions";
import { ChipSlot, StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { useCreateParam } from "@/lib/createParam";
import { useDrawerParam, useDrawerTarget } from "@/lib/drawerParam";
import { formatBytes } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";

/** 저장소 만들기 작성기(늦게 받는 조각 — 문구와 함께) */
const StoreCreate = lazy(() => import("@/storage/create/load").then((m) => m.loadStoreCreate()));

/** 저장소 서랍의 주소 키(`?store=<이름>` — 계획 85-7) */
export const STORE_PARAM = "store";
const PHASES = ["initializing", "ready", "failed"] as const;
/** 줄의 어림 높이(상태·검증이 두 줄) */
const FIT = { rowHeight: 56 };

/**
 * 백업·복구 › 백업 저장소(계획 68 §14 웹, 계획 85-7 — 틀 T1 + 상세 서랍): 목록(이름·상태·백엔드·암호화·스냅샷·저장 크기·중복
 * 제거율·마지막 정리·마지막 검증, 주 동작 "열기" + ⋯), 만들기 서랍, 상세 서랍(`?store=<이름>` — 설정·키·GC·검증·노드별 닿음,
 * 읽기 전용이면 scan·넘겨받기). 옛 링크 `?open=<id>`도 그 서랍을 연다. 늦게 읽는 조각이다.
 */
export function BackupStoresPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const stores = useBackupStores(perms.reads("backup-store"));
  const pools = useList("storage-pool");
  // 만들기 작성기: 비슷하게 만들기의 원본(이름) — 빈 글이면 새로
  const [creating, setCreating] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<BackupStore | null>(null);
  const write = perms.has("storage.config");
  useCreateParam(({ from }) => setCreating(from ?? ""), write, stores.isSuccess && pools.isSuccess);
  const items = [...(stores.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));
  const state = useTableState("backup-stores");
  const drawer = useDrawerParam(STORE_PARAM);
  const opener = useOpener();
  const open = useDrawerTarget(drawer, stores.data, {
    back: opener.back,
    opener: opener.ref,
    fallback: "backup-stores-title",
    missing: (name) => t("backupStores.notFound", { name }),
  });
  // 옛 링크(작업·경보의 `?open=<id>`): 목록을 읽은 뒤 이름을 찾아 서랍 주소로 바꿔 쓴다
  const [params, setParams] = useSearchParams();
  const legacy = params.get("open");
  useEffect(() => {
    if (legacy === null || stores.data === undefined) {
      return;
    }
    const found = stores.data.find((s) => s.id === legacy || s.name === legacy);
    setParams(
      (p) => {
        p.delete("open");
        if (found) {
          p.set(STORE_PARAM, found.name);
        }
        return p;
      },
      { replace: true },
    );
  }, [legacy, stores.data, setParams]);
  const openStore = (store: BackupStore, el: HTMLElement) =>
    opener.from(el, () => drawer.open(store.name));

  const createButton = write && (
    <Button disabled={!pools.isSuccess} onClick={() => setCreating("")}>
      <Plus />
      {t("backupStores.create")}
    </Button>
  );

  const columns: Column<BackupStore>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (store) => store.name,
      className: "font-medium",
      cell: (store) => (
        <span className="inline-flex min-w-0 items-center gap-2">
          <button
            type="button"
            className="truncate rounded-sm underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
            onClick={(e) => openStore(store, e.currentTarget)}
          >
            {store.name}
          </button>
          {store.spec.read_only && (
            <StatusChip tone="neutral" hint={stateHint("store.readOnly")}>
              {t("backupStores.readOnlyBadge")}
            </StatusChip>
          )}
        </span>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (store) => store.status.phase,
      // 상태 칩 자리는 가장 긴 상태 글의 폭(초기화 중 → 준비됨으로 바뀌어도 열이 흔들리지 않게)
      cell: (store) => (
        <ChipSlot labels={PHASES.map((p) => t(`backupStores.phase.${p}`))}>
          <StorePhase store={store} />
        </ChipSlot>
      ),
    },
    {
      id: "backend",
      header: t("backupStores.backend"),
      priority: 2,
      className: "max-w-64",
      cell: (store) => (
        <span className="flex min-w-0 flex-col">
          <span className="text-xs text-muted-foreground">
            {t(`backupStores.backendKind.${isS3(store) ? "s3" : "pool"}`)}
          </span>
          <span className="truncate font-mono text-xs" title={backendText(store)}>
            {backendText(store)}
          </span>
        </span>
      ),
    },
    {
      id: "encryption",
      header: t("backupStores.encryption"),
      priority: 3,
      cell: (store) => {
        const fingerprint = store.spec.encryption?.fingerprint;
        return fingerprint ? (
          <span className="flex flex-col items-start gap-0.5">
            <StatusChip tone="info" icon={Lock}>
              {t("backupStores.encrypted")}
            </StatusChip>
            <span className="font-mono text-xs text-muted-foreground" title={fingerprint}>
              {shortFingerprint(fingerprint)}
            </span>
          </span>
        ) : (
          <HintText hint={stateHint("store.plain")}>{t("backupStores.plain")}</HintText>
        );
      },
    },
    {
      id: "snapshots",
      header: t("backupStores.snapshots"),
      numeric: true,
      value: (store) => store.status.usage?.snapshots ?? -1,
      cell: (store) => store.status.usage?.snapshots ?? "—",
    },
    {
      id: "stored",
      header: t("backupStores.stored"),
      numeric: true,
      value: (store) => store.status.usage?.stored_bytes ?? -1,
      cell: (store) => (store.status.usage ? formatBytes(store.status.usage.stored_bytes) : "—"),
    },
    {
      id: "dedup",
      header: t("backupStores.dedup"),
      numeric: true,
      priority: 2,
      value: (store) => dedupRatio(store.status.usage) ?? -1,
      cell: (store) => {
        const ratio = dedupRatio(store.status.usage);
        return ratio !== undefined ? formatRatio(ratio) : "—";
      },
    },
    {
      id: "gc",
      header: t("backupStores.lastGc"),
      priority: 3.25,
      className: "whitespace-normal",
      cell: (store) => <LastGc store={store} />,
    },
    {
      id: "verify",
      header: t("backupStores.lastVerify"),
      priority: 3,
      className: "whitespace-normal",
      cell: (store) => <LastVerify store={store} />,
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (store) => (
        <RowActions
          name={store.name}
          similar={write ? (el) => opener.from(el, () => setCreating(store.name)) : null}
          items={[
            write && {
              id: "delete",
              label: t("common.delete"),
              destructive: true,
              onSelect: (el) => opener.from(el, () => setDeleting(store)),
            },
          ]}
        />
      ),
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="backup-stores-title"
        nav="/backup-stores"
        help="backupStores"
        intro={t("help.backupStores.intro")}
        actions={
          <>
            <RansomwareHelpButton />
            {createButton}
          </>
        }
      />
      <DataTable
        id="backup-stores"
        // 줄을 누르면 연다(계획 110-6 — 줄마다 "열기" 단추를 두지 않는다)
        onRowOpen={(store, el) => openStore(store, el)}
        labelledBy="backup-stores-title"
        rows={items}
        columns={columns}
        rowId={(store) => store.id}
        rowName={(store) => store.name}
        query={stores}
        state={state}
        search={(store) => `${store.name} ${backendText(store)}`}
        pageSize="fit"
        fit={FIT}
        empty={t("backupStores.empty.title")}
        emptyState={
          <EmptyState
            title={t("backupStores.empty.title")}
            description={t("backupStores.empty.description")}
            diagram="dedupStore"
            help="backupStores.page"
          />
        }
      />
      {creating !== null && (
        <Suspense fallback={null}>
          <StoreCreate
            taken={items.map((s) => s.name)}
            from={items.find((s) => s.name === creating || s.id === creating)}
            onClose={() => setCreating(null)}
          />
        </Suspense>
      )}
      {open && <StoreSheet store={open} onClose={drawer.close} />}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("backupStores.deleteTitle", { name: deleting?.name })}
        description={t("backupStores.deleteDescription")}
        confirmLabel={t("common.delete")}
        typeToConfirm={deleting?.name}
        onConfirm={async () => {
          const store = deleting!;
          await call(api.DELETE("/backup-stores/{key}", { params: { path: { key: store.id } } }));
          await refreshStores(queryClient);
          toast.success(t("backupStores.deleted", { name: store.name }));
        }}
      />
    </div>
  );
}
