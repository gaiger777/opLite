import { useQueryClient } from "@tanstack/react-query";
import { Download, KeyRound, Plus, ShieldCheck } from "lucide-react";
import { lazy, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useCluster, useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import {
  type AcmeAccount,
  type AcmeDns,
  type Certificate,
  daysLeft,
  expiryTone,
  issued,
  refreshCerts,
  useAccounts,
  useCertificates,
  useDnsProviders,
} from "@/certs/api";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CopyButton } from "@/components/CopyButton";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip } from "@/components/StatusChip";
import { RowActions } from "@/components/RowActions";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam } from "@/lib/createParam";
import { formatDate } from "@/lib/format";
import { SettingsDraftProvider } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { trackTask } from "@/tasks/tasks";

// 만들기(만들기 개편 CX-8): 인증서는 작성기 서랍, ACME 계정·DNS 공급자는 카드 안 빠른 카드 — 조각과 문구는 처음 열 때 받는다.
const CertCreate = lazy(() => import("@/certs/create/load").then((m) => m.loadCertCreate()));
const QuickAccount = lazy(() => import("@/certs/create/load").then((m) => m.loadQuickAccount()));
const QuickDns = lazy(() => import("@/certs/create/load").then((m) => m.loadQuickDns()));

type Deleting =
  | { kind: "account"; item: AcmeAccount }
  | { kind: "dns"; item: AcmeDns }
  | { kind: "certificate"; item: Certificate };

/** 인증서 하나의 받은 것들: 노드(또는 공유)마다 만료·다음 갱신·끼우기 오류 칩 */
function IssuedCells({ cert }: { cert: Certificate }) {
  const { t, i18n } = useTranslation();
  const nodes = useList("node");
  const all = issued(cert);
  const nodeName = (slot: string) =>
    slot === "shared"
      ? t("certs.scope.shared")
      : (nodes.data?.find((n) => n.id === slot)?.name ?? slot.slice(-8));
  if (all.length === 0) {
    return <span className="text-muted-foreground">{t("certs.notIssued")}</span>;
  }
  return (
    <ul className="flex flex-col gap-1">
      {all.map(({ slot, cert: c }) => {
        const days = daysLeft(c.not_after);
        return (
          <li key={slot} className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs">
            <span className="font-medium">{nodeName(slot)}</span>
            <StatusChip tone={expiryTone(days)}>
              {days < 0 ? t("certs.expired") : t("certs.expiresIn", { count: days })}
            </StatusChip>
            <span className="text-muted-foreground">
              {t("certs.renewAt", { date: formatDate(new Date(c.renew_at * 1000), i18n.language) })}
            </span>
            {c.error && <span className="text-danger-fg">{c.error}</span>}
          </li>
        );
      })}
    </ul>
  );
}

/**
 * 클러스터 인증 기관(CA): 모든 노드의 HTTPS 인증서를 서명한다. 지문·복사·내려받기와 지문 맞추는 법(계획 85-4 — 옛 클러스터 화면의
 * 맨 위에서 옮김. 드물게 쓰므로 이 화면의 맨 아래).
 */
function ClusterCa() {
  const { t } = useTranslation();
  const cluster = useCluster(usePermissions().has("cluster.read"));
  const fingerprint = cluster.data?.ca_fingerprint;
  return (
    <SettingsCard id="certs-ca" title={t("cluster.ca")}>
      <SettingRow
        id="ca-fingerprint"
        name={t("cluster.caFingerprint")}
        description={t("cluster.caNote")}
        control={
          <span className="inline-flex flex-wrap items-center justify-end gap-2">
            {fingerprint && (
              <>
                <code
                  className="max-w-72 truncate rounded-md bg-muted px-2 py-1 text-xs"
                  title={fingerprint}
                >
                  {fingerprint}
                </code>
                <CopyButton text={fingerprint} label={t("cluster.copyFingerprint")} />
              </>
            )}
            <Button variant="outline" size="sm" asChild>
              <a href="/api/v1/cluster/ca" download="opl-ca.pem">
                <Download />
                {t("cluster.downloadCa")}
              </a>
            </Button>
          </span>
        }
      >
        <details className="text-sm text-muted-foreground">
          <summary className="w-fit cursor-pointer">{t("cluster.caCheck")}</summary>
          <p className="mt-1">{t("cluster.caCheckNote")}</p>
        </details>
      </SettingRow>
    </SettingsCard>
  );
}

/**
 * 설정 › 보안 › 인증서(계획 73 §11·§13): ACME 계정·DNS 공급자·인증서 목록, 노드마다 만료·다음 갱신·오류 칩, "지금 갱신", 만들기
 * 대화상자 셋. 읽기는 루트 `cluster.read`(가린 보기), 쓰기는 `cluster.admin`. 늦게 읽는 조각이다.
 */
export function CertificatesPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const readable = perms.reads("certificate");
  const write = perms.can("write", "certificate");
  const accounts = useAccounts(readable);
  const dns = useDnsProviders(readable);
  const certs = useCertificates(readable);
  // 인증서 작성기(`from` — 비슷하게 만들기의 원본)
  const [creating, setCreating] = useState<{ from?: Certificate } | null>(null);
  // 빠른 카드: 한 번 펼치면 남겨 둔다(접어도 값이 남게) — 없음은 아직 펼친 적 없음
  const [cards, setCards] = useState<{ account?: boolean; dns?: boolean }>({});
  const opener = useRef<HTMLElement | null>(null);
  const openCard = (card: "account" | "dns", el: HTMLElement) => {
    opener.current = el;
    setCards((c) => ({ ...c, [card]: true }));
  };
  const cardChange = (card: "account" | "dns") => (open: boolean) => {
    setCards((c) => ({ ...c, [card]: open }));
    if (!open) {
      setTimeout(() => {
        if (opener.current?.isConnected) {
          opener.current.focus();
        }
      });
    }
  };
  const [deleting, setDeleting] = useState<Deleting | null>(null);
  // `?create=1`(만들기 판), `&from=<이름>`(비슷하게 만들기)
  useCreateParam(
    ({ from }) => setCreating({ from: certs.data?.find((c) => c.name === from) }),
    write,
    certs.isSuccess,
  );

  async function renew(cert: Certificate) {
    try {
      const started = await call(
        api.POST("/certificates/{key}/actions/renew", { params: { path: { key: cert.id } } }),
      );
      for (const task of started.tasks) {
        trackTask(task, t("tasks.op.acme-order", { target: cert.name }));
      }
      await refreshCerts(queryClient);
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  }

  async function check(account: AcmeAccount) {
    try {
      await call(
        api.POST("/acme-accounts/{key}/actions/check", { params: { path: { key: account.id } } }),
      );
      toast.success(t("certs.account.checked", { name: account.name }));
      await refreshCerts(queryClient);
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  }

  if (!readable) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader nav="/settings/certificates" />
        <p className="text-sm text-muted-foreground">{t("nav.noAccess")}</p>
      </div>
    );
  }

  const accountList = accounts.data ?? [];
  const dnsList = dns.data ?? [];
  const body = (
    query: { data: unknown[] | undefined; error: unknown },
    empty: React.ReactNode,
    rows: React.ReactNode,
  ) =>
    query.data === undefined ? (
      <div className="px-4 py-3.5 sm:px-[18px]">
        <ListPending error={query.error} />
      </div>
    ) : query.data.length === 0 ? (
      <div className="p-2">{empty}</div>
    ) : (
      rows
    );
  return (
    // 설정 틀(계획 85-7): 카드 안 줄 — 인증서 · ACME 계정 · DNS 공급자 · 클러스터 CA
    <SettingsDraftProvider>
      <div className="flex flex-col gap-3.5">
        <PageHeader
          id="certs-title"
          nav="/settings/certificates"
          help="certs"
          intro={t("certs.intro")}
        />
        <SettingsCard
          id="certs-list"
          title={t("certs.certificates")}
          actions={
            write &&
            (certs.data?.length ?? 0) > 0 && (
              <Button size="sm" onClick={() => setCreating({})}>
                <Plus />
                {t("certs.cert.open")}
              </Button>
            )
          }
        >
          {body(
            certs,
            <EmptyState
              icon={ShieldCheck}
              title={t("certs.emptyCertificates")}
              description={t(
                accountList.length === 0 ? "certs.needAccount" : "certs.emptyCertificatesHint",
              )}
              help="certs.page"
              action={
                write && (
                  <Button onClick={() => setCreating({})}>
                    <Plus />
                    {t("certs.cert.open")}
                  </Button>
                )
              }
            />,
            (certs.data ?? []).map((cert) => (
              <SettingRow
                key={cert.id}
                id={`cert-${cert.id}`}
                name={cert.name}
                description={[
                  t(`certs.scope.${cert.spec.scope?.kind ?? "per_node"}`),
                  cert.spec.account,
                  cert.spec.challenge.kind === "http01"
                    ? "HTTP-01"
                    : `DNS-01 (${cert.spec.challenge.dns})`,
                  cert.spec.names.join(", "),
                ].join(" · ")}
                control={
                  write && (
                    <RowActions
                      name={cert.name}
                      primary={{
                        id: "renew",
                        label: t("certs.renewNow"),
                        onSelect: () => void renew(cert),
                      }}
                      similar={() => setCreating({ from: cert })}
                      items={[
                        {
                          id: "delete",
                          label: t("common.delete"),
                          destructive: true,
                          onSelect: () => setDeleting({ kind: "certificate", item: cert }),
                        },
                      ]}
                    />
                  )
                }
              >
                <IssuedCells cert={cert} />
                {cert.status.error && (
                  <div className="flex flex-wrap items-center gap-2 text-xs">
                    <StatusChip tone="danger">
                      {t("certs.failures", { count: cert.status.failures || 1 })}
                    </StatusChip>
                    <span className="break-words text-danger-fg">{cert.status.error}</span>
                  </div>
                )}
              </SettingRow>
            )),
          )}
        </SettingsCard>
        <SettingsCard
          id="certs-accounts"
          title={t("certs.accounts")}
          actions={
            write &&
            accountList.length > 0 && (
              <Button
                size="sm"
                variant="outline"
                aria-expanded={cards.account === true}
                onClick={(e) => openCard("account", e.currentTarget)}
              >
                <Plus />
                {t("certs.account.open")}
              </Button>
            )
          }
        >
          {cards.account !== undefined && (
            <Suspense fallback={null}>
              <div className={cards.account ? "p-3" : "contents"}>
                <QuickAccount
                  open={cards.account}
                  onOpenChange={cardChange("account")}
                  taken={accountList.map((a) => a.name)}
                />
              </div>
            </Suspense>
          )}
          {body(
            accounts,
            <EmptyState
              icon={KeyRound}
              title={t("certs.emptyAccounts")}
              description={t("certs.emptyAccountsHint")}
              help="certs.directory"
              action={
                write && (
                  <Button onClick={(e) => openCard("account", e.currentTarget)}>
                    <Plus />
                    {t("certs.account.open")}
                  </Button>
                )
              }
            />,
            accountList.map((a) => (
              <SettingRow
                key={a.id}
                id={`account-${a.id}`}
                name={a.name}
                description={[a.spec.directory, a.spec.email].filter(Boolean).join(" · ")}
                value={
                  a.status.error ? (
                    <StatusChip tone="danger">{t("certs.account.error")}</StatusChip>
                  ) : a.status.url ? (
                    <StatusChip tone="success">{t("certs.account.registered")}</StatusChip>
                  ) : (
                    <StatusChip tone="neutral">{t("certs.account.pending")}</StatusChip>
                  )
                }
                control={
                  write && (
                    <RowActions
                      name={a.name}
                      primary={{
                        id: "check",
                        label: t("certs.account.check"),
                        onSelect: () => void check(a),
                      }}
                      items={[
                        {
                          id: "delete",
                          label: t("common.delete"),
                          destructive: true,
                          onSelect: () => setDeleting({ kind: "account", item: a }),
                        },
                      ]}
                    />
                  )
                }
              >
                {a.status.error ? (
                  <p className="text-xs break-words text-danger-fg">{a.status.error}</p>
                ) : undefined}
              </SettingRow>
            )),
          )}
        </SettingsCard>
        <SettingsCard
          id="certs-dns"
          title={t("certs.dnsProviders")}
          actions={
            write &&
            dnsList.length > 0 && (
              <Button
                size="sm"
                variant="outline"
                aria-expanded={cards.dns === true}
                onClick={(e) => openCard("dns", e.currentTarget)}
              >
                <Plus />
                {t("certs.dns.open")}
              </Button>
            )
          }
        >
          {cards.dns !== undefined && (
            <Suspense fallback={null}>
              <div className={cards.dns ? "p-3" : "contents"}>
                <QuickDns
                  open={cards.dns}
                  onOpenChange={cardChange("dns")}
                  taken={dnsList.map((d) => d.name)}
                />
              </div>
            </Suspense>
          )}
          {body(
            dns,
            <EmptyState
              title={t("certs.emptyDns")}
              description={t("certs.emptyDnsHint")}
              help="certs.challenge"
              action={
                write && (
                  <Button variant="outline" onClick={(e) => openCard("dns", e.currentTarget)}>
                    <Plus />
                    {t("certs.dns.open")}
                  </Button>
                )
              }
            />,
            dnsList.map((d) => (
              <SettingRow
                key={d.id}
                id={`dns-${d.id}`}
                name={d.name}
                description={[
                  t(`certs.dnsKinds.${d.spec.provider.kind}`),
                  (d.spec.zones ?? []).join(", "),
                ]
                  .filter(Boolean)
                  .join(" · ")}
                control={
                  write && (
                    <RowActions
                      name={d.name}
                      items={[
                        {
                          id: "delete",
                          label: t("common.delete"),
                          destructive: true,
                          onSelect: () => setDeleting({ kind: "dns", item: d }),
                        },
                      ]}
                    />
                  )
                }
              />
            )),
          )}
        </SettingsCard>
        <ClusterCa />
        {creating && (
          <Suspense fallback={null}>
            <CertCreate from={creating.from} onClose={() => setCreating(null)} />
          </Suspense>
        )}
        <ConfirmDialog
          open={deleting !== null}
          onOpenChange={(o) => !o && setDeleting(null)}
          title={t("certs.deleteTitle", { name: deleting?.item.name })}
          description={t(`certs.deleteHint.${deleting?.kind ?? "certificate"}`)}
          confirmLabel={t("common.delete")}
          onConfirm={async () => {
            const d = deleting!;
            const path = { params: { path: { key: d.item.id } } };
            if (d.kind === "account") {
              await call(api.DELETE("/acme-accounts/{key}", path));
            } else if (d.kind === "dns") {
              await call(api.DELETE("/acme-dns/{key}", path));
            } else {
              await call(api.DELETE("/certificates/{key}", path));
            }
            await refreshCerts(queryClient);
          }}
        />
      </div>
    </SettingsDraftProvider>
  );
}
