import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Plus, UserRound } from "lucide-react";
import { lazy, Suspense, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { toast } from "sonner";

import { passwordErrors, usePasswordPolicy } from "@/accounts/password";
import { PasswordFields } from "@/accounts/PasswordFields";
import { ApiError, api, call } from "@/api/client";
import type { components } from "@/api/schema";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { Field, type FieldA11y } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { PageHeader } from "@/components/PageHeader";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { RowActions } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam } from "@/lib/createParam";
import { stateHint } from "@/stateHints/stateHint";

// 만들기 빠른 카드(만들기 개편 CX-5) — 작성기 조각과 문구는 처음 펼칠 때 받는다.
const QuickUser = lazy(() => import("@/accounts/create/load").then((m) => m.quickUser()));

type User = components["schemas"]["UserView"];
type Role = components["schemas"]["Role"];

// `none`(계획 62): 전역 역할 없이 폴더·객체 grant로만 권한을 받는다.
const ROLES: readonly Role[] = ["admin", "operator", "auditor", "viewer", "none"];

/**
 * 사용자 목록. 감시할 수 없으므로 화면을 열 때와 바꾼 뒤에 다시 읽는다. 관리자가 아니면 읽을 수 없으므로
 * `enabled`를 내린다.
 */
export function useUsers(enabled = true) {
  return useQuery({
    queryKey: ["users"],
    queryFn: () => call(api.GET("/users")),
    select: (list) => list.items,
    enabled,
  });
}

type Dialog = { kind: "role" | "password" | "delete" | "reset2fa"; user: User };

export function UsersPage() {
  const { t } = useTranslation();
  const me = usePrincipal();
  const perms = usePermissions();
  const admin = perms.can("write", "user");
  const users = useUsers(admin);
  const queryClient = useQueryClient();
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const close = () => setDialog(null);
  // 메뉴에서 연 대화상자를 닫으면 메뉴 항목이 사라지므로, 메뉴를 연 버튼으로 포커스를 돌린다.
  const trigger = useRef<HTMLElement | null>(null);
  const navigate = useNavigate();
  const state = useTableState("users");
  const changed = () => queryClient.invalidateQueries({ queryKey: ["users"] });
  // 빠른 카드: 한 번 펼치면 남겨 둔다(접어도 값이 남게)
  const [creating, setCreating] = useState(false);
  const [card, setCard] = useState(false);
  const opener = useRef<HTMLButtonElement>(null);
  const create = () => {
    setCard(true);
    setCreating(true);
  };
  useCreateParam(create, admin);

  // 메뉴에 없지만 주소로 직접 들어올 수 있다. 관리자가 아니면 읽지 않고 안내한다.
  if (!admin) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader nav="/settings/users" help="users" intro={t("help.users.intro")} />
        <p className="text-sm text-muted-foreground">{t("users.adminOnly")}</p>
      </div>
    );
  }

  // 자기 비밀번호는 현재 비밀번호가 필요하므로 계정 메뉴에서 바꾼다. 자기 자신은 지울 수 없다.
  // 자기 역할도 바꾸지 않는다(낮추면 이 화면의 권한이 옛 역할로 남는다).
  const columns: Column<User>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (user) => user.name,
      className: "font-medium",
      cell: (user) => (
        <>
          {user.name}
          {user.id === me.user && (
            <span className="ml-2 text-xs font-normal text-muted-foreground">{t("users.you")}</span>
          )}
          {/* 계획 127: 연속 실패로 잠김, 다음 로그인에 비밀번호 바꾸기 */}
          {user.locked && (
            <StatusChip tone="danger" className="ml-2" hint={stateHint("users.locked")}>
              {t("users.locked")}
            </StatusChip>
          )}
          {/* 계획 193: IdP가 SCIM으로 끔 */}
          {user.disabled && (
            <StatusChip tone="neutral" className="ml-2" hint={stateHint("users.disabled")}>
              {t("users.disabled")}
            </StatusChip>
          )}
          {user.password_change_required && (
            <StatusChip tone="warning" className="ml-2" hint={stateHint("users.mustChange")}>
              {t("users.mustChange")}
            </StatusChip>
          )}
        </>
      ),
    },
    {
      id: "role",
      header: t("users.role"),
      value: (user) => ROLES.indexOf(user.role),
      cell: (user) => t(`roles.${user.role}`),
    },
    {
      id: "realm",
      header: t("users.realm"),
      value: (user) => user.realm ?? "local",
      cell: (user) => user.realm ?? "local",
    },
    {
      id: "twoFactor",
      header: t("users.twoFactor"),
      value: (user) => (user.two_factor ? 0 : 1),
      cell: (user) =>
        user.two_factor ? (
          <StatusChip tone="success">{t("users.twoFactorOn")}</StatusChip>
        ) : (
          <StatusChip tone="neutral" hint={stateHint("users.twoFactorOff")}>
            {t("users.twoFactorOff")}
          </StatusChip>
        ),
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (user) => {
        const self = user.id === me.user;
        const why = (key: string) => (self ? t(key) : null);
        return (
          <RowActions
            name={user.name}
            // 주 동작: 이 사용자에게 건 권한(설정 › 권한을 이 이름으로 찾은 것)
            primary={{
              id: "grants",
              label: t("users.viewGrants"),
              onSelect: () =>
                void navigate(`/settings/permissions?q=${encodeURIComponent(user.name)}`),
            }}
            items={[
              // 잠긴 계정 풀기(계획 127)
              user.locked && {
                id: "unlock",
                label: t("users.unlock"),
                onSelect: () =>
                  void call(
                    api.POST("/users/{key}/unlock", { params: { path: { key: user.id } } }),
                  ).then(
                    () => {
                      toast.success(t("users.unlocked", { name: user.name }));
                      return changed();
                    },
                    (err: unknown) => toast.error(errorMessage(t, err)),
                  ),
              },
              {
                id: "role",
                label: t("users.changeRole"),
                reason: why("users.reason.selfRole"),
                onSelect: (el) => {
                  trigger.current = el;
                  setDialog({ kind: "role", user });
                },
              },
              // 외부 사용자의 비밀번호는 영역의 디렉터리가 맡는다.
              !user.realm && {
                id: "password",
                label: t("users.resetPassword"),
                reason: why("users.reason.selfPassword"),
                onSelect: (el) => {
                  trigger.current = el;
                  setDialog({ kind: "password", user });
                },
              },
              // 자기 2FA는 설정 › 2단계 인증에서 바꾼다(서버도 409 cannot_reset_self).
              user.two_factor &&
                !self && {
                  id: "reset2fa",
                  label: t("users.reset2fa"),
                  onSelect: (el) => {
                    trigger.current = el;
                    setDialog({ kind: "reset2fa", user });
                  },
                },
              {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                reason: why("users.reason.selfDelete"),
                onSelect: (el) => {
                  trigger.current = el;
                  setDialog({ kind: "delete", user });
                },
              },
            ]}
          />
        );
      },
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="users-title"
        nav="/settings/users"
        help="users"
        intro={t("help.users.intro")}
        actions={
          <Button ref={opener} aria-expanded={creating} onClick={create}>
            <Plus />
            {t("users.createTitle")}
          </Button>
        }
      />
      {card && (
        <Suspense fallback={null}>
          <QuickUser
            open={creating}
            onOpenChange={(o) => {
              setCreating(o);
              if (!o) {
                setTimeout(() => opener.current?.focus());
              }
            }}
            onDone={changed}
          />
        </Suspense>
      )}
      <DataTable
        id="users"
        labelledBy="users-title"
        rows={users.data ?? []}
        columns={columns}
        rowId={(user) => user.id}
        rowName={(user) => user.name}
        query={users}
        state={state}
        search={(user) => `${user.name} ${user.realm ?? "local"}`}
        pageSize="fit"
        empty={t("users.empty")}
        emptyState={
          <EmptyState
            icon={UserRound}
            title={t("users.empty")}
            description={t("help.users.empty")}
            help="users.page"
          />
        }
      />
      <p className="text-sm text-muted-foreground">{t("users.selfNote")}</p>
      {dialog?.kind === "role" && (
        <RoleDialog user={dialog.user} returnFocus={trigger} onClose={close} onDone={changed} />
      )}
      {dialog?.kind === "password" && (
        <ResetPasswordDialog user={dialog.user} returnFocus={trigger} onClose={close} />
      )}
      <ConfirmDialog
        open={dialog?.kind === "reset2fa"}
        onOpenChange={(open) => !open && close()}
        title={t("users.reset2faTitle", {
          name: dialog?.kind === "reset2fa" ? dialog.user.name : "",
        })}
        description={t("users.reset2faDescription")}
        confirmLabel={t("users.reset2fa")}
        returnFocus={trigger}
        onConfirm={async () => {
          if (dialog?.kind !== "reset2fa") {
            return;
          }
          const { user } = dialog;
          await call(api.DELETE("/users/{key}/two-factor", { params: { path: { key: user.id } } }));
          toast.success(t("users.reset2faDone", { name: user.name }));
          await changed();
        }}
      />
      <ConfirmDialog
        open={dialog?.kind === "delete"}
        onOpenChange={(open) => !open && close()}
        title={t("users.deleteTitle", { name: dialog?.kind === "delete" ? dialog.user.name : "" })}
        description={t("users.deleteDescription")}
        confirmLabel={t("common.delete")}
        returnFocus={trigger}
        onConfirm={async () => {
          if (dialog?.kind !== "delete") {
            return;
          }
          const { user } = dialog;
          await call(api.DELETE("/users/{key}", { params: { path: { key: user.id } } }));
          toast.success(t("users.deleted", { name: user.name }));
          await changed();
        }}
      />
    </div>
  );
}

function RoleSelect({
  value,
  onChange,
  a11y,
}: {
  value: Role;
  onChange(role: Role): void;
  a11y: FieldA11y;
}) {
  const { t } = useTranslation();
  return (
    <NativeSelect
      id="user-role"
      className="w-full"
      value={value}
      onChange={(e) => onChange(e.target.value as Role)}
      {...a11y}
    >
      {ROLES.map((role) => (
        <NativeSelectOption key={role} value={role}>
          {t(`roles.${role}`)}
        </NativeSelectOption>
      ))}
    </NativeSelect>
  );
}

function RoleDialog({
  user,
  returnFocus,
  onClose,
  onDone,
}: {
  user: User;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onDone(): Promise<void>;
}) {
  const { t } = useTranslation();
  const [role, setRole] = useState<Role>(user.role);

  async function submit() {
    await call(api.PUT("/users/{key}", { params: { path: { key: user.id } }, body: { role } }));
    toast.success(t("users.roleChanged", { name: user.name, role: t(`roles.${role}`) }));
    await onDone();
  }

  return (
    <FormDialog
      title={t("users.roleTitle", { name: user.name })}
      submitLabel={t("common.save")}
      submitDisabled={role === user.role}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field id="user-role" label={t("users.role")} help={t("users.roleHint")}>
        {(a11y) => <RoleSelect value={role} onChange={setRole} a11y={a11y} />}
      </Field>
    </FormDialog>
  );
}

function ResetPasswordDialog({
  user,
  returnFocus,
  onClose,
}: {
  user: User;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [errors, setErrors] = useState<Record<string, string>>({});
  // 다음 로그인에 바꾸게 하기(계획 127 — 서버 기본도 켬): 관리자가 아는 비밀번호를 그대로 쓰지 않게.
  const [mustChange, setMustChange] = useState(true);
  const policy = usePasswordPolicy();

  async function submit() {
    const found = passwordErrors(password, confirm, policy);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    try {
      await call(
        api.PUT("/users/{key}", {
          params: { path: { key: user.id } },
          // 끌 때만 보낸다(옛 서버는 이 칸을 모른다)
          body: { password, ...(!mustChange && { must_change_password: false }) },
        }),
      );
    } catch (err) {
      if (
        err instanceof ApiError &&
        (err.code === "weak_password" || err.code === "password_reused")
      ) {
        setErrors({
          password:
            err.code === "weak_password" ? "accounts.errors.weak" : "accounts.errors.reused",
        });
        return false;
      }
      throw err;
    }
    toast.success(t("users.passwordReset", { name: user.name }));
  }

  return (
    <FormDialog
      title={t("users.passwordTitle", { name: user.name })}
      description={t("users.passwordDescription")}
      submitLabel={t("common.save")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <PasswordFields
        id="reset"
        password={password}
        confirm={confirm}
        errors={errors}
        onPassword={setPassword}
        onConfirm={setConfirm}
        policy={policy}
      />
      <div className="flex items-center gap-2">
        <Checkbox
          id="reset-must-change"
          checked={mustChange}
          onCheckedChange={(c) => setMustChange(c === true)}
        />
        <Label htmlFor="reset-must-change">{t("users.mustChangeCheck")}</Label>
      </div>
    </FormDialog>
  );
}
