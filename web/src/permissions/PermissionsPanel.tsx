import { useQuery, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { Ellipsis, Eye, Plus } from "lucide-react";
import { Link } from "react-router";
import { useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useUsers } from "@/accounts/UsersPage";
import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { AccessRole, Grant, GrantTarget, PrincipalRef, Role, RoleRef } from "@/api/types";
import { type Target } from "@/auth/permissions";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { InfoButton } from "@/components/InfoButton";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { useFolderCounts } from "@/inventory/api";
import { countOf, ITEM_KINDS, nearestWorkspace } from "@/inventory/model";
import { CheckAccessDialog } from "@/permissions/CheckAccessDialog";
import { GrantDialog } from "@/permissions/GrantDialog";
import {
  grantable,
  grantError,
  grantTarget,
  objectParam,
  principalName,
  revokesSelf,
  roleName,
  rolePrivileges,
  targetLabel,
  targetName,
  useAccessRoles,
  useGroups,
} from "@/permissions/grants";
import { HUMAN } from "@/permissions/human";
import { PrincipalAvatar } from "@/permissions/PrincipalPicker";
import { useFloatingIps, useRouters } from "@/routing/routing";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * 사용자·그룹 id → 이름. 서버가 권한 응답에 함께 준 주체 이름(`principals` — 위임자도 받는다, 계획 83 리뷰 1)이 먼저이고,
 * 사용자·그룹 목록(admin만 읽는다)으로 채운다.
 */
type Named = readonly { id: string; name: string }[] | undefined;

export function usePrincipalNames(first?: Named, second?: Named): ReadonlyMap<string, string> {
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const users = useUsers(admin);
  const groups = useGroups(admin);
  return useMemo(
    () =>
      new Map([
        ...(users.data ?? []).map((u) => [u.id, u.name] as const),
        ...(groups.data ?? []).map((g) => [g.id, g.name] as const),
        ...[...(first ?? []), ...(second ?? [])].map((p) => [p.id, p.name] as const),
      ]),
    [users.data, groups.data, first, second],
  );
}

/** 라우터·유동 IP의 이름이 필요한 grant 목록인지(그 종류의 객체 grant가 있음 — 리뷰 2 웹 m6) */
export function routingGrants(grants: readonly Grant[] | undefined): {
  routers: boolean;
  fips: boolean;
} {
  const kinds = new Set(
    (grants ?? []).map((g) => (g.spec.target.type === "object" ? g.spec.target.kind : "")),
  );
  return { routers: kinds.has("router"), fips: kinds.has("floating-ip") };
}

/**
 * 객체 id → 이름(VM·네트워크·풀·라우터·유동 IP — 계획 66 리뷰 1 웹 M5). 라우터·유동 IP는 보기 목록이라 따로 읽으므로
 * `routing`이 그 종류를 원할 때만 읽는다(리뷰 2 웹 m6 — VM·풀 권한 패널마다 읽지 않게).
 */
export function useObjectNames(
  routing: { routers: boolean; fips: boolean } = { routers: false, fips: false },
): (kind: string, id: string) => string | undefined {
  const vms = useList("vm");
  const networks = useList("network");
  const pools = useList("storage-pool");
  // 라우터는 NB를 읽지 않는 목록이다. 둘 다 watch 사건이 오면 다시 읽는다.
  const routers = useRouters(routing.routers);
  const fips = useFloatingIps(routing.fips);
  return useMemo(() => {
    const names = new Map<string, string>();
    for (const [kind, list] of [
      ["vm", vms.data],
      ["network", networks.data],
      ["storage-pool", pools.data],
      ["router", routers.data],
      ["floating-ip", fips.data],
    ] as const) {
      for (const item of list ?? []) {
        names.set(`${kind}/${item.id}`, item.name);
      }
    }
    return (kind: string, id: string) => names.get(`${kind}/${id}`);
  }, [vms.data, networks.data, pools.data, routers.data, fips.data]);
}

/** grant 대상을 화면의 대상으로(지우기 권한을 볼 때). 객체 grant는 이 패널의 객체다. */
function asTarget(target: GrantTarget, here: Target): Target {
  switch (target.type) {
    case "root":
      return { type: "root" };
    case "folder":
      return { type: "folder", id: target.id };
    case "object":
      return here;
  }
}

/** 이 grant가 이 대상에 바로 건 것인지(아니면 조상에서 물려받은 것) */
function grantedHere(grant: Grant, here: Target): boolean {
  const g = grant.spec.target;
  switch (here.type) {
    case "root":
      return g.type === "root";
    case "folder":
      return g.type === "folder" && g.id === here.id;
    case "object":
      return g.type === "object" && g.id === here.id;
  }
}

/** 물려받은 grant의 출처 폴더 화면(그 권한 탭) */
function sourceHref(grant: Grant): string {
  const g = grant.spec.target;
  return g.type === "folder"
    ? `/inventory?folder=${g.id}&tab=permissions`
    : "/inventory?tab=permissions";
}

/** grant 카드 하나: 주체 · 역할 · 닿는 범위, ⋯(역할 바꾸기·빼기) */
function GrantCard({
  grant,
  name,
  role,
  reachText,
  inherited,
  source,
  onChange,
  onRemove,
}: {
  grant: Grant;
  name: string;
  role: string;
  reachText: string;
  inherited: boolean;
  /** 물려받은 것의 출처 이름(링크) */
  source?: { label: string; href: string };
  onChange?(): void;
  onRemove?(): void;
}) {
  const { t } = useTranslation();
  const p = grant.spec.principal;
  return (
    <li
      className={cn(
        "flex items-start gap-2.5 rounded-lg border px-3 py-2.5",
        inherited && "border-dashed",
      )}
    >
      <PrincipalAvatar type={p.type} name={name} />
      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
        <div className="flex min-w-0 items-baseline justify-between gap-2">
          <span className="min-w-0 truncate text-sm font-semibold">
            {name}
            {p.type === "group" && (
              <span className="ml-1.5 text-xs font-normal text-muted-foreground">
                {t("permissions.group")}
              </span>
            )}
          </span>
          <span className="shrink-0 text-sm font-medium">{role}</span>
        </div>
        <span className="text-xs text-muted-foreground">
          {source ? (
            <>
              {t("inventory.perm.from")}{" "}
              <Link to={source.href} className="text-brand-fg underline-offset-4 hover:underline">
                {source.label}
              </Link>
            </>
          ) : (
            reachText
          )}
        </span>
      </div>
      {(onChange || onRemove) && (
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
            {onChange && (
              <DropdownMenuItem onSelect={onChange}>
                {t("inventory.perm.changeRole")}
              </DropdownMenuItem>
            )}
            {onRemove && (
              <DropdownMenuItem variant="destructive" onSelect={onRemove}>
                {t("permissions.remove")}
              </DropdownMenuItem>
            )}
          </DropdownMenuContent>
        </DropdownMenu>
      )}
    </li>
  );
}

/**
 * 객체·폴더의 "권한" 탭(계획 83 설계 §6.1 — 자원 하나의 권한 탭·서랍도 이것): 맨 위 "사용자로 확인…", 그 아래
 * `permission.modify`가 있으면 여기서 준 권한(카드 — 역할 바꾸기·빼기) / 물려받은 권한(점선 — 출처 링크, 여기서 빼지 않음) /
 * 전역 역할(접힘, admin)과 "권한 주기". 없으면 내 권한만이다.
 */
export function PermissionsPanel({
  target,
  label,
  quiet = false,
}: {
  target: Target;
  label: string;
  /** 화면 머리에 이미 강조한 주 동작이 있으면 "권한 주기"를 중립 단추로(화면에 파란 단추 하나 — 계획 85) */
  quiet?: boolean;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const object = objectParam(target);
  const manage = perms.has("permission.modify", target);
  const folderish = target.type !== "object";
  const mine = useQuery({
    queryKey: ["permissions", "effective", object, "", folderish ? "contents" : ""],
    queryFn: () =>
      call(
        api.GET("/permissions/effective", {
          params: { query: { object, ...(folderish && { scope: "contents" as const }) } },
        }),
      ),
  });
  const who = useQuery({
    queryKey: ["permissions", "who", object],
    queryFn: () => call(api.GET("/permissions/who", { params: { query: { object } } })),
    enabled: manage,
  });
  const counts = useFolderCounts(target.type === "folder");
  const here = target.type === "folder" ? counts.data?.[target.id] : undefined;
  const roles = useAccessRoles();
  const names = usePrincipalNames(who.data?.principals, mine.data?.principals);
  const folderPath = useFolderPaths();
  const grants = (who.data?.grants ?? []) as Grant[];
  const direct = grants.filter((g) => grantedHere(g, target));
  const inherited = grants.filter((g) => !grantedHere(g, target));
  const [dialog, setDialog] = useState<"grant" | "check" | null>(null);
  const [changing, setChanging] = useState<Grant | null>(null);
  const [removing, setRemoving] = useState<Grant | null>(null);
  const changed = () => queryClient.invalidateQueries({ queryKey: ["permissions"] });
  const me = usePrincipal();
  // 내 접근의 근거를 빼면 이 탭과 권한 주기를 잃을 수 있다. 이름을 넣어 확인한다.
  const self = removing !== null && revokesSelf(removing, me.user, { mine: mine.data?.grants });
  const objectName = useObjectNames(routingGrants(grants));
  const reach = (g: Grant) => {
    if (g.spec.target.type === "object") {
      return t("inventory.perm.thisItem");
    }
    if (g.spec.propagate === false) {
      return t("inventory.perm.selfOnly");
    }
    const what = ITEM_KINDS.map((k) => [k, countOf(here?.subtree, [k])] as const)
      .filter(([, n]) => n > 0)
      .map(([k, n]) => t(`inventory.countOf.${k}`, { count: n }))
      .join(" · ");
    return what ? t("inventory.perm.reaches", { what }) : t("inventory.perm.andBelow");
  };
  const removable = (g: Grant) =>
    grantable(
      perms,
      rolePrivileges(g.spec.role, roles.data),
      asTarget(g.spec.target, target),
      g.spec.propagate !== false,
    );
  const users = who.data?.users ?? [];
  // 공간에 든 자원(계획 102-4): 구성원은 공간에서 관리한다 — 여기는 그 자원에 직접 건 grant만
  const folders = useList("folder");
  const space =
    target.type === "object" ? nearestWorkspace(folders.data ?? [], target.folder) : null;

  return (
    <section className="flex flex-col gap-3" aria-label={t("permissions.title", { name: label })}>
      <button
        type="button"
        onClick={() => setDialog("check")}
        className="flex items-center gap-2 rounded-lg border px-3 py-2 text-left text-sm hover:bg-muted"
      >
        <Eye className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        <span className="shrink-0 font-medium whitespace-nowrap">{t("inventory.check.open")}</span>
        <span className="ml-auto min-w-0 truncate text-xs text-muted-foreground">
          {t("inventory.check.openHint")}
        </span>
      </button>
      {space && (
        <p className="rounded-lg bg-muted px-3 py-2 text-sm">
          {t("inventory.perm.inSpace", { name: folderPath(space) })}{" "}
          <Link
            to={`/inventory?folder=${space}&tab=permissions`}
            className="font-medium text-brand-fg underline-offset-4 hover:underline"
          >
            {t("inventory.perm.openSpace")}
          </Link>
        </p>
      )}
      {!manage && (
        <div className="flex flex-col gap-1.5">
          <h3 className="text-xs font-medium text-muted-foreground">{t("permissions.mine")}</h3>
          {mine.data ? (
            <p className="text-sm">
              {HUMAN.filter((h) => h.privileges.every((p) => mine.data.privileges.includes(p)))
                .map((h) => t(`inventory.human.${h.id}`))
                .join(" · ") || t("permissions.none")}
            </p>
          ) : (
            <p className="text-sm text-muted-foreground">
              {mine.isError ? t("permissions.loadFailed") : t("common.loading")}
            </p>
          )}
        </div>
      )}
      {manage && (
        <>
          <div className="flex items-center justify-between gap-2">
            <h3 className="text-xs font-medium text-muted-foreground">
              {t("inventory.perm.here", { count: direct.length })}
            </h3>
            <Button
              size="sm"
              variant={quiet ? "outline" : "default"}
              onClick={() => setDialog("grant")}
            >
              <Plus />
              {t("inventory.perm.grant")}
            </Button>
          </div>
          {who.data ? (
            direct.length > 0 ? (
              <ul className="flex flex-col gap-2" aria-label={t("inventory.perm.hereList")}>
                {direct.map((g) => (
                  <GrantCard
                    key={g.id}
                    grant={g}
                    name={principalName(g.spec.principal, names)}
                    role={roleName(g.spec.role, roles.data, t)}
                    reachText={reach(g)}
                    inherited={false}
                    onChange={removable(g) ? () => setChanging(g) : undefined}
                    onRemove={removable(g) ? () => setRemoving(g) : undefined}
                  />
                ))}
              </ul>
            ) : (
              <p className="text-sm text-muted-foreground">{t("inventory.perm.noneHere")}</p>
            )
          ) : (
            <p className="text-sm text-muted-foreground">
              {who.isError ? t("permissions.loadFailed") : t("common.loading")}
            </p>
          )}
          {inherited.length > 0 && !space && (
            <>
              <div className="flex items-center justify-between gap-2">
                <h3 className="text-xs font-medium text-muted-foreground">
                  {t("inventory.perm.inherited", { count: inherited.length })}
                </h3>
                <span className="text-xs text-muted-foreground">
                  {t("inventory.perm.inheritedHint")}
                </span>
              </div>
              <ul className="flex flex-col gap-2" aria-label={t("inventory.perm.inheritedList")}>
                {inherited.map((g) => (
                  <GrantCard
                    key={g.id}
                    grant={g}
                    name={principalName(g.spec.principal, names)}
                    role={roleName(g.spec.role, roles.data, t)}
                    reachText=""
                    inherited
                    source={{
                      label: targetLabel(g.spec.target, folderPath, objectName, t),
                      href: sourceHref(g),
                    }}
                  />
                ))}
              </ul>
            </>
          )}
          {perms.has("cluster.admin") ? (
            users.length > 0 && (
              <details className="text-sm">
                <summary className="cursor-pointer text-xs font-medium text-muted-foreground">
                  {t("inventory.perm.global", { count: users.length })}
                </summary>
                <ul className="mt-1.5 flex flex-col gap-1">
                  {users.map((u) => (
                    <li key={u.id} className="flex items-center gap-2">
                      <PrincipalAvatar type="user" name={u.name} />
                      <span className="font-medium">{u.name}</span>
                      <span className="ml-auto text-muted-foreground">{t(`roles.${u.role}`)}</span>
                    </li>
                  ))}
                </ul>
              </details>
            )
          ) : (
            <p className="text-xs text-muted-foreground">{t("permissions.globalHidden")}</p>
          )}
        </>
      )}
      {dialog === "grant" && (
        <GrantDialog target={target} label={label} counts={here} onClose={() => setDialog(null)} />
      )}
      {dialog === "check" && (
        <CheckAccessDialog target={target} label={label} onClose={() => setDialog(null)} />
      )}
      {changing && (
        <ChangeRoleDialog
          grant={changing}
          target={target}
          name={principalName(changing.spec.principal, names)}
          onClose={() => setChanging(null)}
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
          self && removing ? targetName(removing.spec.target, folderPath, objectName, t) : undefined
        }
        confirmLabel={t("permissions.remove")}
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

/** 역할 바꾸기 = 같은 주체·대상·범위로 새 역할 grant를 더하고 옛 것을 뺀다(한 확인, 설계 §6.1) */
function ChangeRoleDialog({
  grant,
  target,
  name,
  onClose,
  onDone,
}: {
  grant: Grant;
  target: Target;
  name: string;
  onClose(): void;
  onDone(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const roles = useAccessRoles();
  const spread = grant.spec.propagate !== false;
  const offered = (roles.data ?? [])
    .filter((r) => r.builtin || r.id)
    .filter((r) => grantable(perms, r.privileges, asTarget(grant.spec.target, target), spread));
  const key = (r: AccessRole) => (r.builtin ? `builtin:${r.name}` : `custom:${r.id}`);
  const now =
    grant.spec.role.type === "builtin"
      ? `builtin:${grant.spec.role.role}`
      : `custom:${grant.spec.role.id}`;
  const [value, setValue] = useState(now);

  async function submit() {
    const role = offered.find((r) => key(r) === value);
    if (!role || value === now) {
      return false;
    }
    // 새 grant를 더한 뒤 옛 것을 빼다 실패하면(반쯤) 두 역할이 함께 남는다 — 알리고, 어느 쪽이든 목록을 다시 읽는다.
    let added = false;
    try {
      await call(
        api.POST("/grants", {
          body: {
            principal: grant.spec.principal,
            role: role.builtin
              ? { type: "builtin", role: role.name as Exclude<Role, "none"> }
              : { type: "custom", id: role.id! },
            target: grant.spec.target,
            propagate: spread,
          },
        }),
      );
      added = true;
      await call(api.DELETE("/grants/{id}", { params: { path: { id: grant.id } } }));
      toast.success(t("inventory.perm.roleChanged", { name }));
    } catch (err) {
      const e = grantError(t, err);
      if (added) {
        toast.error(t("inventory.perm.changeHalf", { name }), {
          description: e instanceof Error ? e.message : String(e),
          duration: Infinity,
        });
      }
      throw e;
    } finally {
      if (added) {
        await onDone();
      }
    }
  }

  return (
    <FormDialog
      title={t("inventory.perm.changeTitle", { name })}
      description={t("inventory.perm.changeDescription")}
      submitLabel={t("inventory.perm.changeRole")}
      submitDisabled={value === now}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field id="change-role" label={t("permissions.role")}>
        {(a11y) => (
          <NativeSelect
            id="change-role"
            className="w-full"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            {...a11y}
          >
            {!offered.some((r) => key(r) === now) && (
              <NativeSelectOption value={now}>
                {roleName(grant.spec.role, roles.data, t)}
              </NativeSelectOption>
            )}
            {offered.map((r) => (
              <NativeSelectOption key={key(r)} value={key(r)}>
                {r.builtin ? t(`roles.${r.name}`) : r.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
    </FormDialog>
  );
}

/** 역할 고르기 칸의 값 */
const roleValue = (r: AccessRole) => (r.builtin ? `builtin:${r.name}` : `custom:${r.id}`);

/**
 * grant 더하기. 주체는 사용자 목록을 읽을 수 있으면(admin) 사용자·그룹에서 고르고, 못 읽으면(폴더 위임자) 이미
 * 이 대상에 권한이 있는 주체에서 고르거나 id를 넣는다. 역할은 누구나 읽는 역할 목록에서 고른다. 서버가 위임
 * 상승을 막고(가진 권한보다 넓은 역할은 403, 그 설명을 보인다), 화면은 줄 수 있는 역할만 보인다.
 */
export function AddGrantDialog({
  target: initial,
  label,
  known = [],
  choices: targets,
  role: initialRole,
  onClose,
  onDone,
}: {
  target: Target;
  label: string;
  /** 대상을 고르게 한다(역할·권한 화면의 더하기) */
  choices?: { target: Target; label: string }[];
  /** 처음 골라 둘 역할(역할·권한 화면에서 보던 역할) */
  role?: AccessRole;
  /** 이미 보이는 주체(위임자가 고를 수 있는 것) */
  known?: PrincipalRef[];
  onClose(): void;
  onDone(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const users = useUsers(admin);
  const groups = useGroups(admin);
  const roles = useAccessRoles();
  const names = usePrincipalNames();
  const [kind, setKind] = useState<PrincipalRef["type"]>("user");
  const [principal, setPrincipal] = useState("");
  const [chosenRole, setRole] = useState<string | null>(
    initialRole ? roleValue(initialRole) : null,
  );
  const [propagate, setPropagate] = useState(true);
  const [error, setError] = useState<string | undefined>();
  const [targetIndex, setTargetIndex] = useState(0);
  const target = targets?.[targetIndex]?.target ?? initial;
  // 줄 수 있는 역할만(내가 이 대상에서 가진 권한 안의 역할, 서버가 같은 셈으로 막는다)
  const spread = target.type === "object" ? true : propagate;
  const offered = (roles.data ?? [])
    .filter((r) => r.builtin || r.id)
    .filter((r) => grantable(perms, r.privileges, target, spread))
    .map((r) => ({
      value: roleValue(r),
      label: r.builtin ? t(`roles.${r.name}`) : r.name,
    }));
  // 고른 역할이 대상·propagate를 바꿔 줄 수 없게 되면 줄 수 있는 첫 역할로(운영자가 있으면 운영자)
  const role =
    chosenRole && offered.some((r) => r.value === chosenRole)
      ? chosenRole
      : ((offered.find((r) => r.value === "builtin:operator") ?? offered[0])?.value ?? "");
  const choices: { id: string; name: string }[] =
    kind === "user"
      ? admin
        ? (users.data ?? []).map((u) => ({ id: u.id, name: u.name }))
        : known
            .filter((p) => p.type === "user")
            .map((p) => ({ id: p.id, name: principalName(p, names) }))
      : admin
        ? (groups.data ?? []).map((g) => ({ id: g.id, name: g.name }))
        : known
            .filter((p) => p.type === "group")
            .map((p) => ({ id: p.id, name: principalName(p, names) }));
  // 목록을 읽지 못하면 id를 넣는다(이미 보이는 주체는 고를 수도 있다).
  const typed = !admin;
  const unique = [...new Map(choices.map((c) => [c.id, c])).values()];
  const listId = useId();

  async function submit() {
    const id = principal.trim();
    if (!UUID.test(id)) {
      setError("permissions.badPrincipal");
      return false;
    }
    if (!role) {
      return false;
    }
    const [type, value] = role.split(":") as ["builtin" | "custom", string];
    const roleRef: RoleRef =
      type === "builtin"
        ? { type: "builtin", role: value as Exclude<Role, "none"> }
        : { type: "custom", id: value };
    try {
      await call(
        api.POST("/grants", {
          body: {
            principal: { type: kind, id },
            role: roleRef,
            target: grantTarget(target),
            propagate: spread,
          },
        }),
      );
    } catch (err) {
      throw grantError(t, err);
    }
    toast.success(t("permissions.added", { name: targets?.[targetIndex]?.label ?? label }));
    await onDone();
  }

  return (
    <FormDialog
      title={t("permissions.addTitle", { name: label })}
      description={t("permissions.addDescription")}
      submitLabel={t("permissions.add")}
      onClose={onClose}
      onSubmit={submit}
    >
      {targets && (
        <Field
          id="grant-target"
          label={t("permissions.target")}
          help={t("help.permissions.target")}
        >
          {(a11y) => (
            <NativeSelect
              id="grant-target"
              className="w-full"
              value={targetIndex}
              onChange={(e) => setTargetIndex(Number(e.target.value))}
              {...a11y}
            >
              {targets.map((c, i) => (
                <NativeSelectOption key={i} value={i}>
                  {c.label}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      <Field
        id="grant-kind"
        label={t("permissions.principalKind")}
        help={t("help.permissions.principalKind")}
      >
        {(a11y) => (
          <NativeSelect
            id="grant-kind"
            className="w-full"
            value={kind}
            onChange={(e) => {
              setKind(e.target.value as PrincipalRef["type"]);
              setPrincipal("");
            }}
            {...a11y}
          >
            <NativeSelectOption value="user">{t("permissions.user")}</NativeSelectOption>
            <NativeSelectOption value="group">{t("permissions.group")}</NativeSelectOption>
          </NativeSelect>
        )}
      </Field>
      <Field
        id="grant-principal"
        label={t(kind === "user" ? "permissions.user" : "permissions.group")}
        error={error}
        help={typed ? t("permissions.typedHint") : t("help.permissions.principal")}
      >
        {(a11y) =>
          typed ? (
            <>
              <Input
                id="grant-principal"
                list={listId}
                autoComplete="off"
                placeholder="00000000-0000-0000-0000-000000000000"
                value={principal}
                onChange={(e) => setPrincipal(e.target.value)}
                {...a11y}
              />
              <datalist id={listId}>
                {unique.map((c) => (
                  <option key={c.id} value={c.id}>
                    {c.name}
                  </option>
                ))}
              </datalist>
            </>
          ) : (
            <NativeSelect
              id="grant-principal"
              className="w-full"
              value={principal}
              onChange={(e) => setPrincipal(e.target.value)}
              {...a11y}
            >
              <NativeSelectOption value="">{t("permissions.choose")}</NativeSelectOption>
              {unique.map((c) => (
                <NativeSelectOption key={c.id} value={c.id}>
                  {c.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )
        }
      </Field>
      <Field
        id="grant-role"
        label={t("permissions.role")}
        error={roles.data && offered.length === 0 ? "permissions.noGrantableRole" : undefined}
        help={t("help.permissions.role")}
        info="roles.page"
      >
        {(a11y) => (
          <NativeSelect
            id="grant-role"
            className="w-full"
            value={role}
            onChange={(e) => setRole(e.target.value)}
            {...a11y}
          >
            {offered.map((r) => (
              <NativeSelectOption key={r.value} value={r.value}>
                {r.label}
              </NativeSelectOption>
            ))}
            {!roles.data && <NativeSelectOption value="">{t("common.loading")}</NativeSelectOption>}
          </NativeSelect>
        )}
      </Field>
      {target.type !== "object" && (
        <div className="flex items-center gap-2">
          <Checkbox
            id="grant-propagate"
            checked={propagate}
            onCheckedChange={(v) => setPropagate(v === true)}
          />
          <Label htmlFor="grant-propagate">{t("permissions.propagate")}</Label>
          <InfoButton
            topic="permissionsPropagate"
            label={t("permissions.propagate")}
            line={t("help.permissions.propagate")}
          />
        </div>
      )}
    </FormDialog>
  );
}
