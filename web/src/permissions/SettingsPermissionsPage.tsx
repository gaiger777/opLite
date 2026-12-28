// 설정 › 권한·역할·그룹(계획 62 설계 §13 웹): 모든 grant 표, 사용자 정의 역할(권한 체크 표), 로컬 그룹과 외부 그룹 연결.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { Check, Pencil, Plus, ShieldCheck, Trash2, Users } from "lucide-react";
import { Fragment, lazy, Suspense, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useUsers } from "@/accounts/UsersPage";
import { api, ApiError, call } from "@/api/client";
import { useList } from "@/api/live";
import type { AccessRole, ExternalGroupRef, Grant, Group } from "@/api/types";
import { PRIVILEGES, type Privilege, type Target } from "@/auth/permissions";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { PageHeader } from "@/components/PageHeader";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { RowActions } from "@/components/RowActions";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import "@/permissions/strings";
import { folderPath, folderTree } from "@/folders/folders";
import { useFolderPaths } from "@/folders/useFolderPaths";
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
import { useCreateParam } from "@/lib/createParam";
import { checkGroup, type GroupValues, groupSpec } from "@/permissions/groupForm";
import { errorMessage } from "@/i18n/errors";

// 만들기 빠른 카드·작성기(만들기 개편 CX-5) — 작성기 조각과 문구는 처음 열 때 받는다.
const QuickGroup = lazy(() => import("@/accounts/create/load").then((m) => m.quickGroup()));
const RoleComposer = lazy(() => import("@/accounts/create/load").then((m) => m.roleComposer()));

/** 관리자가 아니면 읽지 않고 안내한다(주소로 바로 들어올 수 있다). */
function AdminOnly({ title }: { title: string }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-4">
      <PageHeader title={title} />
      <p className="text-sm text-muted-foreground">{t("users.adminOnly")}</p>
    </div>
  );
}

/** 설정 › 권한: 클러스터의 모든 grant(루트·폴더·객체)와 더하기·빼기 */
export function GrantsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const queryClient = useQueryClient();
  const grants = useQuery({
    queryKey: ["grants"],
    queryFn: () => call(api.GET("/grants")),
    select: (list) => list.items,
    enabled: admin,
  });
  const roles = useAccessRoles();
  const names = usePrincipalNames();
  const paths = useFolderPaths();
  const objectName = useObjectNames(routingGrants(grants.data));
  const folders = useList("folder");
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<Grant | null>(null);
  const me = usePrincipal();
  const groups = useGroups(admin);
  // 루트에서 내 권한의 근거(디렉터리 그룹 연결로 든 그룹의 grant도 들어 있다, 리뷰 2)
  const mine = useQuery({
    queryKey: ["permissions", "effective", "root"],
    queryFn: () =>
      call(api.GET("/permissions/effective", { params: { query: { object: "root" } } })),
    enabled: admin,
  });
  // 나(나의 그룹)에게 건 grant를 빼면 대상 이름을 넣어 확인한다.
  const self =
    removing !== null &&
    revokesSelf(removing, me.user, { mine: mine.data?.grants, groups: groups.data });
  const changed = () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: ["grants"] }),
      queryClient.invalidateQueries({ queryKey: ["permissions"] }),
    ]);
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

  // 사용자 목록의 "권한 보기"는 `?q=<이름>`으로 이 표를 연다
  const grantState = useTableState("grants");
  const grantColumns: Column<Grant>[] = [
    {
      id: "principal",
      header: t("permissions.principal"),
      value: (g) => principalName(g.spec.principal, names),
      className: "font-medium",
      cell: (g) => (
        <>
          {principalName(g.spec.principal, names)}
          {g.spec.principal.type === "group" && (
            <span className="ml-2 text-xs font-normal text-muted-foreground">
              {t("permissions.group")}
            </span>
          )}
        </>
      ),
    },
    {
      id: "role",
      header: t("permissions.role"),
      value: (g) => roleName(g.spec.role, roles.data, t),
      cell: (g) => roleName(g.spec.role, roles.data, t),
    },
    {
      id: "target",
      header: t("permissions.target"),
      value: (g) => targetLabel(g.spec.target, paths, objectName, t),
      className: "whitespace-normal [overflow-wrap:anywhere]",
      cell: (g) => targetLabel(g.spec.target, paths, objectName, t),
    },
    {
      id: "propagate",
      header: t("permissions.propagateShort"),
      priority: 2,
      cell: (g) => (g.spec.propagate === false ? t("common.no") : t("common.yes")),
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (g) => (
        <RowActions
          name={principalName(g.spec.principal, names)}
          items={[
            {
              id: "remove",
              label: t("permissions.remove"),
              destructive: true,
              onSelect: () => setRemoving(g),
            },
          ]}
        />
      ),
    },
  ];

  if (!admin) {
    return <AdminOnly title={t("nav.advancedAccess")} />;
  }
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="grants-title"
        nav="/settings/permissions"
        help="permissions"
        intro={t("help.permissions.intro")}
        actions={
          <Button onClick={() => setAdding(true)}>
            <Plus />
            {t("permissions.add")}
          </Button>
        }
      />
      <DataTable
        id="grants"
        labelledBy="grants-title"
        rows={grants.data ?? []}
        columns={grantColumns}
        rowId={(g) => g.id}
        rowName={(g) => principalName(g.spec.principal, names)}
        query={grants}
        state={grantState}
        search={(g) =>
          `${principalName(g.spec.principal, names)} ${roleName(g.spec.role, roles.data, t)} ${targetLabel(g.spec.target, paths, objectName, t)}`
        }
        pageSize="fit"
        empty={t("permissions.emptyAll")}
        emptyState={
          <EmptyState
            icon={ShieldCheck}
            title={t("permissions.emptyAll")}
            description={t("help.permissions.empty")}
            help="permissions.page"
          />
        }
      />
      {adding && (
        <AddGrantDialog
          target={{ type: "root" }}
          label={t("permissions.rootTarget")}
          choices={choices}
          onClose={() => setAdding(false)}
          onDone={changed}
        />
      )}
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
          await changed();
        }}
      />
    </div>
  );
}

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
      <h3 className="text-sm font-medium">{t("roleEditor.privileges")}</h3>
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

/** 설정 › 역할: 역할 목록(고르기) + 고른 역할의 권한 체크 트리. 내장 역할은 읽기만, 사용자 정의 역할은 고치기·지우기 */
export function RolesPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const queryClient = useQueryClient();
  const roles = useAccessRoles();
  const [editing, setEditing] = useState<AccessRole | "new" | null>(null);
  const [removing, setRemoving] = useState<AccessRole | null>(null);
  const changed = () => queryClient.invalidateQueries({ queryKey: ["access-roles"] });
  // 고른 역할(이름). 없거나 지워졌으면 첫 역할
  const [picked, setPicked] = useState<string | null>(null);
  const current = roles.data?.find((r) => r.name === picked) ?? roles.data?.[0];
  const roleName = (role: AccessRole) => (role.builtin ? t(`roles.${role.name}`) : role.name);
  useCreateParam(() => setEditing("new"), admin, roles.isSuccess);

  if (!admin) {
    return <AdminOnly title={t("nav.customRoles")} />;
  }
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="roles-title"
        nav="/settings/roles"
        help="roles"
        intro={t("help.roles.intro")}
        actions={
          <Button onClick={() => setEditing("new")}>
            <Plus />
            {t("roleEditor.createTitle")}
          </Button>
        }
      />
      {roles.isSuccess && roles.data.length === 0 ? (
        <EmptyState
          icon={ShieldCheck}
          title={t("roleEditor.empty")}
          description={t("help.roles.empty")}
          help="roles.page"
        />
      ) : (
        // 역할 하나를 고르면 오른쪽에 권한을 묶음별 체크 트리로 보인다(계획 77-6 — 권한을 한 줄로 늘어놓은 표가 1440px에서도
        // 1000px 넘게 가로로 넘치던 것).
        <div className="grid grid-cols-1 gap-4 lg:grid-cols-[16rem_minmax(0,1fr)]">
          <nav aria-labelledby="roles-title" className="flex flex-col gap-1">
            {(roles.data ?? []).length === 0 && (
              <p className="text-sm text-muted-foreground">
                {roles.isError ? errorMessage(t, roles.error) : t("common.loading")}
              </p>
            )}
            {(roles.data ?? []).map((role) => {
              const key = role.id ?? role.name;
              return (
                <button
                  key={key}
                  type="button"
                  aria-pressed={current?.name === role.name}
                  onClick={() => setPicked(role.name)}
                  className="flex items-center justify-between gap-2 rounded-md px-3 py-2 text-left text-sm hover:bg-muted aria-pressed:bg-muted aria-pressed:font-medium"
                >
                  <span className="flex min-w-0 flex-col">
                    <span className="truncate">{roleName(role)}</span>
                    {role.builtin && (
                      <span className="truncate text-xs font-normal text-muted-foreground">
                        {t(`roleInfo.builtin.${role.name}.short`)}
                      </span>
                    )}
                  </span>
                  <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                    {role.builtin ? t("roleEditor.builtin") : role.privileges.length}
                  </span>
                </button>
              );
            })}
          </nav>
          {current && (
            <section
              aria-labelledby="role-detail-title"
              className="flex min-w-0 flex-col gap-4 rounded-lg border p-4"
            >
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="flex min-w-0 flex-col gap-1">
                  <h2 id="role-detail-title" className="text-lg font-semibold">
                    {roleName(current)}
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
                      onClick={() => setRemoving(current)}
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
              <PrivilegeTree privileges={current.privileges} />
            </section>
          )}
        </div>
      )}
      {editing && (
        <Suspense fallback={null}>
          <RoleComposer
            role={editing === "new" ? null : editing}
            roles={roles.data ?? []}
            onClose={() => setEditing(null)}
            onDone={async (saved) => {
              // 새로 만든(고친) 역할을 골라 둔다.
              setPicked(saved);
              await changed();
            }}
          />
        </Suspense>
      )}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        title={t("roleEditor.deleteTitle", { name: removing?.name ?? "" })}
        description={t("roleEditor.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          await call(
            api.DELETE("/access-roles/{key}", { params: { path: { key: removing!.id! } } }),
          );
          toast.success(t("roleEditor.deleted", { name: removing!.name }));
          await changed();
        }}
      />
    </div>
  );
}

/** 설정 › 그룹: 로컬 멤버와 연결한 디렉터리 그룹(LDAP·OIDC 영역의 그룹 이름) */
export function GroupsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const queryClient = useQueryClient();
  const groups = useGroups(admin);
  const users = useUsers(admin);
  // 고치기, 또는 빠른 카드의 "자세히…"(같은 값을 들고 대화상자로)
  const [editing, setEditing] = useState<Group | { draft: GroupValues } | null>(null);
  // 빠른 카드(만들기 개편 CX-5): 한 번 펼치면 남겨 둔다(접어도 값이 남게). 넘겨받은 초안이 오면 새로 그린다(`key`).
  const [creating, setCreating] = useState(false);
  const [card, setCard] = useState<{ key: number; draft?: string } | null>(null);
  const opener = useRef<HTMLButtonElement>(null);
  const create = (draft?: string) => {
    setCard((c) => (draft || !c ? { key: (c?.key ?? 0) + 1, draft } : c));
    setCreating(true);
  };
  useCreateParam(({ draft }) => create(draft), admin);
  const [removing, setRemoving] = useState<Group | null>(null);
  const userName = useMemo(() => new Map(users.data?.map((u) => [u.id, u.name])), [users.data]);
  const changed = () => queryClient.invalidateQueries({ queryKey: ["groups"] });

  const groupState = useTableState("groups");
  const groupColumns: Column<Group>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (g) => g.name,
      className: "font-medium",
      cell: (g) => (
        <span className="flex flex-col">
          <span>{g.name}</span>
          {g.spec.description && (
            <span className="text-xs font-normal text-muted-foreground">{g.spec.description}</span>
          )}
        </span>
      ),
    },
    {
      id: "members",
      header: t("groupEditor.members"),
      className: "max-w-80 whitespace-normal",
      value: (g) => g.spec.members?.length ?? 0,
      cell: (g) =>
        (g.spec.members ?? []).map((id) => userName.get(id) ?? id.slice(-8)).join(", ") || "—",
    },
    {
      id: "external",
      header: t("groupEditor.external"),
      priority: 2,
      className: "whitespace-normal",
      cell: (g) => (g.spec.external ?? []).map((e) => `${e.realm}: ${e.group}`).join(", ") || "—",
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (g) => (
        <RowActions
          name={g.name}
          primary={{ id: "edit", label: t("table.edit"), onSelect: () => setEditing(g) }}
          items={[
            {
              id: "delete",
              label: t("common.delete"),
              destructive: true,
              onSelect: () => setRemoving(g),
            },
          ]}
        />
      ),
    },
  ];

  if (!admin) {
    return <AdminOnly title={t("nav.groups")} />;
  }
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="groups-title"
        nav="/settings/groups"
        help="groups"
        intro={t("help.groups.intro")}
        actions={
          <Button ref={opener} aria-expanded={creating} onClick={() => create()}>
            <Plus />
            {t("groupEditor.createTitle")}
          </Button>
        }
      />
      {card && (
        <Suspense fallback={null}>
          <QuickGroup
            key={card.key}
            open={creating}
            onOpenChange={(o) => {
              setCreating(o);
              if (!o) {
                setTimeout(() => opener.current?.focus());
              }
            }}
            users={users.data ?? []}
            draft={card.draft}
            onMore={(draft) => {
              setCreating(false);
              setEditing({ draft });
            }}
            onDone={changed}
          />
        </Suspense>
      )}
      <DataTable
        id="groups"
        labelledBy="groups-title"
        rows={groups.data ?? []}
        columns={groupColumns}
        rowId={(g) => g.id}
        rowName={(g) => g.name}
        query={groups}
        state={groupState}
        search={(g) => `${g.name} ${g.spec.description ?? ""}`}
        pageSize="fit"
        empty={t("groupEditor.empty")}
        emptyState={
          <EmptyState
            icon={Users}
            title={t("groupEditor.empty")}
            description={t("help.groups.empty")}
            help="groups.page"
          />
        }
      />
      {editing && (
        <GroupDialog
          group={"draft" in editing ? null : editing}
          draft={"draft" in editing ? editing.draft : undefined}
          onClose={() => setEditing(null)}
          onDone={changed}
        />
      )}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        title={t("groupEditor.deleteTitle", { name: removing?.name ?? "" })}
        description={t("groupEditor.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          // `group_in_use`는 HA 그룹과 같은 코드라 여기서 문구를 고른다.
          await call(
            api.DELETE("/groups/{key}", { params: { path: { key: removing!.id } } }),
          ).catch((e: unknown) => {
            throw e instanceof ApiError && e.code === "group_in_use"
              ? new Error(t("groupEditor.inUse", { message: e.message }))
              : e;
          });
          toast.success(t("groupEditor.deleted", { name: removing!.name }));
          await changed();
        }}
      />
    </div>
  );
}

function GroupDialog({
  group,
  draft,
  onClose,
  onDone,
}: {
  group: Group | null;
  /** 만들기: 빠른 카드의 "자세히…"가 넘긴 값 */
  draft?: GroupValues;
  onClose(): void;
  onDone(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const users = useUsers();
  const realms = useQuery({
    queryKey: ["realms"],
    queryFn: () => call(api.GET("/realms")),
    select: (list) => list.items,
  });
  const [name, setName] = useState(group?.name ?? draft?.name ?? "");
  const [description, setDescription] = useState(
    group?.spec.description ?? draft?.description ?? "",
  );
  const [members, setMembers] = useState<ReadonlySet<string>>(
    () => new Set(group?.spec.members ?? draft?.members ?? []),
  );
  const [external, setExternal] = useState<ExternalGroupRef[]>(
    group?.spec.external ?? draft?.external ?? [],
  );
  const [errors, setErrors] = useState<Record<string, string>>({});
  // 지운 영역(목록을 읽은 뒤에만 안다). 선택 칸에 "(지워짐)"으로 보이고 저장을 막는다(리뷰 2).
  const deleted = (realm: string) =>
    realm !== "" && realms.isSuccess && !realms.data.some((r) => r.name === realm);

  async function submit() {
    const values = { name, description, members: [...members], external };
    const found = checkGroup(values, { creating: !group, deleted });
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    const spec = groupSpec(values);
    if (group) {
      await call(
        api.PUT("/groups/{key}", {
          params: { path: { key: group.id }, header: { "If-Match": group.revision } },
          body: { labels: group.labels, spec },
        }),
      );
    } else {
      await call(api.POST("/groups", { body: { name, spec } }));
    }
    toast.success(t("groupEditor.saved", { name }));
    await onDone();
  }

  return (
    <FormDialog
      size="lg"
      title={
        group ? t("groupEditor.editTitle", { name: group.name }) : t("groupEditor.createTitle")
      }
      submitLabel={group ? t("common.save") : t("common.create")}

      onClose={onClose}
      onSubmit={submit}
    >
      {!group && (
        <Field
          id="group-name"
          label={t("common.name")}
          error={errors.name}
          help={t("help.groups.name")}
        >
          {(a11y) => (
            <Input
              id="group-name"
              autoComplete="off"
              value={name}
              onChange={(e) => setName(e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      )}
      <Field
        id="group-description"
        label={t("roleEditor.description")}
        help={t("help.groups.description")}
      >
        {(a11y) => (
          <Input
            id="group-description"
            autoComplete="off"
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <fieldset className="flex flex-col gap-1.5">
        <legend className="mb-1 text-sm font-medium">{t("groupEditor.members")}</legend>
        <div className="flex max-h-40 flex-col gap-1.5 overflow-y-auto">
          {(users.data ?? []).map((u) => (
            <div key={u.id} className="flex items-center gap-2">
              <Checkbox
                id={`member-${u.id}`}
                checked={members.has(u.id)}
                onCheckedChange={(v) =>
                  setMembers((prev) => {
                    const next = new Set(prev);
                    if (v === true) {
                      next.add(u.id);
                    } else {
                      next.delete(u.id);
                    }
                    return next;
                  })
                }
              />
              <Label htmlFor={`member-${u.id}`}>{u.name}</Label>
            </div>
          ))}
        </div>
      </fieldset>
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1 text-sm font-medium">{t("groupEditor.external")}</legend>
        <p className="text-xs text-muted-foreground">{t("groupEditor.externalHint")}</p>
        {errors.external && (
          <p role="alert" className="text-xs text-destructive">
            {t(errors.external)}
          </p>
        )}
        {external.map((e, i) => (
          <div key={i} className="flex items-center gap-2">
            <NativeSelect
              aria-label={t("groupEditor.realm")}
              value={e.realm}
              onChange={(ev) =>
                setExternal(
                  external.map((x, j) => (j === i ? { ...x, realm: ev.target.value } : x)),
                )
              }
            >
              <NativeSelectOption value="">{t("groupEditor.realm")}</NativeSelectOption>
              {deleted(e.realm) && (
                <NativeSelectOption value={e.realm}>
                  {t("common.deletedName", { name: e.realm })}
                </NativeSelectOption>
              )}
              {(realms.data ?? []).map((r) => (
                <NativeSelectOption key={r.name} value={r.name}>
                  {r.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <Input
              aria-label={t("groupEditor.groupName")}
              placeholder="cn=team-a,ou=groups,dc=example,dc=com"
              value={e.group}
              onChange={(ev) =>
                setExternal(
                  external.map((x, j) => (j === i ? { ...x, group: ev.target.value } : x)),
                )
              }
            />
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t("groupEditor.removeExternal")}
              onClick={() => setExternal(external.filter((_, j) => j !== i))}
            >
              <Trash2 />
            </Button>
          </div>
        ))}
        <div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() => setExternal([...external, { realm: "", group: "" }])}
          >
            <Plus />
            {t("groupEditor.addExternal")}
          </Button>
        </div>
      </fieldset>
    </FormDialog>
  );
}
