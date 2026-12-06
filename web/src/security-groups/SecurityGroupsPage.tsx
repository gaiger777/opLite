import { Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { SecurityGroup, Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { useOpener } from "@/components/RowActions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { FirewallHeader } from "@/flows/FirewallHeader";

import { groupNics } from "@/routing/routing";
import { MAX_DESCRIPTION } from "@/security-groups/rules";
import { validName } from "@/vms/form";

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
  const [creating, setCreating] = useState(false);
  const [deleting, setDeleting] = useState<SecurityGroup | null>(null);
  const write = perms.can("write", "security-group");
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
            primary={{
              id: "open",
              label: t("table.open"),
              onSelect: () => void navigate(href(group)),
            }}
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
          write && (
            <Button onClick={() => setCreating(true)}>
              <Plus />
              {t("securityGroups.createTitle")}
            </Button>
          )
        }
      />
      <DataTable
        id="security-groups"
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
                <Button onClick={() => setCreating(true)}>
                  <Plus />
                  {t("securityGroups.createTitle")}
                </Button>
              )
            }
          />
        }
      />
      {creating && <CreateGroupDialog onClose={() => setCreating(false)} />}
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

/** 이름과 설명으로 빈 그룹을 만들고, 규칙을 적도록 그 그룹의 화면으로 간다. */
function CreateGroupDialog({ onClose }: { onClose(): void }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [errors, setErrors] = useState<Record<string, string>>({});

  async function submit() {
    const found: Record<string, string> = {};
    if (!validName(name)) {
      found.name = "forms.name";
    }
    if (description.length > MAX_DESCRIPTION) {
      found.description = "securityGroups.errors.description";
    }
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    const spec = { rules: [], ...(description !== "" && { description }) };
    await call(api.POST("/security-groups", { body: { name, spec } }));
    toast.success(t("securityGroups.created", { name }));
    void navigate(`/security-groups/${encodeURIComponent(name)}`);
  }

  return (
    <FormDialog
      title={t("securityGroups.createTitle")}
      description={t("securityGroups.createDescription")}
      submitLabel={t("common.create")}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field
        id="group-name"
        label={t("common.name")}
        error={errors.name}
        help={t("help.securityGroups.name")}
      >
        {(a11y) => (
          <Input id="group-name" value={name} onChange={(e) => setName(e.target.value)} {...a11y} />
        )}
      </Field>
      <Field
        id="group-description"
        label={t("securityGroups.descriptionOptional")}
        error={errors.description}
        help={t("help.securityGroups.description")}
      >
        {(a11y) => (
          <Input
            id="group-description"
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </FormDialog>
  );
}
