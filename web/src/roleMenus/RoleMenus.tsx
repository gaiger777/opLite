// 역할별 메뉴(사용자 2026-12-31): 관리자가 역할마다 왼쪽 메뉴에 보일 항목을 고른다. 메뉴만 숨긴다 — 권한은 그대로이고 막는 것은 서버다.
// 저장하면 그 역할의 모든 사용자에게 바로 적용된다(설정 watch). 역할·권한 화면의 한 구획이다: 역할을 고르면 그 역할의 메뉴, 아니면 비교표.
import { useQueryClient } from "@tanstack/react-query";
import { Fragment, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useList, useSettings } from "@/api/live";
import type { components } from "@/api/schema";
import { Permissions } from "@/auth/permissions";
import { HintText } from "@/components/Hint";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { useMenuGate } from "@/layout/menuGate";
import { GROUPS, itemPresent, itemVisible, type NavItem } from "@/layout/nav";
import "@/roleMenus/strings";
import { patchSettings, settingsError } from "@/settings/save";
import { clusterHas } from "@/storage/san";

type HiddenMenus = components["schemas"]["HiddenMenus"];

export const ROLE_MENUS_FEATURE = "role-menus";
const ROLES = ["admin", "operator", "viewer", "auditor"] as const;
type MenuRole = (typeof ROLES)[number];

/** 왼쪽 메뉴를 정하는 역할인지(전역 역할 — 사용자 정의 역할은 아니다) */
export const isMenuRole = (name: string): name is MenuRole =>
  (ROLES as readonly string[]).includes(name);

const GATES = Object.fromEntries(ROLES.map((r) => [r, Permissions.fromRole(r)])) as Record<
  MenuRole,
  Permissions
>;
const MENUS = GROUPS.filter((g) => !g.hidden).map((g) => ({
  ...g,
  items: g.items.filter((i) => !i.hidden),
}));

/** 숨길 수 없는 메뉴(서버 `MENU_ALWAYS`·`MENU_ADMIN`) */
function locked(role: MenuRole, item: NavItem): "alwaysDashboard" | "alwaysAdmin" | null {
  if (item.id === "dashboard") return "alwaysDashboard";
  return role === "admin" && item.id === "users" ? "alwaysAdmin" : null;
}

/** 바꾼 것만: 역할 → 메뉴 id → 숨길지 */
type Changes = Partial<Record<MenuRole, Record<string, boolean>>>;

/** 저장된 것에 바꾼 것을 얹는다(차례대로). 이 웹이 모르는 메뉴는 그대로 둔다. */
function merged(saved: Partial<HiddenMenus>, changes: Changes = {}): Required<HiddenMenus> {
  const known = MENUS.flatMap((g) => g.items.map((i) => i.id));
  const of = (role: MenuRole) => {
    const now = saved[role] ?? [];
    return [
      ...known.filter((id) => changes[role]?.[id] ?? now.includes(id)),
      ...now.filter((id) => !known.includes(id)),
    ];
  };
  return {
    admin: of("admin"),
    operator: of("operator"),
    viewer: of("viewer"),
    auditor: of("auditor"),
  };
}

/** 고치는 중인 메뉴. 화면이 쥐므로 역할을 바꿔 골라도 저장하지 않은 것이 남는다. 그사이 다른 관리자가 저장한 것 위에 얹는다. */
export function useRoleMenus() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const nodes = useList("node");
  const [changes, setChanges] = useState<Changes>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stored = settings.data?.spec.hidden_menus ?? {};
  const saved = merged(stored);
  const hidden = merged(stored, changes);
  const supported = !nodes.data || clusterHas(nodes.data, ROLE_MENUS_FEATURE);
  return {
    hidden,
    error,
    supported,
    changed: JSON.stringify(hidden) !== JSON.stringify(saved),
    editable: !!settings.data && supported && !busy,
    toggle(role: MenuRole, id: string, show: boolean) {
      setChanges((c) => ({ ...c, [role]: { ...c[role], [id]: !show } }));
    },
    /** 이 역할들의 모든 메뉴를 보인다 */
    showAll(roles: readonly MenuRole[]) {
      const shown = (r: MenuRole) => Object.fromEntries(hidden[r].map((id) => [id, false]));
      setChanges((c) => ({
        ...c,
        ...Object.fromEntries(roles.map((r) => [r, { ...c[r], ...shown(r) }])),
      }));
    },
    cancel: () => setChanges({}),
    async save() {
      setBusy(true);
      setError(null);
      try {
        await patchSettings(queryClient, settings.data!.revision, { hidden_menus: hidden });
        setChanges({});
        toast.success(t("roleMenus.saved"));
      } catch (err) {
        setError(settingsError(t, err));
      } finally {
        setBusy(false);
      }
    },
  };
}

type Menus = ReturnType<typeof useRoleMenus>;

/** 지금 왼쪽 메뉴에 있는 것만 적는다(Kubernetes는 그 레이블을 단 VM이 있을 때만 — 사용자 2026-12-31). 저장한 값은 남는다. */
function usePresentMenus() {
  const gate = useMenuGate();
  return MENUS.map((g) => ({ ...g, items: g.items.filter((i) => itemPresent(i, gate)) }));
}

/** "20개 중 12개 표시" */
function useShown({ hidden }: Menus) {
  const { t } = useTranslation();
  const present = usePresentMenus();
  return (role: MenuRole) => {
    const seen = present.flatMap((g) => g.items).filter((i) => itemVisible(i, GATES[role]));
    return t("roleMenus.shown", {
      total: seen.length,
      count: seen.filter((i) => !hidden[role].includes(i.id)).length,
    });
  };
}

export function RoleMenus({
  menus,
  role,
  className,
}: {
  menus: Menus;
  /** 이 역할만(없으면 모든 역할의 비교표) */
  role?: MenuRole;
  className: string;
}) {
  const { t } = useTranslation();
  const { hidden, changed, supported, editable } = menus;
  const shown = useShown(menus);
  const roles = role ? [role] : ROLES;
  return (
    <section aria-labelledby="role-menus-title" className={className}>
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex min-w-0 flex-1 basis-72 flex-col gap-1">
          <h2 id="role-menus-title" className="text-sm font-semibold">
            {t("roleInfo.page.menus")}
            {role && (
              <span className="ml-2 text-xs font-normal text-muted-foreground">{shown(role)}</span>
            )}
          </h2>
          <p className="text-[13px] text-muted-foreground">{t("roleMenus.intro")}</p>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button
            variant="outline"
            size="sm"
            disabled={!editable || roles.every((r) => hidden[r].length === 0)}
            onClick={() => menus.showAll(roles)}
          >
            {t("roleMenus.reset")}
          </Button>
          {changed && (
            <Button variant="outline" size="sm" onClick={menus.cancel}>
              {t("common.cancel")}
            </Button>
          )}
          <Button size="sm" disabled={!editable || !changed} onClick={() => void menus.save()}>
            {t("roleMenus.save")}
          </Button>
        </div>
      </div>
      {menus.error && (
        <p role="alert" className="text-sm text-destructive">
          {menus.error}
        </p>
      )}
      <p role="status" className="text-[13px] text-warning-fg empty:hidden">
        {!supported ? t("roleMenus.upgrading") : changed && t("roleMenus.unsaved")}
      </p>
      {role ? <Checklist menus={menus} role={role} /> : <Matrix menus={menus} />}
      <p className="text-[13px] text-muted-foreground">{t("roleMenus.note")}</p>
    </section>
  );
}

/** 역할 하나의 메뉴: 묶음마다 체크 목록 */
function Checklist({ menus, role }: { menus: Menus; role: MenuRole }) {
  const { t } = useTranslation();
  const id = useId();
  const present = usePresentMenus();
  return (
    <div className="gap-x-6 sm:columns-2 xl:columns-3">
      {present.map((group) => (
        <section
          key={group.id}
          aria-labelledby={`${id}-${group.id}`}
          className="flex break-inside-avoid flex-col gap-1 pb-3"
        >
          <h3 id={`${id}-${group.id}`} className="text-xs font-medium text-muted-foreground">
            {t(group.key)}
          </h3>
          <ul className="flex flex-col border-l pl-3">
            {group.items.map((item) => (
              <li key={item.id} className="flex min-h-7 items-center gap-2 text-sm">
                <Cell role={role} item={item} menus={menus} named />
              </li>
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}

/** 메뉴 × 역할 비교표 */
function Matrix({ menus }: { menus: Menus }) {
  const { t } = useTranslation();
  const shown = useShown(menus);
  const present = usePresentMenus();
  return (
    <div className="rounded-lg border">
      <Table aria-label={t("roleMenus.table")}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("roleMenus.menu")}</TableHead>
            {ROLES.map((role) => (
              <TableHead key={role} className="py-2">
                <span className="block text-foreground">{t(`roles.${role}`)}</span>
                <span className="block text-xs font-normal">{shown(role)}</span>
              </TableHead>
            ))}
          </TableRow>
        </TableHeader>
        <TableBody>
          {present.map((group) => (
            <Fragment key={group.id}>
              <TableRow className="bg-muted/50 hover:bg-muted/50">
                <TableHead colSpan={ROLES.length + 1} scope="colgroup" className="h-8 text-xs">
                  {t(group.key)}
                </TableHead>
              </TableRow>
              {group.items.map((item) => (
                <TableRow key={item.id}>
                  <TableHead scope="row" className="pl-5 font-normal text-foreground">
                    {t(item.key)}
                  </TableHead>
                  {ROLES.map((role) => (
                    <TableCell key={role}>
                      <Cell role={role} item={item} menus={menus} />
                    </TableCell>
                  ))}
                </TableRow>
              ))}
            </Fragment>
          ))}
        </TableBody>
      </Table>
    </div>
  );
}

/** 칸 하나: 고르기, 또는 고를 수 없는 까닭. `named`면 메뉴 이름을 함께 적는다(체크 목록) */
function Cell({
  role,
  item,
  menus,
  named = false,
}: {
  role: MenuRole;
  item: NavItem;
  menus: Menus;
  named?: boolean;
}) {
  const { t } = useTranslation();
  const name = t(`roles.${role}`);
  const menu = t(item.key);
  const fixed = !itemVisible(item, GATES[role])
    ? {
        text: t("roleMenus.noAccess"),
        hint: t(
          item.pages.every((p) => p.admin) ? "roleMenus.adminOnlyHint" : "roleMenus.noAccessHint",
          { role: name },
        ),
      }
    : null;
  const why = locked(role, item);
  const state = fixed ?? (why && { text: t("roleMenus.always"), hint: t(`roleMenus.${why}`) });
  if (state) {
    return (
      <>
        {named && <span className={fixed ? "text-muted-foreground" : undefined}>{menu}</span>}
        <span className={named ? "text-xs" : undefined}>
          <HintText hint={state.hint}>{state.text}</HintText>
        </span>
      </>
    );
  }
  const box = (
    <Checkbox
      aria-label={t("roleMenus.cell", { role: name, menu })}
      checked={!menus.hidden[role].includes(item.id)}
      disabled={!menus.editable}
      onCheckedChange={(on) => menus.toggle(role, item.id, on === true)}
    />
  );
  return named ? (
    <label className="flex items-center gap-2">
      {box}
      {menu}
    </label>
  ) : (
    box
  );
}
