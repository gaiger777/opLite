import { Plus } from "lucide-react";
import { lazy, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { SecurityGroup, Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { useOpener } from "@/components/RowActions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { Button } from "@/components/ui/button";
import { FirewallHeader } from "@/flows/FirewallHeader";

import { useCreateParam } from "@/lib/createParam";
import { groupNics } from "@/routing/routing";

// 만들기 빠른 카드는 늦게 받는다(작성기 조각·문구 — 만들기 개편 CX-4)
const SgQuick = lazy(async () => {
  const [m] = await Promise.all([
    import("@/security-groups/create/SgQuick"),
    import("@/networks/create/strings").then((x) => x.loadNetCreateStrings()),
  ]);
  return { default: m.SgQuick };
});

/** 그룹을 NIC에 건 VM 수 */
export function groupUsers(group: SecurityGroup, vms: Vm[]): number {
  return vms.filter((vm) => vm.spec.nics?.some((nic) => nic.security_groups?.includes(group.name)))
    .length;
}

export function SecurityGroupsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const groups = useList("security-group");
  const vms = useList("vm");
  const networks = useList("network");
  // null: 아직 연 적 없음(빠른 카드 조각을 받지 않음)
  const [creating, setCreating] = useState<boolean | null>(null);
  const createRef = useRef<HTMLButtonElement>(null);
  const [deleting, setDeleting] = useState<SecurityGroup | null>(null);
  const write = perms.can("write", "security-group");
  useCreateParam(() => setCreating(true), write);
  const state = useTableState("security-groups");
  const opener = useOpener();
  const href = (group: SecurityGroup) => `/security-groups/${encodeURIComponent(group.name)}`;
  // VM 목록을 다 읽기 전에는 모른다.
  const usersOf = (group: SecurityGroup) =>
    vms.isSuccess ? groupUsers(group, vms.data) : undefined;

  const columns: Column<SecurityGroup>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (group) => group.name,
      className: "font-medium",
      cell: (group) => (
        <span className="inline-flex flex-wrap items-center gap-2">
          <Link to={href(group)} className="underline-offset-4 hover:underline">
            {group.name}
          </Link>
          {/* 기록만 그룹(계획 89-1): 막지 않고 기록만 한다 */}
          {group.spec.mode === "audit" && <AuditChip />}
        </span>
      ),
    },
    {
      id: "rules",
      header: t("securityGroups.rules"),
      numeric: true,
      value: (group) => group.spec.rules?.length ?? 0,
      cell: (group) => group.spec.rules?.length ?? 0,
    },
    {
      id: "description",
      header: t("securityGroups.description"),
      priority: 2,
      className: "max-w-xs truncate",
      cell: (group) => group.spec.description ?? "—",
    },
    {
      id: "vms",
      header: t("securityGroups.vms"),
      numeric: true,
      value: (group) => usersOf(group) ?? -1,
      cell: (group) => usersOf(group) ?? "—",
    },
    {
      id: "nics",
      header: t("securityGroups.nics"),
      priority: 3,
      cell: (group) => {
        // 단순 NIC(nftables)와 SDN NIC(OVN ACL, 계획 66). 서버 `status.nics`는 목록 응답에만 있어 화면이 센다.
        const nics =
          vms.isSuccess && networks.isSuccess
            ? groupNics(group, vms.data, networks.data)
            : undefined;
        return nics ? t("securityGroups.nicCounts", nics) : "—";
      },
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (group) => {
        const used = usersOf(group);
        return (
          <ConfigRowActions
            target={{ kind: "security-group", id: group.id, name: group.name }}
            items={[
              write && {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                // VM NIC가 쓰는 그룹은 서버가 지우지 않는다.
                reason:
                  used === undefined
                    ? t("securityGroups.usersUnknown")
                    : used > 0
                      ? t("securityGroups.inUse")
                      : null,
                onSelect: (el) => opener.from(el, () => setDeleting(group)),
              },
            ]}
          />
        );
      },
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <FirewallHeader
        id="security-groups-title"
        help="securityGroups"
        intro={t("help.securityGroups.intro")}
        actions={
          // 목록이 비었으면 만들기 단추는 빈 화면 가운데 하나만 둔다
          write &&
          !groups.isPending &&
          !(groups.isSuccess && groups.data.length === 0) && (
            <Button ref={createRef} onClick={() => setCreating(true)}>
              <Plus />
              {t("securityGroups.createTitle")}
            </Button>
          )
        }
      />
      {/* 만들기 빠른 카드(표 위 제자리 — 만들기 개편 CX-4). 한 번 펼치면 접어도 값이 남게 둔다. */}
      {creating !== null && (
        <Suspense fallback={null}>
          <SgQuick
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
        id="security-groups"
        // 줄을 누르면 연다(계획 110-6 — 줄마다 "열기" 단추를 두지 않는다)
        onRowOpen={(group) => void navigate(href(group))}
        labelledBy="security-groups-title"
        rows={groups.data ?? []}
        columns={columns}
        rowId={(group) => group.id}
        rowName={(group) => group.name}
        rowHref={href}
        query={groups}
        state={state}
        search={(group) => `${group.name} ${group.spec.description ?? ""}`}
        pageSize="fit"
        keys
        empty={t("securityGroups.empty")}
        emptyState={
          <EmptyState
            title={t("securityGroups.empty")}
            description={t("help.securityGroups.empty")}
            diagram="securityGroup"
            help="securityGroups.page"
            action={
              write && (
                <Button ref={createRef} onClick={() => setCreating(true)}>
                  <Plus />
                  {t("securityGroups.createTitle")}
                </Button>
              )
            }
          />
        }
      />

      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("securityGroups.deleteTitle", { name: deleting?.name })}
        description={t("securityGroups.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const group = deleting!;
          await call(api.DELETE("/security-groups/{key}", { params: { path: { key: group.id } } }));
          toast.success(t("securityGroups.deleted", { name: group.name }));
        }}
      />
    </div>
  );
}

/** "기록만" 칩(그룹 목록·상세 머리 — 계획 89-1·89-8) */
export function AuditChip() {
  const { t } = useTranslation();
  return (
    <span
      title={t("flows.sg.auditHint")}
      className="inline-flex items-center rounded-md bg-warning-soft px-2 py-0.5 text-xs font-medium text-warning-fg"
    >
      {t("flows.sg.auditChip")}
    </span>
  );
}
