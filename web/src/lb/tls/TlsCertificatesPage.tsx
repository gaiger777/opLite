// 네트워크 › TLS 인증서(계획 178-3): 부하 분산기에 붙일 인증서를 올리고 바꾸고 지운다. 네트워크 폴더의 객체라 부하 분산기를
// 다루는 사람이 여기서 다룬다(저절로 받는 ACME 인증서는 설정 › 인증서). 개인 키는 다시 보이지 않는다.
import { useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { TEXTAREA } from "@/certs/create/common";
import { daysLeft, expiryTone } from "@/certs/api";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CreateSheet } from "@/components/CreateSheet";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { FolderSelect, useNewFolder } from "@/folders/FolderSelect";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { certKey, type LoadBalancer, useLoadBalancers } from "@/lb/lb";
import { refreshTlsCertificates, type TlsCertificate, useTlsCertificates } from "@/lb/tls/api";
import { formatDate } from "@/lib/format";
import { validName } from "@/lib/validName";
import { PermissionsSheet } from "@/permissions/PermissionsSheet";
import { stateHint } from "@/stateHints/stateHint";

/** 이 인증서를 붙인 부하 분산기(볼 수 있는 것만) */
function usersOf(cert: TlsCertificate, lbs: readonly LoadBalancer[]): LoadBalancer[] {
  const key = `uploaded:${cert.id}`;
  return lbs.filter((l) =>
    l.spec.listeners.some((x) => x.tls?.certificates.some((c) => certKey(c) === key)),
  );
}

export function TlsCertificatesPage() {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const certs = useTlsCertificates();
  const lbs = useLoadBalancers(true, false).data ?? [];
  const folderPath = useFolderPaths();
  const state = useTableState("tls-certificates");
  const opener = useOpener();
  const [creating, setCreating] = useState(false);
  const [replacing, setReplacing] = useState<TlsCertificate | null>(null);
  const [sharing, setSharing] = useState<TlsCertificate | null>(null);
  const [deleting, setDeleting] = useState<TlsCertificate | null>(null);
  const items = certs.data ?? [];

  const columns: Column<TlsCertificate>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (c) => c.name,
      className: "font-medium",
      cell: (c) => c.name,
    },
    {
      id: "names",
      header: t("lbTls.names"),
      className: "font-mono text-xs",
      cell: (c) => c.names.join(", ") || "—",
    },
    {
      id: "expires",
      header: t("lbTls.expires"),
      value: (c) => c.not_after,
      cell: (c) => {
        const days = daysLeft(c.not_after);
        return (
          <span className="flex flex-wrap items-center gap-2">
            <StatusChip
              tone={expiryTone(days)}
              hint={
                days < 0
                  ? stateHint("cert.uploadExpired")
                  : expiryTone(days) !== "success" && stateHint("cert.uploadExpiring")
              }
            >
              {days < 0 ? t("lbTls.expired") : t("lbTls.daysLeft", { count: days })}
            </StatusChip>
            <span className="text-xs text-muted-foreground">
              {formatDate(new Date(c.not_after * 1000), i18n.language)}
            </span>
          </span>
        );
      },
    },
    {
      id: "used",
      header: t("lbTls.usedBy"),
      cell: (c) => {
        const used = usersOf(c, lbs);
        return used.length === 0 ? (
          <span className="text-muted-foreground">{t("lbTls.unused")}</span>
        ) : (
          <span className="flex flex-wrap gap-x-2">
            {used.map((l) => (
              <Link
                key={l.id}
                to={`/load-balancers?open=${l.id}`}
                className="underline-offset-4 hover:underline"
              >
                {l.name}
              </Link>
            ))}
          </span>
        );
      },
    },
    {
      id: "folder",
      header: t("folders.folder"),
      priority: 3,
      cell: (c) => (c.spec.folder ? folderPath(c.spec.folder) : "/"),
    },
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (c) => {
        const target = objectTarget("tls-certificate", c);
        const writes = perms.has("network.config", target);
        return (
          <ConfigRowActions
            target={{ kind: "tls-certificate", id: c.id, name: c.name }}
            primary={
              writes && {
                id: "replace",
                label: t("lbTls.replace"),
                onSelect: (el) => opener.from(el, () => setReplacing(c)),
              }
            }
            items={[
              perms.has("permission.modify", target) && {
                id: "permissions",
                label: t("nav.permissions"),
                onSelect: (el) => opener.from(el, () => setSharing(c)),
              },
              writes && {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                onSelect: (el) => opener.from(el, () => setDeleting(c)),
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
        id="tls-certs-title"
        nav="/tls-certificates"
        help="tlsCerts"
        intro={t("lbTls.intro")}
        actions={
          perms.anywhere("network.config") && (
            <Button onClick={() => setCreating(true)}>
              <Plus />
              {t("lbTls.create")}
            </Button>
          )
        }
      />
      <DataTable
        id="tls-certificates"
        labelledBy="tls-certs-title"
        rows={items}
        columns={columns}
        rowId={(c) => c.id}
        rowName={(c) => c.name}
        query={certs}
        state={state}
        search={(c) => `${c.name} ${c.names.join(" ")}`}
        pageSize="fit"
        empty={t("lbTls.empty")}
        emptyState={
          <EmptyState
            diagram="tlsCertificate"
            help="tlsCerts.page"
            title={t("lbTls.empty")}
            description={t("lbTls.emptyHint")}
          />
        }
      />
      {creating && <CertSheet onClose={() => setCreating(false)} />}
      {replacing && (
        <CertSheet
          cert={replacing}
          onClose={() => {
            setReplacing(null);
            opener.back();
          }}
        />
      )}
      {sharing && (
        <PermissionsSheet
          target={objectTarget("tls-certificate", sharing)}
          label={sharing.name}
          onClose={() => {
            setSharing(null);
            opener.back();
          }}
        />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("lbTls.deleteTitle", { name: deleting?.name })}
        description={t("lbTls.deleteHint")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const c = deleting!;
          await call(
            api.DELETE("/tls-certificates/{key}", {
              params: { path: { key: c.id }, header: { "If-Match": c.revision } },
            }),
          );
          await refreshTlsCertificates(queryClient);
          toast.success(t("lbTls.deleted", { name: c.name }));
        }}
      />
    </div>
  );
}

/** 올리기, 또는 `cert`의 사슬과 키를 함께 바꾸기 */
function CertSheet({ cert, onClose }: { cert?: TlsCertificate; onClose(): void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const folder = useNewFolder("network", "network.config");
  const [name, setName] = useState("");
  const [chain, setChain] = useState("");
  const [key, setKey] = useState("");
  const [tried, setTried] = useState(false);
  const errors: Record<string, string | undefined> = {
    name: !cert && !validName(name) ? "forms.name" : undefined,
    chain: /-----BEGIN CERTIFICATE-----/.test(chain) ? undefined : "lbTls.errors.chain",
    key: key.includes("ENCRYPTED")
      ? "lbTls.errors.encrypted"
      : /-----BEGIN [A-Z ]*PRIVATE KEY-----/.test(key)
        ? undefined
        : "lbTls.errors.key",
  };
  const pem = (field: "chain" | "key", value: string, set: (text: string) => void) => (
    <Field
      id={`tls-cert-${field}`}
      label={t(`lbTls.${field}`)}
      help={t(`lbTls.${field}Hint`)}
      error={tried ? errors[field] : undefined}
    >
      {(a11y) => (
        <textarea
          id={`tls-cert-${field}`}
          rows={8}
          spellCheck={false}
          autoComplete="off"
          value={value}
          onChange={(e) => set(e.target.value)}
          className={TEXTAREA}
          {...a11y}
        />
      )}
    </Field>
  );
  return (
    <CreateSheet
      title={cert ? t("lbTls.replaceTitle", { name: cert.name }) : t("lbTls.createTitle")}
      description={cert && t("lbTls.replaceHint")}
      submitLabel={cert ? t("lbTls.replace") : t("lbTls.create")}
      onClose={onClose}
      onSubmit={async () => {
        setTried(true);
        if (Object.values(errors).some(Boolean)) {
          return false;
        }
        const pair = { chain_pem: chain, key_pem: key };
        if (cert) {
          await call(
            api.PATCH("/tls-certificates/{key}", {
              params: { path: { key: cert.id }, header: { "If-Match": cert.revision } },
              body: pair,
            }),
          );
        } else {
          const spec = { ...pair, ...(folder.value && { folder: folder.value }) };
          await call(api.POST("/tls-certificates", { body: { name, spec } }));
        }
        await refreshTlsCertificates(queryClient);
        toast.success(
          cert ? t("lbTls.replaced", { name: cert.name }) : t("lbTls.created", { name }),
        );
      }}
    >
      {!cert && (
        <>
          <Field
            id="tls-cert-name"
            label={t("common.name")}
            help={t("lbTls.nameHint")}
            error={tried ? errors.name : undefined}
          >
            {(a11y) => (
              <Input
                id="tls-cert-name"
                autoComplete="off"
                value={name}
                onChange={(e) => setName(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
          <FolderSelect id="tls-cert-folder" state={folder} />
        </>
      )}
      {pem("chain", chain, setChain)}
      {pem("key", key, setKey)}
    </CreateSheet>
  );
}
