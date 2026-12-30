import { useQueryClient } from "@tanstack/react-query";
import { Plus, Server } from "lucide-react";
import { lazy, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { RowActions } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { useCreateParam } from "@/lib/createParam";
import { shortFingerprint } from "@/backupStores/stores";
import { stateHint } from "@/stateHints/stateHint";
import {
  localized,
  refreshVmware,
  useSources,
  vmwareErrorText,
  type VmwareSource,
} from "@/vmware/api";
import { SourceDialog } from "@/vmware/SourceDialog";

// 더하기 빠른 카드(만들기 개편 CX-8) — 조각과 문구는 처음 펼칠 때 받는다.
const QuickVmwareSource = lazy(() =>
  import("@/remotes/create/load").then((m) => m.loadQuickVmwareSource()),
);

/** 원본 상태 칩: 마지막 확인이 실패했으면 그 까닭, 무료 ESXi면 읽기만 */
function SourceState({ source }: { source: VmwareSource }) {
  const { t } = useTranslation();
  const status = source.status;
  if (status.error) {
    return (
      <span className="flex flex-col items-start gap-0.5">
        <StatusChip tone="danger" hint={stateHint("vmware.sourceError")}>
          {t("vmware.source.state.error")}
        </StatusChip>
        <span className="max-w-xs text-xs whitespace-normal break-words text-destructive">
          {status.error}
        </span>
      </span>
    );
  }
  if (status.restricted) {
    return (
      <StatusChip tone="warning" hint={stateHint("vmware.sourceRestricted")}>
        {t("vmware.source.state.restricted")}
      </StatusChip>
    );
  }
  return status.checked_at ? (
    <StatusChip tone="success">{t("vmware.source.state.ok")}</StatusChip>
  ) : (
    <StatusChip tone="neutral" hint={stateHint("vmware.sourceUnknown")}>
      {t("vmware.source.state.unknown")}
    </StatusChip>
  );
}

/**
 * 가상 머신 › 가져오기 › VMware 원본(계획 72 §13): 저장한 vCenter·ESXi 연결(비밀번호 없는 보기), 더하기(지문 확인)·고치기·
 * 다시 확인·지우기. 바꾸기는 루트 `cluster.admin`이다. 늦게 읽는 조각이다.
 */
export function SourcesPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const sources = useSources(perms.reads("vmware-source"));
  const admin = perms.has("cluster.admin");
  // 빠른 카드: 한 번 펼치면 남겨 둔다(접어도 값이 남게) — 없음은 아직 펼친 적 없음
  const [adding, setAdding] = useState<boolean | null>(null);
  const opener = useRef<HTMLElement | null>(null);
  const [editing, setEditing] = useState<VmwareSource | null>(null);
  const [deleting, setDeleting] = useState<VmwareSource | null>(null);
  const [checking, setChecking] = useState<string | null>(null);
  const state = useTableState("vmware-sources");
  useCreateParam(() => setAdding(true), admin, sources.isSuccess);
  const items = [...(sources.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));

  async function check(source: VmwareSource) {
    setChecking(source.id);
    try {
      const checked = await call(
        api.POST("/vmware-sources/{key}/actions/check", { params: { path: { key: source.id } } }),
      );
      toast.success(
        t("vmware.source.checked", {
          name: source.name,
          kind: t(`vmware.source.kind.${checked.status.kind ?? "vcenter"}`),
          version: checked.status.version ?? "",
        }),
      );
    } catch (err) {
      toast.error(vmwareErrorText(t, err));
    } finally {
      setChecking(null);
      await refreshVmware(queryClient);
    }
  }

  const columns: Column<VmwareSource>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (source) => source.name,
      className: "font-medium",
      cell: (source) => source.name,
    },
    {
      id: "address",
      header: t("vmware.source.address"),
      className: "font-mono text-xs",
      cell: (source) =>
        source.spec.port === 443 ? source.spec.host : `${source.spec.host}:${source.spec.port}`,
    },
    { id: "user", header: t("vmware.source.user"), cell: (source) => source.spec.user },
    {
      id: "product",
      header: t("vmware.source.product"),
      cell: (source) =>
        source.status.kind
          ? `${t(`vmware.source.kind.${source.status.kind}`)} ${source.status.version ?? ""}`.trim()
          : "—",
    },
    {
      id: "transport",
      header: t("vmware.source.transport"),
      priority: 2,
      cell: (source) =>
        t(
          typeof source.spec.transport === "object"
            ? "vmware.source.transportVddk"
            : "vmware.source.transportFolder",
        ),
    },
    {
      id: "fingerprint",
      header: t("vmware.source.fingerprintShort"),
      priority: 3,
      cell: (source) => (
        <span className="font-mono text-xs text-muted-foreground" title={source.spec.fingerprint}>
          {shortFingerprint(source.spec.fingerprint)}
        </span>
      ),
    },
    {
      id: "checkedAt",
      header: t("vmware.source.checkedAt"),
      priority: 2,
      value: (source) => source.status.checked_at ?? 0,
      cell: (source) =>
        source.status.checked_at ? <Stamp time={new Date(source.status.checked_at * 1000)} /> : "—",
    },
    {
      id: "state",
      header: t("common.state"),
      cell: (source) => <SourceState source={source} />,
    },
    ...(admin
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: (source: VmwareSource) => (
              <RowActions
                name={source.name}
                primary={{
                  id: "edit",
                  label: t("table.edit"),
                  onSelect: () => setEditing(source),
                }}
                items={[
                  {
                    id: "check",
                    label: t("vmware.wizard.recheck"),
                    reason: checking === source.id ? t("common.loading") : null,
                    onSelect: () => void check(source),
                  },
                  {
                    id: "delete",
                    label: t("common.delete"),
                    destructive: true,
                    onSelect: () => setDeleting(source),
                  },
                ]}
              />
            ),
          } satisfies Column<VmwareSource>,
        ]
      : []),
  ];

  const addButton = admin && (
    <Button
      aria-expanded={adding === true}
      onClick={(e) => {
        opener.current = e.currentTarget;
        setAdding(true);
      }}
    >
      <Plus />
      {t("vmware.source.add")}
    </Button>
  );

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="vmware-sources-title"
        nav="/migrations/sources"
        help="vmwareSources"
        intro={t("vmware.help.sourcesIntro")}
        actions={addButton}
      />
      {adding !== null && (
        <Suspense fallback={null}>
          <QuickVmwareSource
            open={adding}
            onOpenChange={(open) => {
              setAdding(open);
              if (!open) {
                setTimeout(() => opener.current?.isConnected && opener.current.focus());
              }
            }}
            taken={items.map((s) => s.name)}
          />
        </Suspense>
      )}
      {sources.data === undefined ? (
        <ListPending error={sources.error} />
      ) : items.length === 0 ? (
        <EmptyState
          icon={Server}
          title={t("vmware.sources.empty")}
          description={t("vmware.help.sourcesEmpty")}
          help="vmwareSources.page"
        />
      ) : (
        <DataTable
          id="vmware-sources"
          labelledBy="vmware-sources-title"
          rows={items}
          columns={columns}
          rowId={(source) => source.id}
          rowName={(source) => source.name}
          state={state}
          search={(source) => `${source.name} ${source.spec.host} ${source.spec.user}`}
          pageSize="fit"
          empty={t("vmware.sources.empty")}
        />
      )}
      {editing && (
        <SourceDialog
          source={editing}
          taken={items.map((s) => s.name)}
          onClose={() => setEditing(null)}
        />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        title={t("vmware.source.deleteTitle", { name: deleting?.name })}
        description={t("vmware.source.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const source = deleting!;
          try {
            await call(
              api.DELETE("/vmware-sources/{key}", { params: { path: { key: source.id } } }),
            );
          } catch (err) {
            throw localized(t, err);
          }
          await refreshVmware(queryClient);
          toast.success(t("vmware.source.deleted", { name: source.name }));
        }}
      />
    </div>
  );
}
