import { useQuery, useQueryClient } from "@tanstack/react-query";
import { KeyRound, Plus } from "lucide-react";
import { lazy, Suspense, useMemo, useRef, useState, type RefObject } from "react";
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
import { focusBack } from "@/components/focusBack";
import { PageHeader } from "@/components/PageHeader";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { RowActions } from "@/components/RowActions";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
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
import { useCreateParam } from "@/lib/createParam";
import { uuidTime } from "@/lib/format";

// 만들기 빠른 카드(만들기 개편 CX-5) — 작성기 조각과 문구는 처음 펼칠 때 받는다.
const QuickToken = lazy(() => import("@/accounts/create/load").then((m) => m.quickToken()));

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
  // 빠른 카드: 한 번 펼치면 남겨 둔다(접어도 값이 남게)
  const [creating, setCreating] = useState(false);
  const [card, setCard] = useState(false);
  const create = () => {
    setCard(true);
    setCreating(true);
  };
  useCreateParam(create, true);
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
      // 기한 없는 토큰은 경고 칩(계획 122 — 새로 만들 때는 정책이 막는다), 자동 교체 토큰·폐기·교체됨은 표시
      cell: (token) => (
        <span className="inline-flex flex-wrap items-center gap-1.5">
          {token.expires_at === undefined ? (
            <StatusChip tone="warning" title={t("tokens.neverHint")}>
              {t("tokens.neverChip")}
            </StatusChip>
          ) : (
            <Stamp time={new Date(token.expires_at * 1000)} />
          )}
          {token.rotation?.revoked_at ? (
            <StatusChip tone="danger">{t("tokens.revoked")}</StatusChip>
          ) : token.rotation?.rotated_to ? (
            <StatusChip tone="neutral">{t("tokens.rotated")}</StatusChip>
          ) : (
            token.rotation && (
              <StatusChip tone="info" title={t("tokens.rotatingHint")}>
                {t("tokens.rotating")}
              </StatusChip>
            )
          )}
        </span>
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
          // 목록이 비었으면 만들기 단추는 빈 화면 가운데 하나만 둔다
          !tokens.isPending &&
          !(tokens.isSuccess && tokens.data.length === 0) && (
            <Button ref={opener} aria-expanded={creating} onClick={create}>
              <Plus />
              {t("tokens.createTitle")}
            </Button>
          )
        }
      />
      {card && (
        <Suspense fallback={null}>
          <QuickToken
            open={creating}
            onOpenChange={(o) => {
              setCreating(o);
              if (!o) {
                setTimeout(() => opener.current?.focus());
              }
            }}
            taken={(tokens.data ?? []).filter((x) => x.user === me.user).map((x) => x.name)}
            onCreated={(token) => {
              setCreated(token);
              void changed();
            }}
          />
        </Suspense>
      )}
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
              <Button ref={opener} onClick={create}>
                <Plus />
                {t("tokens.createTitle")}
              </Button>
            }
          />
        }
      />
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
