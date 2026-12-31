import { useQueryClient } from "@tanstack/react-query";
import { Fragment, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useList, useSettings } from "@/api/live";
import type { components } from "@/api/schema";
import { Permissions } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { HintText } from "@/components/Hint";
import { PageHeader } from "@/components/PageHeader";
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
import { GROUPS, itemVisible, type NavItem } from "@/layout/nav";
import "@/roleMenus/strings";
import { patchSettings, settingsError } from "@/settings/save";
import { clusterHas } from "@/storage/san";

type HiddenMenus = components["schemas"]["HiddenMenus"];

export const ROLE_MENUS_FEATURE = "role-menus";
const ROLES = ["admin", "operator", "viewer", "auditor"] as const;
type MenuRole = (typeof ROLES)[number];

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

/** 저장할 꼴: 이 웹이 아는 메뉴만, 차례대로 */
function normal(hidden: Partial<HiddenMenus>): Required<HiddenMenus> {
  const known = MENUS.flatMap((g) => g.items.map((i) => i.id));
  const of = (role: MenuRole) => known.filter((id) => hidden[role]?.includes(id));
  return {
    admin: of("admin"),
    operator: of("operator"),
    viewer: of("viewer"),
    auditor: of("auditor"),
  };
}

/**
 * 역할별 메뉴(사용자 2026-12-31): 관리자가 역할마다 왼쪽 메뉴에 보일 항목을 고른다. 메뉴만 숨긴다 — 권한은 그대로이고 막는 것은 서버다.
 * 저장하면 그 역할의 모든 사용자에게 바로 적용된다(설정 watch).
 */
export function RoleMenusPage() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const admin = usePermissions().has("cluster.admin");
  const settings = useSettings();
  const nodes = useList("node");
  const [draft, setDraft] = useState<Required<HiddenMenus> | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!admin) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader nav="/settings/menus" />
        <p className="text-sm text-muted-foreground">{t("users.adminOnly")}</p>
      </div>
    );
  }
  const saved = normal(settings.data?.spec.hidden_menus ?? {});
  const hidden = draft ?? saved;
  const changed = JSON.stringify(hidden) !== JSON.stringify(saved);
  const supported = !nodes.data || clusterHas(nodes.data, ROLE_MENUS_FEATURE);
  const editable = !!settings.data && supported && !busy;

  function toggle(role: MenuRole, id: string, show: boolean) {
    setDraft(
      normal({
        ...hidden,
        [role]: show ? hidden[role].filter((m) => m !== id) : [...hidden[role], id],
      }),
    );
  }

  async function save() {
    setBusy(true);
    setError(null);
    try {
      await patchSettings(queryClient, settings.data!.revision, { hidden_menus: hidden });
      setDraft(null);
      toast.success(t("roleMenus.saved"));
    } catch (err) {
      setError(settingsError(t, err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="role-menus-title"
        nav="/settings/menus"
        intro={t("roleMenus.intro")}
        actions={
          <>
            <Button
              variant="outline"
              disabled={!editable || ROLES.every((r) => hidden[r].length === 0)}
              onClick={() => setDraft(normal({}))}
            >
              {t("roleMenus.reset")}
            </Button>
            <Button disabled={!editable || !changed} onClick={() => void save()}>
              {t("common.save")}
            </Button>
          </>
        }
      />
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      <p role="status" className="text-[13px] text-warning-fg empty:hidden">
        {!supported ? t("roleMenus.upgrading") : changed && t("roleMenus.unsaved")}
      </p>
      <div className="rounded-lg border">
        <Table aria-label={t("roleMenus.table")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("roleMenus.menu")}</TableHead>
              {ROLES.map((role) => {
                const items = MENUS.flatMap((g) => g.items);
                const total = items.filter((i) => itemVisible(i, GATES[role]));
                return (
                  <TableHead key={role} className="py-2">
                    <span className="block text-foreground">{t(`roles.${role}`)}</span>
                    <span className="block text-xs font-normal">
                      {t("roleMenus.shown", {
                        total: total.length,
                        count: total.filter((i) => !hidden[role].includes(i.id)).length,
                      })}
                    </span>
                  </TableHead>
                );
              })}
            </TableRow>
          </TableHeader>
          <TableBody>
            {MENUS.map((group) => (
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
                        <Cell
                          role={role}
                          item={item}
                          shown={!hidden[role].includes(item.id)}
                          disabled={!editable}
                          onChange={(show) => toggle(role, item.id, show)}
                        />
                      </TableCell>
                    ))}
                  </TableRow>
                ))}
              </Fragment>
            ))}
          </TableBody>
        </Table>
      </div>
      <p className="text-[13px] text-muted-foreground">{t("roleMenus.note")}</p>
    </div>
  );
}

function Cell({
  role,
  item,
  shown,
  disabled,
  onChange,
}: {
  role: MenuRole;
  item: NavItem;
  shown: boolean;
  disabled: boolean;
  onChange(show: boolean): void;
}) {
  const { t } = useTranslation();
  const name = t(`roles.${role}`);
  if (!itemVisible(item, GATES[role])) {
    return (
      <HintText hint={t("roleMenus.noAccessHint", { role: name })}>
        {t("roleMenus.noAccess")}
      </HintText>
    );
  }
  const why = locked(role, item);
  if (why) {
    return <HintText hint={t(`roleMenus.${why}`)}>{t("roleMenus.always")}</HintText>;
  }
  return (
    <Checkbox
      aria-label={t("roleMenus.cell", { role: name, menu: t(item.key) })}
      checked={shown}
      disabled={disabled}
      onCheckedChange={(on) => onChange(on === true)}
    />
  );
}
