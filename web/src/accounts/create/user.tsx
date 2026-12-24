// 사용자 만들기 빠른 카드(만들기 개편 CX-5, 설계 §10 줄 14): 이름·비밀번호(만들기·보이기)·확인, 클러스터 역할은 "자동" 칩(기본
// 공간 권한만 — 계획 102), 공간에 넣기(골라서 — 공간과 역할 셋). 요청은 `POST /users {name, role, password}`, 공간을 골랐으면 이어서
// 그 공간에 구성원 grant. 만든 뒤 토스트의 "그룹에 넣기"는 그 사용자를 구성원으로 담은 새 그룹 카드로 이어 간다(초안 —
// `composer/draft.ts`).
import { Eye, EyeOff, Wand2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { toast } from "sonner";

import { type PasswordPolicy, passwordErrors, usePasswordPolicy } from "@/accounts/password";
import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { putDraft } from "@/composer/draft";
import { QuickCreate } from "@/composer/QuickCreate";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { grantError, SPACE_ROLES, type SpaceRole } from "@/permissions/grants";
import { validName } from "@/vms/form";

type Role = components["schemas"]["Role"];

/** 클러스터 역할(설계 §5.2 차례 — 공간 권한만이 먼저) */
const ROLES: readonly Role[] = ["none", "viewer", "auditor", "operator", "admin"];

export interface UserValues {
  name: string;
  role: Role;
  /** 사람이 역할을 골랐는지(아니면 "자동" 칩) */
  roleSet: boolean;
  password: string;
  confirm: string;
  /** 비밀번호를 글자로 보이기 */
  show: boolean;
  /** 넣을 공간(빈 글이면 넣지 않음)과 그 역할 */
  space: string;
  spaceRole: SpaceRole;
  /** 첫 로그인에 비밀번호를 바꾸게 한다(계획 127 — 기본 켬) */
  mustChange: boolean;
}

export const initialUser = (): UserValues => ({
  name: "",
  role: "none",
  roleSet: false,
  space: "",
  spaceRole: "operator",
  password: "",
  confirm: "",
  show: false,
  mustChange: true,
});

/** 헷갈리는 글자(0·O·1·l·I)를 뺀 글자 */
const ALPHABET = "abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/** 브라우저의 암호 난수로 만든 비밀번호(기본 16자 — 서버 최소 8자) */
export function generatePassword(length = 16): string {
  const random = crypto.getRandomValues(new Uint32Array(length));
  return Array.from(random, (n) => ALPHABET[n % ALPHABET.length]).join("");
}

/** 지금 대화상자의 요청 본문 그대로 */
export const userRequest = (v: UserValues) => ({
  name: v.name,
  role: v.role,
  password: v.password,
  ...(v.mustChange && { must_change_password: true }),
});

/** 만들 수 없는 까닭(번역 키) */
export function userProblem(v: UserValues, policy?: PasswordPolicy): string | null {
  if (!validName(v.name)) {
    return "forms.name";
  }
  const errors = passwordErrors(v.password, v.confirm, policy);
  return errors.password ?? errors.confirm ?? null;
}

export function QuickUser({
  open,
  onOpenChange,
  onDone,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  onDone(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const perms = usePermissions();
  const policy = usePasswordPolicy();
  const folders = useList("folder");
  const path = useFolderPaths();
  // 구성원을 더할 수 있는 공간(경로순)
  const spaces = (folders.data ?? [])
    .filter(
      (f) =>
        f.spec.kind === "workspace" && perms.has("permission.modify", { type: "folder", id: f.id }),
    )
    .map((f) => ({ id: f.id, path: path(f.id) }))
    .sort((a, b) => a.path.localeCompare(b.path));
  const spacePath = (id: string) => spaces.find((s) => s.id === id)?.path ?? "";
  return (
    <QuickCreate<UserValues>
      title={t("create.user.title")}
      openLabel={t("users.createTitle")}
      open={open}
      onOpenChange={onOpenChange}
      initial={initialUser}
      fields={(v, set) => (
        <>
          <Field id="user-name" label={t("common.name")} help={t("create.user.nameHelp")}>
            {(a11y) => (
              <Input
                id="user-name"
                autoComplete="off"
                value={v.name}
                onChange={(e) => set({ name: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <Field
            id="user-password"
            label={t("accounts.newPassword")}
            help={
              policy
                ? t("accounts.passwordRule", {
                    length: policy.min_length,
                    classes: policy.min_classes,
                  })
                : t("accounts.passwordHint")
            }
          >
            {(a11y) => (
              <div className="flex items-center gap-1">
                <Input
                  id="user-password"
                  type={v.show ? "text" : "password"}
                  autoComplete="new-password"
                  spellCheck={false}
                  className={v.show ? "font-mono" : undefined}
                  value={v.password}
                  onChange={(e) => set({ password: e.target.value })}
                  {...a11y}
                />
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t(v.show ? "create.user.hide" : "create.user.show")}
                  aria-pressed={v.show}
                  onClick={() => set({ show: !v.show })}
                >
                  {v.show ? <EyeOff /> : <Eye />}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t("create.user.generate")}
                  title={t("create.user.generate")}
                  onClick={() => {
                    const password = generatePassword();
                    // 만든 것은 보이게(옮겨 적을 수 있게) — 확인 칸도 같이
                    set({ password, confirm: password, show: true });
                    toast(t("create.user.generated"));
                  }}
                >
                  <Wand2 />
                </Button>
              </div>
            )}
          </Field>
          <Field id="user-confirm" label={t("accounts.confirmPassword")}>
            {(a11y) => (
              <Input
                id="user-confirm"
                type={v.show ? "text" : "password"}
                autoComplete="new-password"
                spellCheck={false}
                className={v.show ? "font-mono" : undefined}
                value={v.confirm}
                onChange={(e) => set({ confirm: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        </>
      )}
      chips={(v, set) => [
        {
          id: "must-change",
          label: t("create.user.mustChange"),
          value: v.mustChange ? t("create.user.mustChangeOn") : t("create.user.mustChangeOff"),
          field: (
            <div className="flex items-center gap-2">
              <Checkbox
                id="user-must-change"
                checked={v.mustChange}
                onCheckedChange={(c) => set({ mustChange: c === true })}
              />
              <Label htmlFor="user-must-change">{t("create.user.mustChangeCheck")}</Label>
            </div>
          ),
        },
        {
          id: "role",
          label: t("users.role"),
          value: t(`roles.${v.role}`),
          why: v.roleSet ? undefined : t("create.user.roleWhy"),
          field: (
            <Field id="user-role" label={t("users.role")} help={t("users.roleHint")}>
              {(a11y) => (
                <NativeSelect
                  id="user-role"
                  className="w-full"
                  value={v.role}
                  onChange={(e) => set({ role: e.target.value as Role, roleSet: true })}
                  {...a11y}
                >
                  {ROLES.map((role) => (
                    <NativeSelectOption key={role} value={role}>
                      {t(`roles.${role}`)}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          ),
        },
        ...(spaces.length > 0
          ? [
              {
                id: "space",
                label: t("create.user.space"),
                value: v.space
                  ? `${spacePath(v.space)} · ${t(`create.user.spaceRole.${v.spaceRole}`)}`
                  : t("create.user.noSpace"),
                why: v.space ? undefined : t("create.user.spaceWhy"),
                field: (
                  <>
                    <Field id="user-space" label={t("create.user.space")}>
                      {(a11y) => (
                        <NativeSelect
                          id="user-space"
                          className="w-full"
                          value={v.space}
                          onChange={(e) => set({ space: e.target.value })}
                          {...a11y}
                        >
                          <NativeSelectOption value="">
                            {t("create.user.noSpace")}
                          </NativeSelectOption>
                          {spaces.map((s) => (
                            <NativeSelectOption key={s.id} value={s.id}>
                              {s.path}
                            </NativeSelectOption>
                          ))}
                        </NativeSelect>
                      )}
                    </Field>
                    {v.space && (
                      <Field id="user-space-role" label={t("create.user.spaceRoleLabel")}>
                        {(a11y) => (
                          <NativeSelect
                            id="user-space-role"
                            className="w-full"
                            value={v.spaceRole}
                            onChange={(e) => set({ spaceRole: e.target.value as SpaceRole })}
                            {...a11y}
                          >
                            {SPACE_ROLES.map((r) => (
                              <NativeSelectOption key={r} value={r}>
                                {t(`create.user.spaceRole.${r}`)}
                              </NativeSelectOption>
                            ))}
                          </NativeSelect>
                        )}
                      </Field>
                    )}
                  </>
                ),
              },
            ]
          : []),
      ]}
      problem={(v) => {
        const key = userProblem(v, policy);
        return key && t(key);
      }}
      onCreate={async (v) => {
        const user = await call(api.POST("/users", { body: userRequest(v) }));
        let said = t("create.user.created", { name: v.name });
        if (v.space) {
          try {
            await call(
              api.POST("/grants", {
                body: {
                  principal: { type: "user", id: user.id },
                  role: { type: "builtin", role: v.spaceRole },
                  target: { type: "folder", id: v.space },
                  propagate: true,
                },
              }),
            );
            said = t("create.user.createdIn", { name: v.name, path: spacePath(v.space) });
          } catch (err) {
            // 사용자는 만들어졌다 — 공간에 넣지 못한 까닭만 알린다(다시 넣기는 공간의 구성원 탭).
            const e = grantError(t, err);
            toast.error(t("create.user.spaceFailed", { name: v.name, path: spacePath(v.space) }), {
              description: e instanceof Error ? e.message : String(e),
              duration: Infinity,
            });
          }
        }
        toast.success(said, {
          action: {
            label: t("create.user.addToGroup"),
            onClick: () => {
              const draft = putDraft("group", { members: [user.id] });
              void navigate(`/settings/groups?create=1${draft ? `&draft=${draft}` : ""}`);
            },
          },
        });
        await onDone();
        return said;
      }}
    />
  );
}
