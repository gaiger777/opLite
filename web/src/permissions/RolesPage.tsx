// 사용자·권한 › 역할·권한(사용자 2026-12-31 — 고급 권한·사용자 정의 역할·역할별 메뉴 세 화면을 합침). 왼쪽에서 역할을 고르면 오른쪽에 그
// 역할의 모든 것이 이어진다: 가진 사용자·그룹(전역 역할과 모든 grant), 왼쪽 메뉴, 허용 작업. "모든 역할"은 역할을 가로질러 본다.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { Check, Pencil, Plus, Trash2, Users } from "lucide-react";
import { Fragment, lazy, Suspense, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";
import { toast } from "sonner";

import { RoleDialog, type User, useUsers } from "@/accounts/UsersPage";
import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { AccessRole, Grant } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import { PRIVILEGES, type Privilege, type Target } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { RowActions } from "@/components/RowActions";
import { Button } from "@/components/ui/button";
import { folderPath, folderTree } from "@/folders/folders";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam } from "@/lib/createParam";
import {
  grantError,
  principalName,
  revokesSelf,
  roleName,
  targetLabel,
  targetName,
  useAccessRoles,
  useGroups,
} from "@/permissions/grants";
import {
  AddGrantDialog,
  routingGrants,
  useObjectNames,
  usePrincipalNames,
} from "@/permissions/PermissionsPanel";
import "@/permissions/strings";
import { isMenuRole, RoleMenus, useRoleMenus } from "@/roleMenus/RoleMenus";

const RoleComposer = lazy(() => import("@/accounts/create/load").then((m) => m.roleComposer()));

/** 권한을 묶음(접두사)별로 */
const PRIVILEGE_GROUPS: { id: string; privileges: Privilege[] }[] = (() => {
  const groups = new Map<string, Privilege[]>();
  for (const p of PRIVILEGES) {
    const head = p.split(".")[0]!;
    groups.set(head, [...(groups.get(head) ?? []), p]);
  }
  return [...groups].map(([id, privileges]) => ({ id, privileges }));
})();

/** 역할이 가진 권한을 묶음(접두사)별 체크 트리로(읽기만). 이 웹이 모르는 권한은 끝에 그대로 적는다. */
function PrivilegeTree({ privileges }: { privileges: readonly string[] }) {
  const { t } = useTranslation();
  const has = new Set(privileges);
  const unknown = privileges.filter((p) => !(PRIVILEGES as readonly string[]).includes(p));
  return (
    <div className="flex flex-col gap-2">
      <ul className="gap-x-6 md:columns-2">
        {PRIVILEGE_GROUPS.map((group) => {
          const count = group.privileges.filter((p) => has.has(p)).length;
          return (
            <li key={group.id} className="flex break-inside-avoid flex-col gap-1 pb-3">
              <span className="text-xs font-medium text-muted-foreground">
                {t(`roleInfo.group.${group.id}`)}{" "}
                <span className="tabular-nums">
                  {t("roleEditor.groupCount", { count, total: group.privileges.length })}
                </span>
              </span>
              <ul
                aria-label={t(`roleInfo.group.${group.id}`)}
                className="flex flex-col gap-2 border-l pl-3"
              >
                {group.privileges.map((p) => (
                  <li
                    key={p}
                    className={cn(
                      "flex items-start gap-1.5 text-sm",
                      !has.has(p) && "text-muted-foreground",
                    )}
                  >
                    {has.has(p) ? (
                      <Check aria-hidden className="mt-0.5 size-3.5 shrink-0 text-success-fg" />
                    ) : (
                      <span aria-hidden className="inline-block size-3.5 shrink-0" />
                    )}
                    <span className="flex min-w-0 flex-col">
                      <span>
                        {t(`roleInfo.privilege.${p}.name`)}{" "}
                        <span className="font-mono text-xs text-muted-foreground">{p}</span>
                        <span className="sr-only">
                          {has.has(p) ? t("roleEditor.granted") : t("roleEditor.notGranted")}
                        </span>
                      </span>
                      <span className="text-xs text-muted-foreground">
                        {t(`roleInfo.privilege.${p}.detail`)}
                      </span>
                    </span>
                  </li>
                ))}
              </ul>
            </li>
          );
        })}
      </ul>
      {unknown.length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("roleEditor.kept", { privileges: unknown.join(", ") })}
        </p>
      )}
    </div>
  );
}

/** 역할을 가진 것 하나: 사용자의 전역 역할이거나 grant */
type Holder = { id: string; name: string } & (
  { user: User; grant?: never } | { grant: Grant; user?: never }
);

/** 이 줄의 역할이 `role`인지 */
function holds(h: Holder, role: AccessRole): boolean {
  if (h.user) {
    return role.builtin && h.user.role === role.name;
  }
  const r = h.grant.spec.role;
  return r.type === "builtin" ? role.builtin && r.role === role.name : r.id === role.id;
}

/** 전역 역할과 모든 grant(루트·폴더·객체)를 한 표로. `role`이 있으면 그 역할만 */
function Holders({
  rows,
  role,
  query,
  roles,
  onChangeRole,
  onRemove,
}: {
  rows: Holder[];
  role: AccessRole | undefined;
  query: { isPending: boolean; isError: boolean; error: unknown; refetch(): unknown };
  roles: AccessRole[] | undefined;
  onChangeRole(user: User, from: HTMLElement): void;
  onRemove(grant: Grant): void;
}) {
  const { t } = useTranslation();
  const me = usePrincipal();
  const paths = useFolderPaths();
  const objectName = useObjectNames(routingGrants(rows.flatMap((h) => h.grant ?? [])));
  const state = useTableState("grants");
  const target = (h: Holder) =>
    h.user ? t("permissions.rootTarget") : targetLabel(h.grant.spec.target, paths, objectName, t);
  const roleOf = (h: Holder) =>
    h.user ? t(`roles.${h.user.role}`) : roleName(h.grant.spec.role, roles, t);
  const columns: Column<Holder>[] = [
    {
      id: "principal",
      header: t("permissions.principal"),
      value: (h) => h.name,
      className: "font-medium",
      cell: (h) => (
        <>
          {h.name}
          {h.grant?.spec.principal.type === "group" && (
            <span className="ml-2 text-xs font-normal text-muted-foreground">
              {t("permissions.group")}
            </span>
          )}
          {h.user?.id === me.user && (
            <span className="ml-2 text-xs font-normal text-muted-foreground">{t("users.you")}</span>
          )}
        </>
      ),
    },
    ...(role
      ? []
      : [
          {
            id: "role",
            header: t("permissions.role"),
            value: roleOf,
            cell: roleOf,
          } satisfies Column<Holder>,
        ]),
    {
      id: "target",
      header: t("permissions.target"),
      value: target,
      className: "whitespace-normal [overflow-wrap:anywhere]",
      cell: (h) => (
        <>
          {target(h)}
          {h.user && (
            <span className="ml-2 text-xs text-muted-foreground">
              {t("permissions.globalRole")}
            </span>
          )}
        </>
      ),
    },
    {
      id: "propagate",
      header: t("permissions.propagateShort"),
      priority: 2,
      cell: (h) => (h.grant?.spec.propagate === false ? t("common.no") : t("common.yes")),
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (h) => (
        <RowActions
          name={h.name}
          items={[
            h.user
              ? {
                  id: "role",
                  label: t("users.changeRole"),
                  // 자기 역할은 바꾸지 않는다(사용자 목록과 같다)
                  reason: h.user.id === me.user ? t("users.reason.selfRole") : null,
                  onSelect: (el) => onChangeRole(h.user, el),
                }
              : {
                  id: "remove",
                  label: t("permissions.remove"),
                  destructive: true,
                  onSelect: () => onRemove(h.grant),
                },
          ]}
        />
      ),
    },
  ];
  const empty = t(role ? "roleInfo.page.holdersEmpty" : "permissions.emptyAll");
  return (
    <DataTable
      id="grants"
      labelledBy="role-holders-title"
      rows={role ? rows.filter((h) => holds(h, role)) : rows}
      columns={columns}
      rowId={(h) => h.id}
      rowName={(h) => h.name}
      query={query}
      state={state}
      search={(h) => `${h.name} ${roleOf(h)} ${target(h)}`}
      pageSize={10}
      empty={empty}
      emptyState={
        <EmptyState
          icon={Users}
          title={empty}
          description={t(role ? "roleInfo.page.holdersEmptyHint" : "help.permissions.empty")}
        />
      }
    />
  );
}

const CARD = "flex min-w-0 flex-col gap-4 rounded-lg border p-4";

export function RolesPage() {
  const { t } = useTranslation();
  const me = usePrincipal();
  const admin = usePermissions().has("cluster.admin");
  const queryClient = useQueryClient();
  const roles = useAccessRoles();
  const users = useUsers(admin);
  const groups = useGroups(admin);
  const grants = useQuery({
    queryKey: ["grants"],
    queryFn: () => call(api.GET("/grants")),
    select: (list) => list.items,
    enabled: admin,
  });
  // 루트에서 내 권한의 근거(디렉터리 그룹 연결로 든 그룹의 grant도 들어 있다)
  const mine = useQuery({
    queryKey: ["permissions", "effective", "root"],
    queryFn: () =>
      call(api.GET("/permissions/effective", { params: { query: { object: "root" } } })),
    enabled: admin,
  });
  const names = usePrincipalNames();
  const paths = useFolderPaths();
  const objectName = useObjectNames(routingGrants(grants.data));
  const folders = useList("folder");
  const menus = useRoleMenus();

  // 고른 역할은 주소에 남는다(`?role=<이름>`). 없거나 지워졌으면 모든 역할
  const [params, setParams] = useSearchParams();
  const current = roles.data?.find((r) => r.name === params.get("role"));
  const pick = (name: string | null) =>
    setParams(
      (p) => {
        if (name) p.set("role", name);
        else p.delete("role");
        // 앞 역할에서 찾던 말이 다음 역할의 줄을 가리지 않게
        p.delete("q");
        return p;
      },
      { replace: true },
    );

  const [editing, setEditing] = useState<AccessRole | "new" | null>(null);
  const [deleting, setDeleting] = useState<AccessRole | null>(null);
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<Grant | null>(null);
  const [changing, setChanging] = useState<User | null>(null);
  const trigger = useRef<HTMLElement | null>(null);
  useCreateParam(() => setEditing("new"), admin, roles.isSuccess);

  const rolesChanged = () => queryClient.invalidateQueries({ queryKey: ["access-roles"] });
  const grantsChanged = () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: ["grants"] }),
      queryClient.invalidateQueries({ queryKey: ["permissions"] }),
    ]);
  const holders = useMemo(
    (): Holder[] => [
      ...(users.data ?? [])
        .filter((u) => u.role !== "none")
        .map((user) => ({ id: `user/${user.id}`, name: user.name, user })),
      ...(grants.data ?? []).map((grant) => ({
        id: grant.id,
        name: principalName(grant.spec.principal, names),
        grant,
      })),
    ],
    [users.data, grants.data, names],
  );
  // 더할 대상: 루트와 모든 폴더(객체 grant는 그 객체의 권한 탭에서)
  const choices = useMemo(() => {
    const out: { target: Target; label: string }[] = [
      { target: { type: "root" }, label: t("permissions.rootTarget") },
    ];
    for (const kind of ["vm", "network", "storage"] as const) {
      const tree = folderTree(folders.data, kind);
      // 공간(계획 83)은 VM 트리에서 한 번만
      for (const f of tree.folders.filter((f) => f.spec.kind === kind || kind === "vm")) {
        const path = folderPath(tree, f.id);
        out.push({
          target: { type: "folder", id: f.id },
          label: kind === "vm" ? path : `${kind}:${path}`,
        });
      }
    }
    return out;
  }, [folders.data, t]);

  if (!admin) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader nav="/settings/roles" />
        <p className="text-sm text-muted-foreground">{t("users.adminOnly")}</p>
      </div>
    );
  }

  const label = (role: AccessRole) => (role.builtin ? t(`roles.${role.name}`) : role.name);
  // 나(나의 그룹)에게 건 grant를 빼면 대상 이름을 넣어 확인한다.
  const self =
    removing !== null &&
    revokesSelf(removing, me.user, { mine: mine.data?.grants, groups: groups.data });
  const loaded = users.isSuccess && grants.isSuccess;
  const entry = (role: AccessRole | undefined) => {
    const count = role ? holders.filter((h) => holds(h, role)).length : holders.length;
    return (
      <button
        key={role?.id ?? role?.name ?? "all"}
        type="button"
        aria-pressed={current?.name === role?.name}
        onClick={() => pick(role?.name ?? null)}
        className="flex items-center justify-between gap-2 rounded-md px-3 py-2 text-left text-sm outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring aria-pressed:bg-muted aria-pressed:font-medium"
      >
        <span className="flex min-w-0 flex-col">
          <span className="truncate">{role ? label(role) : t("roleInfo.page.all")}</span>
          <span className="truncate text-xs font-normal text-muted-foreground">
            {!role
              ? t("roleInfo.page.allHint")
              : role.builtin
                ? t(`roleInfo.builtin.${role.name}.short`)
                : role.description ||
                  t("roleInfo.page.privileges", { count: role.privileges.length })}
          </span>
        </span>
        {loaded && (
          <span className="flex shrink-0 items-center gap-1 text-xs font-normal text-muted-foreground tabular-nums">
            <Users aria-hidden className="size-3.5" />
            <span className="sr-only">{t("permissions.principal")}</span>
            {count}
          </span>
        )}
      </button>
    );
  };
  const custom = (roles.data ?? []).filter((r) => !r.builtin);
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="roles-title"
        nav="/settings/roles"
        intro={t("help.roles.intro")}
        actions={
          <>
            <Button variant="outline" onClick={() => setAdding(true)}>
              <Plus />
              {t("permissions.add")}
            </Button>
            <Button onClick={() => setEditing("new")}>
              <Plus />
              {t("roleEditor.createTitle")}
            </Button>
          </>
        }
      />
      <div className="grid grid-cols-1 items-start gap-4 lg:grid-cols-[16rem_minmax(0,1fr)]">
        <nav aria-labelledby="roles-title" className="flex flex-col gap-1">
          {entry(undefined)}
          <h2 className="px-3 pt-2 text-xs font-medium text-muted-foreground">
            {t("roleInfo.page.builtin")}
          </h2>
          {!roles.data && (
            <p className="px-3 text-sm text-muted-foreground">
              {roles.isError ? errorMessage(t, roles.error) : t("common.loading")}
            </p>
          )}
          {(roles.data ?? []).filter((r) => r.builtin).map(entry)}
          <h2 className="px-3 pt-2 text-xs font-medium text-muted-foreground">
            {t("roleInfo.page.custom")}
          </h2>
          {custom.map(entry)}
          {roles.isSuccess && custom.length === 0 && (
            <p className="px-3 text-xs text-muted-foreground">{t("help.roles.empty")}</p>
          )}
        </nav>
        <section
          aria-labelledby={current && "role-detail-title"}
          className="flex min-w-0 flex-col gap-4"
        >
          {current && (
            <div className={CARD}>
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="flex min-w-0 flex-col gap-1">
                  <h2 id="role-detail-title" className="text-lg font-semibold">
                    {label(current)}
                    {current.builtin && (
                      <span className="ml-2 text-xs font-normal text-muted-foreground">
                        {t("roleEditor.builtin")}
                      </span>
                    )}
                  </h2>
                  {current.description && (
                    <p className="text-sm text-muted-foreground">{current.description}</p>
                  )}
                </div>
                {!current.builtin && (
                  <div className="flex gap-2">
                    <Button
                      variant="outline"
                      size="sm"
                      aria-label={t("roleEditor.editNamed", { name: current.name })}
                      onClick={() => setEditing(current)}
                    >
                      <Pencil />
                      {t("roleEditor.edit")}
                    </Button>
                    <Button
                      variant="ghost"
                      size="sm"
                      aria-label={t("common.deleteNamed", { name: current.name })}
                      onClick={() => setDeleting(current)}
                    >
                      <Trash2 />
                      {t("common.delete")}
                    </Button>
                  </div>
                )}
              </div>
              {current.builtin && (
                <dl className="grid gap-x-4 gap-y-2 text-sm sm:grid-cols-[6rem_minmax(0,1fr)]">
                  {(["can", "cannot", "who"] as const).map((k) => (
                    <Fragment key={k}>
                      <dt className="text-muted-foreground">{t(`roleInfo.${k}`)}</dt>
                      <dd>{t(`roleInfo.builtin.${current.name}.${k}`)}</dd>
                    </Fragment>
                  ))}
                </dl>
              )}
            </div>
          )}
          <section aria-labelledby="role-holders-title" className={CARD}>
            <div className="flex flex-col gap-1">
              <h2 id="role-holders-title" className="text-sm font-semibold">
                {t(current ? "roleInfo.page.holders" : "roleInfo.page.holdersAll")}
              </h2>
              <p className="text-[13px] text-muted-foreground">{t("roleInfo.page.holdersHint")}</p>
            </div>
            <Holders
              rows={holders}
              role={current}
              query={users.isError ? users : grants}
              roles={roles.data}
              onChangeRole={(user, from) => {
                trigger.current = from;
                setChanging(user);
              }}
              onRemove={setRemoving}
            />
          </section>
          {current && !(current.builtin && isMenuRole(current.name)) ? (
            <section aria-labelledby="role-menus-title" className={CARD}>
              <h2 id="role-menus-title" className="text-sm font-semibold">
                {t("roleInfo.page.menus")}
              </h2>
              <p className="text-[13px] text-muted-foreground">{t("roleInfo.page.customMenus")}</p>
            </section>
          ) : (
            <RoleMenus
              menus={menus}
              role={current && isMenuRole(current.name) ? current.name : undefined}
              className={CARD}
            />
          )}
          {current && (
            <section aria-labelledby="role-privileges-title" className={CARD}>
              <h2 id="role-privileges-title" className="text-sm font-semibold">
                {t("roleEditor.privileges")}
              </h2>
              <PrivilegeTree privileges={current.privileges} />
            </section>
          )}
        </section>
      </div>
      {editing && (
        <Suspense fallback={null}>
          <RoleComposer
            role={editing === "new" ? null : editing}
            roles={roles.data ?? []}
            onClose={() => setEditing(null)}
            onDone={async (saved) => {
              await rolesChanged();
              // 새로 만든(고친) 역할을 골라 둔다.
              pick(saved);
            }}
          />
        </Suspense>
      )}
      {adding && (
        <AddGrantDialog
          target={{ type: "root" }}
          label={t("permissions.rootTarget")}
          choices={choices}
          role={current}
          onClose={() => setAdding(false)}
          onDone={grantsChanged}
        />
      )}
      {changing && (
        <RoleDialog
          user={changing}
          returnFocus={trigger}
          onClose={() => setChanging(null)}
          onDone={() => queryClient.invalidateQueries({ queryKey: ["users"] })}
        />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        title={t("roleEditor.deleteTitle", { name: deleting?.name ?? "" })}
        description={t("roleEditor.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          await call(
            api.DELETE("/access-roles/{key}", { params: { path: { key: deleting!.id! } } }),
          );
          toast.success(t("roleEditor.deleted", { name: deleting!.name }));
          await rolesChanged();
        }}
      />
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        title={t("permissions.removeTitle", {
          name: removing ? principalName(removing.spec.principal, names) : "",
        })}
        description={t(self ? "permissions.removeSelf" : "permissions.removeDescription")}
        typeToConfirm={
          self && removing ? targetName(removing.spec.target, paths, objectName, t) : undefined
        }
        confirmLabel={t("permissions.remove")}
        onConfirm={async () => {
          try {
            await call(api.DELETE("/grants/{id}", { params: { path: { id: removing!.id } } }));
          } catch (err) {
            throw grantError(t, err);
          }
          toast.success(t("permissions.removed"));
          await grantsChanged();
        }}
      />
    </div>
  );
}
