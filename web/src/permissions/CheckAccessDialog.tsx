import { useQuery } from "@tanstack/react-query";
import { cn } from "cn";
import { Check, Minus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Grant } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import type { Target } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { objectParam, roleName, useAccessRoles } from "@/permissions/grants";
import { HUMAN } from "@/permissions/human";
import { usePrincipalNames } from "@/permissions/PermissionsPanel";
import { type PrincipalMatch, PrincipalPicker } from "@/permissions/PrincipalPicker";

type Source = components["schemas"]["PrivilegeSource"];

/**
 * 사용자로 확인(설계 §6.3): 한 사용자가 이 대상에서 할 수 있는 것을 사람 말 묶음 ✓/–로, ✓ 옆에 근거(grant의 주체·역할·
 * 건 곳, 전역 역할)를 보인다. 폴더면 "안 자원"(기본)과 "폴더 자체"를 바꿔 본다(propagate 거짓 grant의 차이). 자기 자신은
 * 누구나, 남은 그 대상의 `permission.modify`가 있어야 고를 수 있다(서버가 같은 규칙).
 */
export function CheckAccessDialog({
  target,
  label,
  initial,
  onClose,
}: {
  target: Target;
  label: string;
  /** 처음 볼 사용자(공간 구성원 줄의 "할 수 있는 것 보기" — 계획 102-4). 없으면 나 */
  initial?: PrincipalMatch;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const me = usePrincipal();
  const manage = perms.has("permission.modify", target);
  const [who, setWho] = useState<PrincipalMatch[]>(initial ? [initial] : []);
  const user = who[0] ?? { type: "user" as const, id: me.user, name: me.name };
  const [scope, setScope] = useState<"contents" | "self">("contents");
  const folderish = target.type !== "object";
  const object = objectParam(target);
  const effective = useQuery({
    queryKey: ["permissions", "effective", object, user.id, folderish ? scope : ""],
    queryFn: () =>
      call(
        api.GET("/permissions/effective", {
          params: {
            query: {
              ...(user.id !== me.user && { user: user.id }),
              object,
              ...(folderish && { scope }),
            },
          },
        }),
      ),
    retry: false,
  });
  const roles = useAccessRoles();
  const folderPath = useFolderPaths();
  const data = effective.data;
  const names = usePrincipalNames(data?.principals);
  const grants = new Map(((data?.grants ?? []) as Grant[]).map((g) => [g.id, g]));
  const have = new Set(data?.privileges ?? []);

  const sourceText = (s: Source) => {
    if (s.type === "global_role") {
      return t("inventory.check.globalRole", { role: t(`roles.${s.role}`) });
    }
    if (s.type === "shared") {
      return t("inventory.check.shared");
    }
    const g = grants.get(s.id);
    if (!g) {
      return t("inventory.check.grant");
    }
    const p = g.spec.principal;
    const holder =
      p.type === "group"
        ? t("inventory.groupNamed", { name: p.id === user.id ? user.name : groupName(p.id) })
        : p.id === user.id
          ? user.name
          : (names.get(p.id) ?? p.id.slice(-8));
    const where =
      g.spec.target.type === "root"
        ? t("inventory.check.fromRoot")
        : g.spec.target.type === "folder"
          ? t("inventory.check.from", { path: folderPath(g.spec.target.id) })
          : t("inventory.check.onItem");
    return `${holder} · ${roleName(g.spec.role, roles.data, t)} · ${where}`;
  };
  // 그룹 이름은 위임자가 읽지 못할 수 있다(그때는 id 끝). 사용자로 확인에서 고른 주체의 그룹은 알 수 없으므로 찾은 목록에서.
  const groupName = (id: string) =>
    names.get(id) ?? who.find((p) => p.id === id)?.name ?? id.slice(-8);

  const fromGroups =
    data !== undefined &&
    data.privileges.length > 0 &&
    Object.values(data.sources ?? {})
      .flat()
      .every((s) => s.type === "grant" && grants.get(s.id)?.spec.principal.type === "group");

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent size="lg" className="flex max-h-[90svh] flex-col">
        <DialogHeader>
          <DialogTitle>{t("inventory.check.title", { user: user.name, name: label })}</DialogTitle>
          <DialogDescription>
            {folderish ? t("inventory.check.descriptionFolder") : t("inventory.check.description")}
          </DialogDescription>
        </DialogHeader>
        <div className="-mx-4 flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-4">
          {manage && (
            <PrincipalPicker
              id="check-user"
              label={t("inventory.check.pick")}
              chosen={who}
              onChange={(next) => setWho(next.slice(-1))}
              multiple={false}
              usersOnly
            />
          )}
          {folderish && (
            <div
              role="group"
              aria-label={t("inventory.check.scope")}
              className="flex flex-wrap gap-1.5"
            >
              {(["contents", "self"] as const).map((s) => (
                <Button
                  key={s}
                  type="button"
                  size="sm"
                  variant="outline"
                  aria-pressed={scope === s}
                  className={cn("rounded-full", scope === s && "bg-brand-soft text-brand-fg")}
                  onClick={() => setScope(s)}
                >
                  {t(`inventory.check.scopeOf.${s}`, { name: label })}
                </Button>
              ))}
            </div>
          )}
          {effective.isError && (
            <p role="alert" className="text-sm text-danger-fg">
              {t("inventory.check.failed")}
            </p>
          )}
          {data && (
            <ul
              className="grid gap-x-6 gap-y-1.5 text-sm sm:grid-cols-2"
              aria-label={t("inventory.check.list")}
            >
              {HUMAN.map((h) => {
                const yes = h.privileges.every((p) => have.has(p));
                const sources = yes ? (data.sources?.[h.privileges[0]!] ?? []) : [];
                return (
                  <li key={h.id} className="flex min-w-0 items-start gap-1.5">
                    {yes ? (
                      <Check
                        className="mt-0.5 size-4 shrink-0 text-success-fg"
                        aria-label={t("inventory.grant.yes")}
                      />
                    ) : (
                      <Minus
                        className="mt-0.5 size-4 shrink-0 text-muted-foreground"
                        aria-label={t("inventory.grant.no")}
                      />
                    )}
                    <span className="min-w-0">
                      <span className={yes ? "font-medium" : "text-muted-foreground"}>
                        {t(`inventory.human.${h.id}`)}
                      </span>
                      {sources.length > 0 && (
                        <span className="text-xs text-muted-foreground">
                          {" — "}
                          {sources.map(sourceText).join("; ")}
                        </span>
                      )}
                    </span>
                  </li>
                );
              })}
            </ul>
          )}
          {data && (
            <p className="rounded-[9px] bg-muted px-3 py-2.5 text-sm">
              {data.role === "none"
                ? t("inventory.check.summaryNone", { user: user.name })
                : t("inventory.check.summary", {
                    user: user.name,
                    role: t(`roles.${data.role}`),
                  })}
              {fromGroups && ` ${t("inventory.check.allFromGroups")}`}
            </p>
          )}
        </div>
        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose}>
            {t("inventory.check.close")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
