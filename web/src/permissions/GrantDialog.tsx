import { useQueries, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { Check, ChevronDown, ChevronRight, Sparkles } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { api, ApiError, call } from "@/api/client";
import type { AccessRole, RoleRef } from "@/api/types";
import type { Target } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { FormDialog } from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import { countOf, type FolderCounts, ITEM_KINDS } from "@/inventory/model";
import {
  grantable,
  grantError,
  grantTarget,
  objectParam,
  useAccessRoles,
} from "@/permissions/grants";
import {
  createRecommended,
  HUMAN,
  humanPrivileges,
  missingRecommended,
  RECOMMENDED,
  recommendedError,
  roleLabel,
  roleSummary,
} from "@/permissions/human";
import { type PrincipalMatch, PrincipalPicker } from "@/permissions/PrincipalPicker";

function roleKey(role: AccessRole) {
  return role.builtin ? `builtin:${role.name}` : `custom:${role.id}`;
}

function roleRef(role: AccessRole): RoleRef {
  return role.builtin
    ? { type: "builtin", role: role.name as "admin" | "operator" | "viewer" }
    : { type: "custom", id: role.id! };
}

/** 미리 보기의 "무엇에": 종류별 하위 포함 수 */
function reach(t: ReturnType<typeof useTranslation>["t"], counts: FolderCounts | undefined) {
  return ITEM_KINDS.map((k) => [k, countOf(counts?.subtree, [k])] as const)
    .filter(([, n]) => n > 0)
    .map(([k, n]) => t(`inventory.countOf.${k}`, { count: n }))
    .join(" · ");
}

/**
 * 권한 주기(설계 §6.2): 한 화면 세 칸 — 누구에게(이름으로 찾기, 여러 명) · 어떤 역할(카드 — 줄 수 없는 것은 까닭과 함께 흐림,
 * 역할 비교, 추천 역할 만들기) · 어디까지(폴더면 하위 포함 / 폴더 자체만). 아래 미리 보기(누가 · 무엇에 · 사용자마다 새로
 * 생기는 권한)와 서버 `dry_run`의 거절을 보인 뒤 주체마다 `POST /grants`.
 */
export function GrantDialog({
  target,
  label,
  counts,
  onClose,
}: {
  target: Target;
  label: string;
  /** 대상 폴더의 개수(미리 보기의 "무엇에") */
  counts?: FolderCounts;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const roles = useAccessRoles();
  const admin = perms.has("cluster.admin");
  const [who, setWho] = useState<PrincipalMatch[]>([]);
  const [chosenRole, setRole] = useState<string | null>(null);
  const [propagate, setPropagate] = useState(true);
  const [compare, setCompare] = useState(false);
  const [creating, setCreating] = useState(false);
  const spread = target.type === "object" ? true : propagate;
  const list = (roles.data ?? []).filter((r) => r.builtin || r.id);
  const able = (r: AccessRole) => grantable(perms, r.privileges, target, spread);
  const fallback =
    list.find((r) => !r.builtin && r.name === RECOMMENDED[0].name && able(r)) ??
    list.find((r) => r.builtin && r.name === "operator" && able(r)) ??
    list.find(able);
  const role =
    list.find((r) => roleKey(r) === chosenRole && able(r)) ?? (chosenRole ? undefined : fallback);
  const missing = admin && target.type === "folder" ? missingRecommended(roles.data) : [];
  // 역할 카드의 roving tabindex
  const cards = useRef(new Map<string, HTMLElement>());
  const enabled = list.filter(able);
  const tabStop = role ? roleKey(role) : enabled[0] ? roleKey(enabled[0]) : undefined;
  const object = objectParam(target);
  const scope = target.type === "object" ? undefined : "contents";

  // 서버 `dry_run`: 주체마다 위임 검사(통과/403 까닭) — 쓰지 않는다.
  const checks = useQueries({
    queries: role
      ? who.map((p) => ({
          queryKey: ["grant-dry-run", object, p.type, p.id, roleKey(role), spread],
          queryFn: async () => {
            try {
              await call(
                api.POST("/grants", {
                  params: { query: { dry_run: true } },
                  body: {
                    principal: { type: p.type, id: p.id },
                    role: roleRef(role),
                    target: grantTarget(target),
                    propagate: spread,
                  },
                }),
              );
              return null;
            } catch (err) {
              return err instanceof ApiError ? err.message : String(err);
            }
          },
          staleTime: 0,
          gcTime: 0,
        }))
      : [],
  });
  const refusals = checks
    .map((c, i) => (c.data ? { name: who[i]!.name, message: c.data } : null))
    .filter((x): x is { name: string; message: string } => x !== null);
  // 사용자마다 지금 권한(5명까지 — 넘으면 개인별은 생략)
  const users = who.filter((p) => p.type === "user").slice(0, 5);
  const current = useQueries({
    queries: users.map((p) => ({
      queryKey: ["permissions", "effective", object, p.id, scope ?? ""],
      queryFn: () =>
        call(
          api.GET("/permissions/effective", {
            params: { query: { user: p.id, object, ...(scope && { scope }) } },
          }),
        ),
      retry: false,
    })),
  });

  async function submit() {
    if (!role || who.length === 0) {
      return false;
    }
    let ok = 0;
    const failed: string[] = [];
    for (const p of who) {
      try {
        await call(
          api.POST("/grants", {
            body: {
              principal: { type: p.type, id: p.id },
              role: roleRef(role),
              target: grantTarget(target),
              propagate: spread,
            },
          }),
        );
        ok++;
      } catch (err) {
        const e = grantError(t, err);
        failed.push(`${p.name}: ${e instanceof Error ? e.message : String(e)}`);
      }
    }
    await queryClient.invalidateQueries({ queryKey: ["permissions"] });
    if (failed.length === 0) {
      toast.success(t("inventory.grant.done", { count: ok, name: label }));
      return;
    }
    toast.error(t("inventory.grant.partly", { ok, failed: failed.length, name: label }), {
      description: failed.join("\n"),
      duration: Infinity,
    });
    if (ok === 0) {
      throw new Error(failed.join("\n"));
    }
  }

  const reachText = target.type === "folder" && spread ? reach(t, counts) : "";

  return (
    <FormDialog
      title={t("inventory.grant.title", { name: label })}
      description={t("inventory.grant.description")}
      submitLabel={t("inventory.grant.submit", { count: who.length })}
      submitDisabled={!role || who.length === 0 || refusals.length > 0}
      className="sm:max-w-3xl"
      onClose={onClose}
      onSubmit={submit}
    >
      <section aria-labelledby="grant-who" className="flex flex-col gap-1.5">
        <h3 id="grant-who" className="text-xs font-medium text-muted-foreground">
          {t("inventory.grant.who")}
        </h3>
        <PrincipalPicker
          id="grant-principal"
          label={t("inventory.grant.search")}
          chosen={who}
          onChange={setWho}
        />
      </section>
      <section aria-labelledby="grant-role" className="flex flex-col gap-1.5">
        <div className="flex items-center justify-between gap-2">
          <h3 id="grant-role" className="text-xs font-medium text-muted-foreground">
            {t("inventory.grant.role")}
          </h3>
          <Button
            type="button"
            variant="link"
            size="sm"
            aria-expanded={compare}
            onClick={() => setCompare((v) => !v)}
          >
            {t("inventory.grant.compare")}
            {compare ? <ChevronDown /> : <ChevronRight />}
          </Button>
        </div>
        {missing.length > 0 && (
          <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-dashed px-3 py-2 text-sm">
            <span className="flex items-center gap-1.5">
              <Sparkles className="size-4 text-brand" aria-hidden />
              {t("inventory.recommended.offer")}
            </span>
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={creating}
              onClick={() => {
                setCreating(true);
                void createRecommended(t, roles.data)
                  .then(() => toast.success(t("inventory.recommended.created")))
                  .catch((err: unknown) => toast.error(recommendedError(t, err)))
                  // 하나만 만들고 실패해도 만든 것은 카드로 보이게 다시 읽는다.
                  .finally(() => {
                    setCreating(false);
                    void queryClient.invalidateQueries({ queryKey: ["access-roles"] });
                  });
              }}
            >
              {t("inventory.recommended.create")}
            </Button>
          </div>
        )}
        <div
          role="radiogroup"
          aria-labelledby="grant-role"
          className="grid gap-2 sm:grid-cols-2 lg:grid-cols-3"
        >
          {list.map((r) => {
            const ok = able(r);
            const on = role !== undefined && roleKey(r) === roleKey(role);
            return (
              // 카드는 두 줄(이름 + 요약)이라 단추 대신 radio 역할의 칸이다. radio 무리처럼 Tab 자리는 고른 카드 하나(없으면 고를 수
              // 있는 첫 카드)이고, 화살표가 고를 수 있는 카드 사이를 돌며 고른다. Space·Enter도 고른다.
              <div
                key={roleKey(r)}
                ref={(el) => {
                  if (el) {
                    cards.current.set(roleKey(r), el);
                  } else {
                    cards.current.delete(roleKey(r));
                  }
                }}
                role="radio"
                tabIndex={roleKey(r) === tabStop ? 0 : -1}
                aria-checked={on}
                aria-disabled={!ok}
                onClick={() => ok && setRole(roleKey(r))}
                onKeyDown={(e) => {
                  if (e.key === " " || e.key === "Enter") {
                    e.preventDefault();
                    if (ok) {
                      setRole(roleKey(r));
                    }
                    return;
                  }
                  const step =
                    e.key === "ArrowDown" || e.key === "ArrowRight"
                      ? 1
                      : e.key === "ArrowUp" || e.key === "ArrowLeft"
                        ? -1
                        : 0;
                  if (step === 0 || enabled.length === 0) {
                    return;
                  }
                  e.preventDefault();
                  const at = enabled.findIndex((x) => roleKey(x) === roleKey(r));
                  const next = enabled[at < 0 ? 0 : (at + step + enabled.length) % enabled.length]!;
                  setRole(roleKey(next));
                  cards.current.get(roleKey(next))?.focus();
                }}
                className={cn(
                  "flex min-h-16 flex-col items-start gap-0.5 rounded-lg border px-3 py-2 text-left outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
                  on && "border-2 border-brand bg-brand-soft/50",
                  !ok && "cursor-not-allowed border-dashed opacity-60",
                )}
              >
                <span className="text-sm font-semibold">{roleLabel(t, r)}</span>
                <span className="line-clamp-2 text-xs text-muted-foreground">
                  {ok ? roleSummary(t, r) : t("inventory.grant.tooBroad")}
                </span>
              </div>
            );
          })}
          {admin && (
            <Link
              to="/settings/roles"
              className="flex min-h-16 flex-col items-start justify-center gap-0.5 rounded-lg border px-3 py-2 text-left hover:bg-muted"
            >
              <span className="text-sm font-semibold">{t("inventory.grant.newRole")}</span>
              <span className="text-xs text-muted-foreground">
                {t("inventory.grant.newRoleHint")}
              </span>
            </Link>
          )}
        </div>
        {compare && <RoleCompare roles={list} />}
      </section>
      {target.type !== "object" && (
        <fieldset className="flex flex-col gap-1.5">
          <legend className="mb-1.5 text-xs font-medium text-muted-foreground">
            {t("inventory.grant.scope")}
          </legend>
          {([true, false] as const).map((value) => (
            <div key={String(value)} className="flex items-start gap-2 text-sm">
              <input
                id={`grant-scope-${value}`}
                type="radio"
                name="grant-scope"
                aria-describedby={`grant-scope-${value}-hint`}
                className="mt-1 accent-(--brand)"
                checked={propagate === value}
                onChange={() => setPropagate(value)}
              />
              <div className="min-w-0">
                <label htmlFor={`grant-scope-${value}`} className="font-semibold">
                  {value
                    ? t("inventory.grant.scopeAll", { name: label })
                    : t("inventory.grant.scopeSelf", { name: label })}
                </label>{" "}
                <span id={`grant-scope-${value}-hint`} className="text-muted-foreground">
                  {value
                    ? t("inventory.grant.scopeAllHint", { count: counts?.subtree.folder ?? 0 })
                    : t("inventory.grant.scopeSelfHint")}
                </span>
              </div>
            </div>
          ))}
        </fieldset>
      )}
      {who.length > 0 && role && (
        <div
          aria-live="polite"
          className="flex flex-col gap-1 rounded-[9px] bg-muted px-3 py-2.5 text-sm"
        >
          <p>
            <span className="font-medium">{t("inventory.grant.preview")}</span>
            {" — "}
            {t(reachText ? "inventory.grant.previewReach" : "inventory.grant.previewPlain", {
              who: who
                .map((p) =>
                  p.type === "group"
                    ? t("inventory.grant.groupWithCount", { name: p.name, count: p.members ?? 0 })
                    : p.name,
                )
                .join(", "),
              what: reachText,
              where: label,
              role: roleLabel(t, role),
            })}
          </p>
          {users.map((p, i) => {
            const have = new Set(current[i]?.data?.privileges ?? []);
            if (!current[i]?.data) {
              return null;
            }
            const fresh = role.privileges.filter((x) => !have.has(x));
            const already = role.privileges.filter((x) => have.has(x));
            return (
              <p key={p.id} className="text-muted-foreground">
                {fresh.length > 0
                  ? t("inventory.grant.newFor", { name: p.name, list: humanPrivileges(t, fresh) })
                  : t("inventory.grant.nothingNew", { name: p.name })}
                {already.length > 0 &&
                  fresh.length > 0 &&
                  ` ${t("inventory.grant.already", { list: humanPrivileges(t, already) })}`}
              </p>
            );
          })}
          {refusals.map((r) => (
            <p key={r.name} role="alert" className="text-danger-fg">
              {t("inventory.grant.refused", { name: r.name, message: r.message })}
            </p>
          ))}
        </div>
      )}
      {roles.data && list.every((r) => !able(r)) && (
        <p role="alert" className="text-sm text-danger-fg">
          {t("permissions.noGrantableRole")}
        </p>
      )}
    </FormDialog>
  );
}

/** 역할 비교: 사람 말 권한 × 역할 체크 표 */
function RoleCompare({ roles }: { roles: readonly AccessRole[] }) {
  const { t } = useTranslation();
  return (
    <div className="overflow-x-auto rounded-lg border">
      <table className="w-full text-xs" aria-label={t("inventory.grant.compareTable")}>
        <thead className="bg-muted">
          <tr>
            <th className="px-2 py-1.5 text-left font-medium">{t("inventory.grant.privilege")}</th>
            {roles.map((r) => (
              <th key={roleKey(r)} className="px-2 py-1.5 font-medium whitespace-nowrap">
                {roleLabel(t, r)}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {HUMAN.map((h) => (
            <tr key={h.id} className="border-t">
              <th scope="row" className="px-2 py-1 text-left font-normal">
                {t(`inventory.human.${h.id}`)}
              </th>
              {roles.map((r) => {
                const has =
                  (r.builtin && r.name === "admin") ||
                  h.privileges.every((p) => r.privileges.includes(p));
                return (
                  <td key={roleKey(r)} className="px-2 py-1 text-center">
                    {has ? (
                      <Check className="mx-auto size-3.5" aria-label={t("inventory.grant.yes")} />
                    ) : (
                      <span aria-label={t("inventory.grant.no")}>–</span>
                    )}
                  </td>
                );
              })}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
