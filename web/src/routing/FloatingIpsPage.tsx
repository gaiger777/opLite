import { useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { lazy, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import type { Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { FormDialog } from "@/components/FormDialog";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { useOpener } from "@/components/RowActions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { PermissionsSheet } from "@/permissions/PermissionsSheet";
import { useCreateParam } from "@/lib/createParam";
import {
  type FipState,
  type FloatingIp,
  refreshRouting,
  serverText,
  useFloatingIps,
} from "@/routing/routing";
import { sdnReady, useSdn } from "@/sdn/sdn";
import { NicSelect, targetOf, useNicChoices } from "@/routing/fipNics";
import { Rehearse } from "@/rehearsal/lazy";
import { stateHint } from "@/stateHints/stateHint";

// 만들기 빠른 카드는 늦게 받는다(작성기 조각·문구 — 만들기 개편 CX-4)
const FipQuick = lazy(async () => {
  const [m] = await Promise.all([
    import("@/routing/create/FipQuick"),
    import("@/networks/create/strings").then((x) => x.loadNetCreateStrings()),
  ]);
  return { default: m.FipQuick };
});

const STATE_TONE: Record<FipState["kind"], StatusTone> = {
  unattached: "neutral",
  distributed: "success",
  centralized: "info",
  unrouted: "warning",
};

/** 상태 칩(분산이면 노드, 중앙·라우팅 안 됨이면 까닭을 아래 줄에) */
export function FipStateChip({ state }: { state: FipState }) {
  const { t } = useTranslation();
  return (
    <span className="flex flex-col items-start gap-0.5">
      <StatusChip
        tone={STATE_TONE[state.kind]}
        hint={
          state.kind === "unattached"
            ? stateHint("net.fipUnattached")
            : state.kind === "unrouted" && stateHint("net.fipUnrouted")
        }
      >
        {state.kind === "distributed" && state.node
          ? t("fip.state.distributedOn", { node: state.node })
          : t(`fip.state.${state.kind}`)}
      </StatusChip>
      {"reason" in state && (
        <span className="text-xs text-muted-foreground">{serverText(t, state.reason)}</span>
      )}
    </span>
  );
}

/**
 * 네트워크 › 라우터·유동 IP › 유동 IP(계획 66): 목록(주소·대상 VM·상태 칩)과 만들기·붙이기 대화상자. 붙이기는 라우팅되는 NIC만
 * 고를 수 있고 막힌 NIC는 까닭과 함께 보인다.
 */
export function FloatingIpsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const fips = useFloatingIps();
  const folderPath = useFolderPaths();
  const readsSdn = perms.reads("sdn");
  const sdn = useSdn(false, readsSdn);
  const blocked = sdn.isSuccess && !sdnReady(sdn.data);
  const queryClient = useQueryClient();
  // null: 아직 연 적 없음(빠른 카드 조각을 받지 않음)
  const [creating, setCreating] = useState<boolean | null>(null);
  const createRef = useRef<HTMLButtonElement>(null);
  useCreateParam(() => setCreating(true), perms.anywhere("network.config") && !blocked);
  const [attaching, setAttaching] = useState<FloatingIp | null>(null);
  const [detaching, setDetaching] = useState<FloatingIp | null>(null);
  const [deleting, setDeleting] = useState<FloatingIp | null>(null);
  const [sharing, setSharing] = useState<FloatingIp | null>(null);
  const write = perms.anywhere("network.config");
  const writes = (f: FloatingIp) => perms.has("network.config", objectTarget("floating-ip", f));
  const delegates = (f: FloatingIp) =>
    perms.has("permission.modify", objectTarget("floating-ip", f));
  const items = fips.data ?? [];
  const state = useTableState("floating-ips");
  const opener = useOpener();

  const createButton = write && (
    <Button ref={createRef} disabled={blocked} onClick={() => setCreating(true)}>
      <Plus />
      {t("fip.create")}
    </Button>
  );

  const columns: Column<FloatingIp>[] = [
    {
      id: "address",
      header: t("fip.address"),
      value: (f) => f.spec.address ?? "",
      cell: (f) => (
        <span className="flex flex-col">
          <span className="font-mono">{f.spec.address ?? "—"}</span>
          {f.name !== f.spec.address?.replaceAll(".", "-") && (
            <span className="text-xs text-muted-foreground">{f.name}</span>
          )}
        </span>
      ),
    },
    {
      id: "network",
      header: t("vms.network"),
      value: (f) => f.spec.network,
      cell: (f) => f.spec.network,
    },
    { id: "target", header: t("fip.target"), cell: (f) => <TargetCell fip={f} /> },
    {
      id: "state",
      header: t("common.state"),
      value: (f) => f.state.kind,
      cell: (f) => <FipStateChip state={f.state} />,
    },
    {
      id: "folder",
      header: t("folders.folder"),
      priority: 3,
      cell: (f) => (f.spec.folder ? folderPath(f.spec.folder) : "/"),
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (f) => (
        <ConfigRowActions
          target={{ kind: "floating-ip", id: f.id, name: f.name }}
          primary={
            writes(f) &&
            (f.spec.target
              ? {
                  id: "detach",
                  label: t("fip.detach"),
                  onSelect: (el) => opener.from(el, () => setDetaching(f)),
                }
              : {
                  id: "attach",
                  label: t("fip.attach"),
                  onSelect: (el) => opener.from(el, () => setAttaching(f)),
                })
          }
          items={[
            delegates(f) && {
              id: "permissions",
              label: t("nav.permissions"),
              onSelect: (el) => opener.from(el, () => setSharing(f)),
            },
            writes(f) && {
              id: "delete",
              label: t("common.delete"),
              destructive: true,
              onSelect: (el) => opener.from(el, () => setDeleting(f)),
            },
          ]}
        />
      ),
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="fips-title"
        nav="/floating-ips"
        help="fip"
        intro={t("help.fip.intro")}
        actions={createButton}
      />
      {blocked && (
        <p role="status" className="text-sm text-warning-fg">
          {t("router.sdnNotReady")}
        </p>
      )}
      {/* 만들기 빠른 카드(표 위 제자리 — 만들기 개편 CX-4). 한 번 펼치면 접어도 값이 남게 둔다. */}
      {creating !== null && (
        <Suspense fallback={null}>
          <FipQuick
            open={creating}
            onOpenChange={(open) => {
              setCreating(open);
              if (!open) {
                createRef.current?.focus();
              }
            }}
          />
        </Suspense>
      )}
      <DataTable
        id="floating-ips"
        labelledBy="fips-title"
        rows={items}
        columns={columns}
        rowId={(f) => f.id}
        rowName={(f) => f.name}
        query={fips}
        state={state}
        search={(f) => `${f.spec.address ?? ""} ${f.name} ${f.spec.network} ${f.vm_name ?? ""}`}
        pageSize="fit"
        empty={t("fip.empty.title")}
        emptyState={
          <EmptyState
            diagram="floatingIp"
            help="fip.page"
            title={t("fip.empty.title")}
            description={t("fip.empty.description")}
          />
        }
      />

      {attaching && (
        <AttachDialog
          fip={attaching}
          onClose={() => {
            setAttaching(null);
            opener.back();
          }}
        />
      )}
      {sharing && (
        <PermissionsSheet
          target={objectTarget("floating-ip", sharing)}
          label={sharing.name}
          onClose={() => {
            setSharing(null);
            opener.back();
          }}
        />
      )}
      <ConfirmDialog
        open={detaching !== null}
        onOpenChange={(open) => !open && setDetaching(null)}
        returnFocus={opener.ref}
        title={t("fip.detachTitle", { name: detaching?.name })}
        description={t("fip.detachDescription")}
        confirmLabel={t("fip.detach")}
        onConfirm={async () => {
          const fip = detaching!;
          await call(
            api.PATCH("/floating-ips/{key}", {
              params: { path: { key: fip.id }, header: { "If-Match": fip.revision } },
              body: { target: null },
            }),
          );
          await refreshRouting(queryClient);
          toast.success(t("fip.detached", { name: fip.name }));
        }}
      >
        {detaching && (
          <Rehearse
            changes={[
              {
                floating_ip: {
                  name: detaching.name,
                  spec: { ...detaching.spec, target: undefined },
                },
              },
            ]}
          />
        )}
      </ConfirmDialog>
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("fip.deleteTitle", { name: deleting?.name })}
        description={t(deleting?.spec.target ? "fip.deleteAttached" : "fip.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const fip = deleting!;
          // 확인을 연 사이 누가 붙였으면(412) 붙은 NAT를 몰래 지우지 않는다(리뷰 1 웹 M7).
          await call(
            api.DELETE("/floating-ips/{key}", {
              params: { path: { key: fip.id }, header: { "If-Match": fip.revision } },
            }),
          );
          await refreshRouting(queryClient);
          toast.success(t("fip.deleted", { name: fip.name }));
        }}
      >
        {deleting?.spec.target && <Rehearse changes={[{ floating_ip: { name: deleting.name } }]} />}
      </ConfirmDialog>
    </div>
  );
}

/** 대상: VM 링크(읽을 수 있을 때 — 서버가 `vm_name`을 줌)와 NIC MAC */
function TargetCell({ fip }: { fip: FloatingIp }) {
  const { t } = useTranslation();
  const target = fip.spec.target;
  if (!target) {
    return <span className="text-muted-foreground">{t("fip.unattached")}</span>;
  }
  return (
    <span className="flex flex-col">
      {fip.vm_name ? (
        <Link to={`/vms/${encodeURIComponent(fip.vm_name)}`} className="underline">
          {fip.vm_name}
        </Link>
      ) : (
        <span className="text-muted-foreground">{t("fip.hiddenVm")}</span>
      )}
      <span className="font-mono text-xs text-muted-foreground">{target.mac}</span>
    </span>
  );
}

function AttachDialog({ fip, onClose }: { fip: FloatingIp; onClose(): void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const { choices } = useNicChoices(fip.spec.network, fip.id);
  const [nic, setNic] = useState("");
  const [error, setError] = useState<string | undefined>();

  const target = targetOf(nic);

  async function submit() {
    if (!target) {
      setError("fip.errors.nic");
      return false;
    }
    await call(
      api.PATCH("/floating-ips/{key}", {
        params: { path: { key: fip.id }, header: { "If-Match": fip.revision } },
        body: { target },
      }),
    );
    await refreshRouting(queryClient);
    const vm: Vm | undefined = choices.find((c) => c.vm.id === target.vm)?.vm;
    toast.success(t("fip.attached", { name: fip.name, vm: vm?.name ?? target.vm }));
  }

  return (
    <FormDialog
      title={t("fip.attachTitle", { name: fip.spec.address ?? fip.name })}
      description={t("fip.attachDescription", { network: fip.spec.network })}
      submitLabel={t("fip.attach")}
      onClose={onClose}
      onSubmit={submit}
    >
      <NicSelect
        id="fip-attach-nic"
        choices={choices}
        value={nic}
        error={error}
        onChange={setNic}
      />
      <Rehearse
        changes={
          target ? [{ floating_ip: { name: fip.name, spec: { ...fip.spec, target } } }] : null
        }
      />
    </FormDialog>
  );
}
