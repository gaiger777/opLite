import { useQuery, useQueryClient } from "@tanstack/react-query";
import { KeyRound, Plus } from "lucide-react";
import { useMemo, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useUsers } from "@/accounts/UsersPage";
import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { CopyButton } from "@/components/CopyButton";
import { Field } from "@/components/Field";
import { focusBack } from "@/components/focusBack";
import { FormDialog } from "@/components/FormDialog";
import { PageHeader } from "@/components/PageHeader";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { RowActions } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { uuidTime } from "@/lib/format";
import { validName } from "@/vms/form";

type Token = components["schemas"]["TokenView"];
type CreatedToken = components["schemas"]["CreatedToken"];

/**
 * API 토큰. 누구나 자기 토큰을 만들고 지운다(토큰의 권한은 주인의 역할을 따른다). 관리자는 모든 토큰을
 * 보고 지울 수 있다. 감시할 수 없으므로 화면을 열 때와 바꾼 뒤에 다시 읽는다.
 */
export function TokensPage() {
  const { t } = useTranslation();
  const me = usePrincipal();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const tokens = useQuery({
    queryKey: ["tokens"],
    queryFn: () => call(api.GET("/tokens")),
    select: (list) => list.items,
  });
  // 남의 토큰을 다루는 것은 관리자뿐이다(서버의 may_manage와 같은 규칙).
  const admin = perms.can("write", "api-token");
  const users = useUsers(admin);
  const [creating, setCreating] = useState(false);
  const [created, setCreated] = useState<CreatedToken | null>(null);
  const [deleting, setDeleting] = useState<Token | null>(null);
  // 만들기·비밀값 대화상자를 닫으면 "만들기" 버튼으로 돌아간다.
  const opener = useRef<HTMLButtonElement>(null);
  const changed = () => queryClient.invalidateQueries({ queryKey: ["tokens"] });
  const state = useTableState("tokens");
  const userName = useMemo(() => new Map(users.data?.map((u) => [u.id, u.name])), [users.data]);
  const owner = (token: Token) =>
    token.user === me.user ? me.name : (userName.get(token.user) ?? token.user.slice(-8));

  const columns: Column<Token>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (token) => token.name,
      className: "font-medium",
      cell: (token) => token.name,
    },
    ...(admin
      ? [
          {
            id: "owner",
            header: t("tokens.owner"),
            value: (token: Token) => owner(token),
            cell: (token: Token) => owner(token),
          } satisfies Column<Token>,
        ]
      : []),
    {
      id: "created",
      header: t("tokens.created"),
      // 만든 시각은 id(UUIDv7)에 있다 — 정확한 시각(해까지)
      value: (token) => uuidTime(token.id).getTime(),
      cell: (token) => <Stamp time={uuidTime(token.id)} />,
    },
    {
      id: "expires",
      header: t("tokens.expires"),
      // 만료 없음은 맨 뒤
      value: (token) => token.expires_at ?? Number.MAX_SAFE_INTEGER,
      cell: (token) =>
        token.expires_at === undefined ? (
          <span className="text-muted-foreground">{t("tokens.never")}</span>
        ) : (
          <Stamp time={new Date(token.expires_at * 1000)} />
        ),
    },
    {
      id: "lastUsed",
      header: t("tokens.lastUsed"),
      value: (token) => token.last_used_at ?? 0,
      cell: (token) =>
        token.last_used_at === undefined ? (
          <span className="text-muted-foreground">{t("tokens.unused")}</span>
        ) : (
          <Stamp time={new Date(token.last_used_at * 1000)} />
        ),
    },
    {
      id: "fence",
      header: t("tokens.fence"),
      value: (token) => fenceText(token),
      // 울타리(계획 88): 이 레이블이 있는 객체에만 쓴다
      cell: (token) => (
        <span className="font-mono text-xs" title={t("tokens.fenceHint")}>
          {fenceText(token)}
        </span>
      ),
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (token) => (
        <RowActions
          name={token.name}
          items={[
            {
              id: "delete",
              label: t("common.delete"),
              destructive: true,
              onSelect: () => setDeleting(token),
            },
          ]}
        />
      ),
    },
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="tokens-title"
        nav="/settings/tokens"
        help="tokens"
        intro={t("help.tokens.intro")}
        actions={
          <Button ref={opener} onClick={() => setCreating(true)}>
            <Plus />
            {t("tokens.createTitle")}
          </Button>
        }
      />
      <DataTable
        id="tokens"
        labelledBy="tokens-title"
        rows={tokens.data ?? []}
        columns={columns}
        rowId={(token) => token.id}
        rowName={(token) => token.name}
        query={tokens}
        state={state}
        search={(token) => `${token.name} ${admin ? owner(token) : ""}`}
        pageSize="fit"
        defaultSort={{ id: "created", desc: true }}
        empty={t("tokens.empty")}
        emptyState={
          <EmptyState
            icon={KeyRound}
            title={t("tokens.empty")}
            description={t("help.tokens.empty")}
            help="tokens.page"
            action={
              <Button onClick={() => setCreating(true)}>
                <Plus />
                {t("tokens.createTitle")}
              </Button>
            }
          />
        }
      />
      {creating && (
        <CreateTokenDialog
          returnFocus={opener}
          onClose={() => setCreating(false)}
          onCreated={(token) => {
            setCreated(token);
            void changed();
          }}
        />
      )}
      {created && (
        <SecretDialog created={created} returnFocus={opener} onClose={() => setCreated(null)} />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        title={t("tokens.deleteTitle", { name: deleting?.name })}
        description={t("tokens.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const token = deleting!;
          await call(api.DELETE("/tokens/{key}", { params: { path: { key: token.id } } }));
          toast.success(t("tokens.deleted", { name: token.name }));
          await changed();
        }}
      />
    </div>
  );
}

/** 토큰 울타리 레이블(`k=v`, 쉼표로), 없으면 빈 글 */
export function fenceText(token: Token): string {
  return Object.entries(token.scope?.fence ?? {})
    .map(([k, v]) => `${k}=${v}`)
    .join(", ");
}

function CreateTokenDialog({
  returnFocus,
  onClose,
  onCreated,
}: {
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onCreated(token: CreatedToken): void;
}) {
  const { t } = useTranslation();
  const [name, setName] = useState("");
  const [error, setError] = useState<string | undefined>();

  async function submit() {
    const invalid = validName(name) ? undefined : "forms.name";
    setError(invalid);
    if (invalid) {
      return false;
    }
    onCreated(await call(api.POST("/tokens", { body: { name } })));
  }

  return (
    <FormDialog
      title={t("tokens.createTitle")}
      description={t("tokens.createDescription")}
      submitLabel={t("common.create")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field id="token-name" label={t("common.name")} error={error} help={t("help.tokens.name")}>
        {(a11y) => (
          <Input
            id="token-name"
            autoComplete="off"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </FormDialog>
  );
}

/** 만든 토큰의 비밀값. 서버는 다시 보여 주지 않으므로 "완료"로만 닫는다. */
function SecretDialog({
  created,
  returnFocus,
  onClose,
}: {
  created: CreatedToken;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        showCloseButton={false}
        onEscapeKeyDown={(e) => e.preventDefault()}
        onInteractOutside={(e) => e.preventDefault()}
        onCloseAutoFocus={(e) => focusBack(e, returnFocus)}
      >
        <DialogHeader>
          <DialogTitle>{t("tokens.secretTitle", { name: created.token.name })}</DialogTitle>
          <DialogDescription>{t("tokens.secretDescription")}</DialogDescription>
        </DialogHeader>
        <div className="flex items-center gap-2">
          <Input
            readOnly
            aria-label={t("tokens.secret")}
            className="font-mono text-xs"
            value={created.secret}
            onFocus={(e) => e.target.select()}
          />
          <CopyButton text={created.secret} label={t("tokens.copySecret")} />
        </div>
        <p className="text-xs text-muted-foreground">
          {t("tokens.usage")} <code>Authorization: Bearer …</code>
        </p>
        <DialogFooter>
          <Button onClick={onClose}>{t("common.done")}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
