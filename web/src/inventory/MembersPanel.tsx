// 공간의 구성원 탭(계획 102 설계 §5.1): 사용자·그룹 + 역할 셋(관리자·사용자·보기 — 서버 내장 admin·operator·viewer를
// 공간과 하위 공간에 건 grant). 물려받은 구성원은 흐리게, 그 밖의 grant(사용자 정의 역할·폴더 자체만·루트)는 고급 묶음에.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { Ellipsis, Eye, Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { useUsers } from "@/accounts/UsersPage";
import { api, call } from "@/api/client";
import type { Grant } from "@/api/types";
import type { Target } from "@/auth/permissions";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { FormDialog } from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { useFolderCounts } from "@/inventory/api";
import { countOf, ITEM_KINDS } from "@/inventory/model";
import { CheckAccessDialog } from "@/permissions/CheckAccessDialog";
import {
  grantable,
  grantError,
  objectParam,
  principalName,
  revokesSelf,
  rolePrivileges,
  roleName,
  SPACE_ROLES,
  type SpaceRole,
  targetLabel,
  targetName,
  useAccessRoles,
} from "@/permissions/grants";
import { usePrincipalNames, useObjectNames } from "@/permissions/PermissionsPanel";
import {
  PrincipalAvatar,
  type PrincipalMatch,
  PrincipalPicker,
} from "@/permissions/PrincipalPicker";

/** 구성원 grant: 내장 역할 셋을 공간에 아래로 내려가게 건 것(그 밖은 고급) */
export function memberRole(grant: Grant): SpaceRole | null {
  const g = grant.spec;
  if (g.target.type !== "folder" || g.propagate === false || g.role.type !== "builtin") {
    return null;
  }
  const role = g.role.role;
  return SPACE_ROLES.find((r) => r === role) ?? null;
}

/** 역할 셋 가운데 이 공간에 줄 수 있는 것(서버의 위임 상승 막기와 같은 셈) */
function useGrantableRoles(target: Target) {
  const perms = usePermissions();
  const roles = useAccessRoles();
  return (role: SpaceRole) =>
    grantable(perms, rolePrivileges({ type: "builtin", role }, roles.data), target, true);
}

/**
 * 구성원 탭. `permission.modify`가 있어야 구성원을 읽고 바꾼다(없으면 부르는 쪽이 내 권한만 보인다). 역할을 고르면 바로
 * 저장한다(새 역할 grant를 더하고 옛 것을 뺀다) — 서버가 거절하면 그 줄에 까닭을 둔다.
 */
export function MembersPanel({ folder, label }: { folder: string; label: string }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const target: Target = { type: "folder", id: folder };
  const object = objectParam(target);
  const who = useQuery({
    queryKey: ["permissions", "who", object],
    queryFn: () => call(api.GET("/permissions/who", { params: { query: { object } } })),
  });
  const mine = useQuery({
    queryKey: ["permissions", "effective", object, "", "contents"],
    queryFn: () =>
      call(
        api.GET("/permissions/effective", {
          params: { query: { object, scope: "contents" } },
        }),
      ),
  });
  const counts = useFolderCounts();
  const roles = useAccessRoles();
  const names = usePrincipalNames(who.data?.principals);
  const folderPath = useFolderPaths();
  const objectName = useObjectNames();
  const able = useGrantableRoles(target);
  const me = usePrincipal();
  const [adding, setAdding] = useState(false);
  const [checking, setChecking] = useState<PrincipalMatch | null | undefined>(undefined);
  const [removing, setRemoving] = useState<Grant | null>(null);
  const [failed, setFailed] = useState<{ id: string; message: string } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const changed = () => queryClient.invalidateQueries({ queryKey: ["permissions"] });

  const grants = (who.data?.grants ?? []) as Grant[];
  const members = grants.filter((g) => memberRole(g) !== null);
  const direct = members.filter(
    (g) => g.spec.target.type === "folder" && g.spec.target.id === folder,
  );
  const inherited = members.filter((g) => !direct.includes(g));
  const advanced = grants.filter((g) => memberRole(g) === null);
  const reach = ITEM_KINDS.map((k) => [k, countOf(counts.data?.[folder]?.subtree, [k])] as const)
    .filter(([, n]) => n > 0)
    .map(([k, n]) => t(`inventory.countOf.${k}`, { count: n }))
    .join(" · ");
  const self = removing !== null && revokesSelf(removing, me.user, { mine: mine.data?.grants });

  async function changeRole(grant: Grant, role: SpaceRole) {
    const name = principalName(grant.spec.principal, names);
    setFailed(null);
    setBusy(grant.id);
    let added = false;
    try {
      await call(
        api.POST("/grants", {
          body: {
            principal: grant.spec.principal,
            role: { type: "builtin", role },
            target: grant.spec.target,
            propagate: true,
          },
        }),
      );
      added = true;
      await call(api.DELETE("/grants/{id}", { params: { path: { id: grant.id } } }));
      toast.success(t("inventory.perm.roleChanged", { name }));
    } catch (err) {
      const e = grantError(t, err);
      const message = e instanceof Error ? e.message : String(e);
      setFailed({
        id: grant.id,
        message: added ? t("inventory.perm.changeHalf", { name }) : message,
      });
    } finally {
      setBusy(null);
      if (added) {
        await changed();
      }
    }
  }

  return (
    <section
      className="flex flex-col gap-3"
      aria-label={t("inventory.members.title", { name: label })}
    >
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-xs font-medium text-muted-foreground">
          {t("inventory.members.count", { count: direct.length + inherited.length })}
        </h3>
        <Button size="sm" onClick={() => setAdding(true)}>
          <Plus />
          {t("inventory.members.add")}
        </Button>
      </div>
      {!who.data ? (
        <p className="text-sm text-muted-foreground">
          {who.isError ? t("permissions.loadFailed") : t("common.loading")}
        </p>
      ) : direct.length + inherited.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("inventory.members.none")}</p>
      ) : (
        <ul className="flex flex-col gap-2" aria-label={t("inventory.members.list")}>
          {direct.map((g) => {
            const name = principalName(g.spec.principal, names);
            const role = memberRole(g)!;
            const p = g.spec.principal;
            return (
              <li key={g.id} className="flex flex-col gap-1 rounded-lg border px-3 py-2">
                <div className="flex items-center gap-2.5">
                  <PrincipalAvatar type={p.type} name={name} />
                  <span className="min-w-0 flex-1 truncate text-sm font-semibold">
                    {name}
                    {p.type === "group" && (
                      <span className="ml-1.5 text-xs font-normal text-muted-foreground">
                        {t("permissions.group")}
                      </span>
                    )}
                  </span>
                  <NativeSelect
                    size="sm"
                    aria-label={t("inventory.members.roleOf", { name })}
                    value={role}
                    disabled={busy === g.id || !able(role)}
                    onChange={(e) => void changeRole(g, e.target.value as SpaceRole)}
                  >
                    {SPACE_ROLES.map((r) => (
                      <NativeSelectOption key={r} value={r} disabled={r !== role && !able(r)}>
                        {t(`inventory.members.role.${r}`)}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                  <DropdownMenu>
                    <DropdownMenuTrigger asChild>
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        aria-label={t("inventory.perm.actionsFor", { name })}
                      >
                        <Ellipsis />
                      </Button>
                    </DropdownMenuTrigger>
                    <DropdownMenuContent align="end">
                      {p.type === "user" && (
                        <DropdownMenuItem
                          onSelect={() => setChecking({ type: "user", id: p.id, name })}
                        >
                          {t("inventory.members.whatCanDo")}
                        </DropdownMenuItem>
                      )}
                      {able(role) && (
                        <DropdownMenuItem variant="destructive" onSelect={() => setRemoving(g)}>
                          {t("inventory.members.remove")}
                        </DropdownMenuItem>
                      )}
                    </DropdownMenuContent>
                  </DropdownMenu>
                </div>
                {reach && (
                  <span className="pl-9.5 text-xs text-muted-foreground">
                    {t("inventory.members.reaches", { what: reach })}
                  </span>
                )}
                {failed?.id === g.id && (
                  <p role="alert" className="pl-9.5 text-xs text-danger-fg">
                    {failed.message}
                  </p>
                )}
              </li>
            );
          })}
          {inherited.map((g) => {
            const name = principalName(g.spec.principal, names);
            const from = g.spec.target.type === "folder" ? g.spec.target.id : "";
            return (
              <li
                key={g.id}
                className="flex items-center gap-2.5 rounded-lg border border-dashed px-3 py-2 opacity-75"
              >
                <PrincipalAvatar type={g.spec.principal.type} name={name} />
                <span className="flex min-w-0 flex-1 flex-col">
                  <span className="truncate text-sm font-semibold">{name}</span>
                  <Link
                    to={`/inventory?folder=${from}&tab=permissions`}
                    className="truncate text-xs text-muted-foreground underline-offset-4 hover:underline"
                  >
                    {t("inventory.members.inheritedFrom", {
                      name: folderPath(from).split("/").pop() || from.slice(-8),
                    })}
                  </Link>
                </span>
                <span className="shrink-0 text-sm text-muted-foreground">
                  {t(`inventory.members.role.${memberRole(g)!}`)}
                </span>
              </li>
            );
          })}
        </ul>
      )}
      <button
        type="button"
        onClick={() => setChecking(null)}
        className="flex items-center gap-2 rounded-lg border px-3 py-2 text-left text-sm hover:bg-muted"
      >
        <Eye className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        <span className="shrink-0 font-medium whitespace-nowrap">{t("inventory.check.open")}</span>
        <span className="ml-auto min-w-0 truncate text-xs text-muted-foreground">
          {t("inventory.check.openHint")}
        </span>
      </button>
      {advanced.length > 0 && (
        <details className="text-sm">
          <summary className="cursor-pointer text-xs font-medium text-muted-foreground">
            {t("inventory.members.advanced", { count: advanced.length })}
          </summary>
          <ul
            className="mt-1.5 flex flex-col gap-1"
            aria-label={t("inventory.members.advancedList")}
          >
            {advanced.map((g) => (
              <li key={g.id} className="flex items-center gap-2">
                <PrincipalAvatar
                  type={g.spec.principal.type}
                  name={principalName(g.spec.principal, names)}
                />
                <span className="min-w-0 truncate font-medium">
                  {principalName(g.spec.principal, names)}
                </span>
                <span className="ml-auto truncate text-xs text-muted-foreground">
                  {roleName(g.spec.role, roles.data, t)} ·{" "}
                  {g.spec.propagate === false
                    ? t("inventory.perm.selfOnly")
                    : targetLabel(g.spec.target, folderPath, objectName, t)}
                </span>
              </li>
            ))}
          </ul>
          <Link
            to="/settings/permissions"
            className={cn(
              "mt-1.5 inline-block text-xs text-brand-fg underline-offset-4 hover:underline",
            )}
          >
            {t("inventory.members.advancedLink")}
          </Link>
        </details>
      )}
      {adding && (
        <AddMembersDialog
          folder={folder}
          label={label}
          onClose={() => setAdding(false)}
          onDone={changed}
        />
      )}
      {checking !== undefined && (
        <CheckAccessDialog
          target={target}
          label={label}
          initial={checking ?? undefined}
          onClose={() => setChecking(undefined)}
        />
      )}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        title={t("inventory.members.removeTitle", {
          name: removing ? principalName(removing.spec.principal, names) : "",
          space: label,
        })}
        description={t(self ? "permissions.removeSelf" : "inventory.members.removeDescription")}
        typeToConfirm={
          self && removing ? targetName(removing.spec.target, folderPath, objectName, t) : undefined
        }
        confirmLabel={t("inventory.members.remove")}
        onConfirm={async () => {
          const grant = removing!;
          try {
            await call(api.DELETE("/grants/{id}", { params: { path: { id: grant.id } } }));
          } catch (err) {
            throw grantError(t, err);
          }
          toast.success(t("permissions.removed"));
          await changed();
        }}
      />
    </section>
  );
}

/** 구성원 더하기: 사람·그룹 찾기(여럿) + 역할 셋 중 하나 → 주체마다 이 공간과 하위 공간에 grant */
function AddMembersDialog({
  folder,
  label,
  onClose,
  onDone,
}: {
  folder: string;
  label: string;
  onClose(): void;
  onDone(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const able = useGrantableRoles({ type: "folder", id: folder });
  const [who, setWho] = useState<PrincipalMatch[]>([]);
  const [chosen, setChosen] = useState<SpaceRole | null>(null);
  const role =
    chosen ?? SPACE_ROLES.find((r) => r === "operator" && able(r)) ?? SPACE_ROLES.find(able);

  async function submit() {
    if (!role || who.length === 0) {
      return false;
    }
    const failed: string[] = [];
    for (const p of who) {
      try {
        await call(
          api.POST("/grants", {
            body: {
              principal: { type: p.type, id: p.id },
              role: { type: "builtin", role },
              target: { type: "folder", id: folder },
              propagate: true,
            },
          }),
        );
      } catch (err) {
        const e = grantError(t, err);
        failed.push(`${p.name}: ${e instanceof Error ? e.message : String(e)}`);
      }
    }
    await onDone();
    if (failed.length > 0) {
      throw new Error(failed.join("\n"));
    }
    toast.success(t("inventory.members.added", { count: who.length, name: label }));
  }

  return (
    <FormDialog
      title={t("inventory.members.addTitle", { name: label })}
      description={t("inventory.members.addDescription")}
      submitLabel={t("inventory.members.addSubmit", { count: who.length })}
      submitDisabled={!role || who.length === 0}
      onClose={onClose}
      onSubmit={submit}
    >
      <PrincipalPicker
        id="member-principal"
        label={t("inventory.grant.search")}
        chosen={who}
        onChange={setWho}
      />
      <fieldset className="flex flex-col gap-1.5">
        <legend className="mb-1.5 text-xs font-medium text-muted-foreground">
          {t("permissions.role")}
        </legend>
        {SPACE_ROLES.map((r) => (
          <div key={r} className="flex items-start gap-2 text-sm">
            <input
              id={`member-role-${r}`}
              type="radio"
              name="member-role"
              aria-describedby={`member-role-${r}-hint`}
              className="mt-1 accent-(--brand)"
              checked={role === r}
              disabled={!able(r)}
              onChange={() => setChosen(r)}
            />
            <div className="min-w-0">
              <label htmlFor={`member-role-${r}`} className="font-semibold">
                {t(`inventory.members.role.${r}`)}
              </label>{" "}
              <span id={`member-role-${r}-hint`} className="text-muted-foreground">
                {able(r) ? t(`inventory.members.roleHint.${r}`) : t("inventory.grant.tooBroad")}
              </span>
            </div>
          </div>
        ))}
      </fieldset>
    </FormDialog>
  );
}

/** 공용의 옆 칸(설계 §5.1, 클러스터 관리자만): 구성원 대신 클러스터 관리자 수(사용자 화면으로) — 공용 자원은 관리자만 바꾼다 */
export function SharedPanel() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const users = useUsers(admin);
  const admins = (users.data ?? []).filter((u) => u.role === "admin").length;
  return (
    <section className="flex flex-col gap-2 text-sm" aria-label={t("inventory.tab.admins")}>
      {users.data && (
        <Link to="/users" className="font-medium text-brand-fg underline-offset-4 hover:underline">
          {t("inventory.members.admins", { count: admins })}
        </Link>
      )}
    </section>
  );
}
