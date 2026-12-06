// 사용자 만들기 빠른 카드(만들기 개편 CX-5, 설계 §10 줄 14): 이름·비밀번호(만들기·보이기)·확인, 역할은 "자동" 칩(기본 보기만).
// 요청은 지금 대화상자 그대로(`POST /users {name, role, password}`). 만든 뒤 토스트의 "그룹에 넣기"는 그 사용자를 구성원으로 담은
// 새 그룹 카드로 이어 간다(초안 — `composer/draft.ts`).
import { Eye, EyeOff, Wand2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { toast } from "sonner";

import { passwordErrors } from "@/accounts/password";
import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { putDraft } from "@/composer/draft";
import { QuickCreate } from "@/composer/QuickCreate";
import { validName } from "@/vms/form";

type Role = components["schemas"]["Role"];

const ROLES: readonly Role[] = ["admin", "operator", "viewer", "none"];

export interface UserValues {
  name: string;
  role: Role;
  /** 사람이 역할을 골랐는지(아니면 "자동" 칩) */
  roleSet: boolean;
  password: string;
  confirm: string;
  /** 비밀번호를 글자로 보이기 */
  show: boolean;
}

export const initialUser = (): UserValues => ({
  name: "",
  role: "viewer",
  roleSet: false,
  password: "",
  confirm: "",
  show: false,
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
});

/** 만들 수 없는 까닭(번역 키) */
export function userProblem(v: UserValues): string | null {
  if (!validName(v.name)) {
    return "forms.name";
  }
  const errors = passwordErrors(v.password, v.confirm);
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
            help={t("accounts.passwordHint")}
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
      ]}
      problem={(v) => {
        const key = userProblem(v);
        return key && t(key);
      }}
      onCreate={async (v) => {
        const user = await call(api.POST("/users", { body: userRequest(v) }));
        const said = t("create.user.created", { name: v.name });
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
