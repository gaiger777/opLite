// 영역의 SCIM 프로비저닝(계획 193): IdP에 넣을 주소와 토큰, 마지막 요청, 프로비저닝된 사용자와 그룹. 첫 토큰을 만들면 켜지고 마지막 토큰을
// 지우면 꺼진다. 처음 열 때 받는다(`accounts/create/load`).
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { type ReactNode, type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CopyButton } from "@/components/CopyButton";
import { focusBack } from "@/components/focusBack";
import { useRows } from "@/components/Pager";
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
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";
import { stateHint } from "@/stateHints/stateHint";

/** 서버의 `MAX_SCIM_TOKENS` */
const MAX_TOKENS = 2;

const stamp = (secs: number) => <Stamp time={new Date(secs * 1000)} />;

export function ScimDialog({
  realm,
  returnFocus,
  onClose,
  onChanged,
}: {
  realm: string;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onChanged(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const key = ["realm-scim", realm];
  const path = { params: { path: { key: realm } } };
  const scim = useQuery({
    queryKey: key,
    queryFn: () => call(api.GET("/realms/{key}/scim", path)),
  });
  const groups = useRows("scim-groups", scim.data?.groups ?? []);
  const [secret, setSecret] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState<string | null>(null);
  const view = scim.data;
  const reload = async () => {
    await Promise.all([queryClient.invalidateQueries({ queryKey: key }), onChanged()]);
  };

  async function create() {
    setBusy(true);
    setError(null);
    try {
      const made = await call(api.POST("/realms/{key}/scim-tokens", { ...path, body: {} }));
      setSecret(made.secret);
      await reload();
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent size="lg" onCloseAutoFocus={(e) => focusBack(e, returnFocus)}>
        <DialogHeader>
          <DialogTitle>{t("create.scim.title", { name: realm })}</DialogTitle>
          <DialogDescription>{t("create.scim.description")}</DialogDescription>
        </DialogHeader>
        {(error ?? scim.error) && (
          <p role="alert" className="text-sm text-destructive">
            {error ?? errorMessage(t, scim.error)}
          </p>
        )}
        {view && (
          <div className="flex min-w-0 flex-col gap-4">
            <dl className="grid grid-cols-[auto_1fr] items-center gap-x-4 gap-y-2 text-sm">
              <Row label={t("common.state")}>
                <StatusChip
                  tone={view.enabled ? "success" : "neutral"}
                  hint={!view.enabled && stateHint("rule.scimOff")}
                >
                  {t(view.enabled ? "create.scim.on" : "create.scim.off")}
                </StatusChip>
              </Row>
              <Row label={t("create.scim.url")}>
                <Copyable
                  value={`${window.location.origin}${view.path}`}
                  label={t("create.scim.url")}
                  copy={t("create.scim.copyUrl")}
                />
              </Row>
              <Row label={t("create.scim.lastRequest")}>
                {view.last_request_at === null
                  ? t("create.scim.noRequest")
                  : stamp(view.last_request_at)}
              </Row>
              <Row label={t("create.scim.users")}>
                {t("create.scim.userCount", {
                  count: view.users,
                  disabled: view.disabled_users,
                })}
              </Row>
            </dl>
            {view.unprovisioned_users > 0 && (
              <p className="text-sm">
                {t(view.enabled ? "create.scim.blocked" : "create.scim.willBlock", {
                  count: view.unprovisioned_users,
                })}{" "}
                <span className="break-all text-muted-foreground">
                  {view.unprovisioned.join(", ")}
                </span>
              </p>
            )}
            <section className="flex min-w-0 flex-col gap-2">
              <div className="flex items-center justify-between gap-2">
                <h3 className="text-sm font-medium">{t("create.scim.tokens")}</h3>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy || view.tokens.length >= MAX_TOKENS}
                  onClick={() => void create()}
                >
                  <Plus />
                  {t("create.scim.createToken")}
                </Button>
              </div>
              <p className="text-xs text-muted-foreground">
                {t(view.enabled ? "create.scim.rotateHint" : "create.scim.enableHint")}
              </p>
              {secret && (
                <div className="flex flex-col gap-1">
                  <Copyable
                    value={secret}
                    label={t("tokens.secret")}
                    copy={t("tokens.copySecret")}
                  />
                  <p className="text-xs text-muted-foreground">{t("tokens.secretDescription")}</p>
                </div>
              )}
              {view.tokens.map((token) => (
                <div key={token.id} className="flex items-center justify-between gap-2 text-sm">
                  <span>
                    {t("tokens.created")} {stamp(token.created_at)} · {t("tokens.expires")}{" "}
                    {stamp(token.expires_at)}
                  </span>
                  <Button size="sm" variant="ghost" onClick={() => setDeleting(token.id)}>
                    {t("common.delete")}
                  </Button>
                </div>
              ))}
            </section>
            {view.groups.length > 0 && (
              <Table aria-label={t("create.scim.groups")}>
                <TableHeader>
                  <TableRow>
                    <TableHead>{t("create.scim.group")}</TableHead>
                    <TableHead>{t("create.scim.members")}</TableHead>
                    <TableHead>{t("users.role")}</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {groups.rows.map((g) => (
                    <TableRow key={g.id}>
                      <TableCell className="break-all whitespace-normal">
                        {g.display_name}
                      </TableCell>
                      <TableCell>{g.members}</TableCell>
                      <TableCell>
                        {g.role ? t(`roles.${g.role}`) : t("create.scim.unmapped")}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            )}
            {groups.pager}
          </div>
        )}
        <DialogFooter>
          <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
            {t("common.done")}
          </Button>
        </DialogFooter>
        <ConfirmDialog
          open={deleting !== null}
          onOpenChange={(open) => !open && setDeleting(null)}
          title={t("create.scim.deleteTitle")}
          description={t(
            view?.tokens.length === 1
              ? "create.scim.deleteLastDescription"
              : "create.scim.deleteDescription",
          )}
          confirmLabel={t("common.delete")}
          onConfirm={async () => {
            await call(
              api.DELETE("/realms/{key}/scim-tokens/{id}", {
                params: { path: { key: realm, id: deleting! } },
              }),
            );
            toast.success(t("create.scim.deleted"));
            await reload();
          }}
        />
      </DialogContent>
    </Dialog>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0">{children}</dd>
    </>
  );
}

function Copyable({ value, label, copy }: { value: string; label: string; copy: string }) {
  return (
    <div className="flex items-center gap-2">
      <Input
        readOnly
        aria-label={label}
        className="font-mono text-xs"
        value={value}
        onFocus={(e) => e.target.select()}
      />
      <CopyButton text={value} label={copy} />
    </div>
  );
}
