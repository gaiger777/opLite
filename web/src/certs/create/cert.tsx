// 인증서 작성기 서랍(만들기 개편 CX-8, 설계 §10 줄 32 — C서): 위 [이름들(칩 입력 + `{node}` 펼침 미리 보기)], 그 아래 [이름(자동 —
// 첫 이름에서)]·[계정(하나면 자동, 없으면 창 안 빠른 카드)], [인증서(공유·노드마다)]·[도전(DNS 공급자가 있으면 DNS-01)] → [DNS 공급자
// (없으면 창 안 빠른 카드)]·[키]·[프로필]. 검사·요청은 옛 서랍 그대로(`precheck: true` 그대로 — 바이트 같음).
import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import { X } from "lucide-react";
import { useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { CEPH_S3_FEATURE } from "@/buckets/s3";
import {
  type AcmeAccount,
  type AcmeDns,
  type Certificate,
  type CreateCertificateRequest,
  http01Missing,
  refreshCerts,
  splitNames,
  useAccounts,
  useCertificates,
  useDnsProviders,
} from "@/certs/api";
import { QuickAccount } from "@/certs/create/account";
import { NAME } from "@/certs/create/common";
import { QuickDns } from "@/certs/create/dns";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { ChoiceCards, ChoiceList, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { Problem } from "@/composer/problems";
import { toName, uniqueName } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import { clusterHas } from "@/storage/san";

// 목록 화면의 빠른 카드도 이 조각에서 받는다(`load.ts`)
export { QuickAccount, QuickDns };

type Key = "ecdsa-p256" | "ecdsa-p384";
type Install = NonNullable<Certificate["spec"]["install"]>;

export interface CertForm {
  name: string;
  /** 이름을 작성기가 지었는지(첫 이름에서 — 사람이 고치면 거짓) */
  nameAuto: boolean;
  names: string[];
  account: string;
  /** 쓰는 곳: 관리 화면(8006), 부하 분산기의 TLS 리스너나 S3 게이트웨이(둘은 공유만), 받기만 함 */
  install: Install;
  scope: "shared" | "per_node";
  challenge: "http01" | "dns01";
  /** DNS-01 공급자 이름 */
  provider: string;
  key: Key;
  /** "" = CA 기본 */
  profile: string;
}

export interface CertWorld {
  /** 있는 인증서 이름 */
  certs: string[];
  accounts: readonly AcmeAccount[];
  dns: readonly AcmeDns[];
  nodes: readonly Node[];
}

type Ctx = CreateCtx<CertWorld>;
type Picker = PickerProps<CertForm, CertWorld>;

/** 첫 이름에서 인증서 이름(`api.example.com` → `api`, `*.example.com` → `wildcard`, `{node}.…` → `node`) */
export function nameOf(names: readonly string[], taken: readonly string[]): string {
  const first = names[0];
  if (!first) {
    return "";
  }
  const label = first.startsWith("*.") ? "wildcard" : first.replace(/[{}]/g, "").split(".")[0]!;
  return uniqueName(toName(label) || "cert", taken);
}

/** 첫 값(옛 서랍의 기본값 그대로 — 계정은 첫 것, 도전은 DNS 공급자가 있으면 DNS-01) */
export function initialCert(world: CertWorld): CertForm {
  return {
    name: "",
    nameAuto: true,
    names: [],
    account: world.accounts[0]?.name ?? "",
    install: "api",
    scope: "shared",
    challenge: world.dns.length > 0 ? "dns01" : "http01",
    provider: world.dns[0]?.name ?? "",
    key: "ecdsa-p256",
    profile: "",
  };
}

/** 부하 분산기와 S3 게이트웨이에는 공유 인증서만 쓴다 */
const onlyShared = (install: Install) => install === "load_balancer" || install === "s3";

/** 고를 수 있는 사용 위치. S3는 모든 노드가 알 때, "설치 안 함"은 그런 인증서와 비슷하게 만들 때만 */
function installs(v: CertForm, world: CertWorld): Install[] {
  return [
    "api",
    "load_balancer",
    ...(v.install === "s3" || clusterHas(world.nodes, CEPH_S3_FEATURE) ? (["s3"] as const) : []),
    ...(v.install === "none" ? (["none"] as const) : []),
  ];
}

/** 비슷하게 만들기: 같은 이름들·계정·도전·키, 인증서 이름만 겹치지 않게 */
export function similarCert(cert: Certificate, taken: readonly string[]): CertForm {
  const challenge = cert.spec.challenge;
  return {
    name: uniqueName(cert.name, taken),
    nameAuto: false,
    names: [...cert.spec.names],
    account: cert.spec.account,
    install: cert.spec.install ?? "api",
    scope: cert.spec.scope?.kind === "shared" ? "shared" : "per_node",
    challenge: challenge.kind,
    provider: challenge.kind === "dns01" ? challenge.dns : "",
    key: cert.spec.key === "ecdsa-p384" ? "ecdsa-p384" : "ecdsa-p256",
    profile: cert.spec.profile ?? "",
  };
}

/** 옛 서랍이 보내던 `POST /certificates` 본문 그대로 */
export function certRequest(v: CertForm): CreateCertificateRequest {
  return {
    name: v.name,
    account: v.account,
    names: v.names,
    scope: v.scope === "shared" ? { kind: "shared" } : { kind: "per_node" },
    challenge: v.challenge === "http01" ? { kind: "http01" } : { kind: "dns01", dns: v.provider },
    key: v.key,
    precheck: true,
    ...(v.profile && { profile: v.profile }),
    ...(v.install !== "api" && { install: v.install }),
  };
}

/** HTTP-01에 답하지 못하는 노드. 부하 분산기용은 프록시가, S3용은 게이트웨이 노드가(서버가 확인한다) 답하므로 보지 않는다. */
function missingNodes(v: CertForm, nodes: readonly Node[]): string[] {
  return onlyShared(v.install) ? [] : http01Missing(nodes, v.scope === "per_node", []);
}

/** 옛 서랍의 검사(막음)와 알림(포트 80 리스너가 없는 노드, 공유 인증서의 `{node}`) */
export function certProblems(v: CertForm, world: CertWorld): Problem[] {
  const out: Problem[] = [];
  const add = (at: string, key: string, field?: string, level: Problem["level"] = "error") =>
    out.push({ at, key, level, source: "browser", field });
  if (!NAME.test(v.name)) {
    add("name", "certCreate.errors.name", "cert-name");
  }
  if (v.names.length === 0) {
    add("names", "certCreate.errors.names", "cert-names");
  } else if (v.challenge === "http01" && v.names.some((n) => n.startsWith("*."))) {
    add("names", "certCreate.errors.wildcard", "cert-names");
  }
  if (!v.account) {
    add("account", "certCreate.errors.account");
  }
  if (v.challenge === "dns01" && !v.provider) {
    add("dns", "certCreate.errors.dns");
  }
  const missing = v.challenge === "http01" ? missingNodes(v, world.nodes) : [];
  if (missing.length > 0) {
    out.push({
      at: "challenge",
      key: "certCreate.cert.http01Missing",
      values: { nodes: missing.join(", ") },
      level: "warn",
      source: "browser",
    });
  }
  if (v.scope === "shared" && v.names.some((n) => n.includes("{node"))) {
    add("scope", "certCreate.cert.nodeShared", undefined, "warn");
  }
  return out;
}

/** 이름 하나를 노드에 펼친다(`{node}` → 노드 이름, `{node_address}` → 노드 주소) */
function expand(name: string, node: Node): string {
  return name.replaceAll("{node}", node.name).replaceAll("{node_address}", node.spec.address);
}

/** 이름들 칩 입력 + 노드마다 펼침 미리 보기(적용·Enter에 넣음 — 글 칸이 비었을 때 Enter가 적용) */
function NamesPicker({ v, ctx, choose, tried }: Picker) {
  const { t } = useTranslation();
  const [names, setNames] = useState<string[]>(v.names);
  const [text, setText] = useState("");
  const add = (raw: string) => {
    const more = splitNames(raw).filter((n) => !names.includes(n));
    if (more.length > 0) {
      setNames([...names, ...more]);
    }
    setText("");
  };
  const all = [...names, ...splitNames(text).filter((n) => !names.includes(n))];
  const perNode = v.scope === "per_node" && all.some((n) => n.includes("{node"));
  const nodes = ctx.world.nodes.filter((n) => !n.spec.witness);
  const error =
    all.length === 0 && tried
      ? "certCreate.errors.names"
      : v.challenge === "http01" && all.some((n) => n.startsWith("*."))
        ? "certCreate.errors.wildcard"
        : undefined;
  return (
    <PickerForm
      onApply={() =>
        choose({
          ...v,
          names: all,
          ...(v.nameAuto && { name: nameOf(all, ctx.world.certs) }),
        })
      }
    >
      <Field
        id="cert-names"
        label={t("certCreate.cert.names")}
        help={t("certCreate.cert.namesHint")}
        error={error}
      >
        {(a11y) => (
          <div className="flex flex-col gap-2">
            {names.length > 0 && (
              <ul className="flex flex-wrap gap-1.5" aria-label={t("certCreate.cert.names")}>
                {names.map((n) => (
                  <li
                    key={n}
                    className="inline-flex items-center gap-1 rounded-full border bg-muted/40 py-0.5 pr-1 pl-2.5 font-mono text-xs"
                  >
                    {n}
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-xs"
                      aria-label={t("composer.pick.remove", { name: n })}
                      onClick={() => setNames(names.filter((x) => x !== n))}
                    >
                      <X />
                    </Button>
                  </li>
                ))}
              </ul>
            )}
            <Input
              id="cert-names"
              autoComplete="off"
              spellCheck={false}
              placeholder="api.example.com, {node}.example.com"
              value={text}
              onChange={(e) => {
                const value = e.target.value;
                // 쉼표·띄어쓰기에서 칩으로
                if (/[\s,]$/.test(value)) {
                  add(value);
                } else {
                  setText(value);
                }
              }}
              onPaste={(e) => {
                const pasted = e.clipboardData.getData("text");
                if (/[\s,]/.test(pasted.trim())) {
                  e.preventDefault();
                  add(text + pasted);
                }
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter" && text.trim() !== "") {
                  e.preventDefault();
                  add(text);
                } else if (e.key === "Backspace" && text === "" && names.length > 0) {
                  setNames(names.slice(0, -1));
                }
              }}
              {...a11y}
            />
          </div>
        )}
      </Field>
      {all.length > 0 && (
        <div className="flex flex-col gap-1 text-xs" aria-live="polite">
          <p className="font-medium">{t("certCreate.cert.preview")}</p>
          {perNode && nodes.length > 0 ? (
            <ul className="flex flex-col gap-0.5">
              {nodes.map((node) => (
                <li key={node.id} className="break-all">
                  <span className="text-muted-foreground">{node.name}: </span>
                  <span className="font-mono">{all.map((n) => expand(n, node)).join(", ")}</span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="font-mono break-all">
              <span className="font-sans text-muted-foreground">
                {t(v.scope === "shared" ? "certs.scope.shared" : "certs.scope.per_node")}:{" "}
              </span>
              {all.join(", ")}
            </p>
          )}
        </div>
      )}
    </PickerForm>
  );
}

/** 이름 칸 하나(적용에 넣음 — 고치면 자동이 아님) */
function NamePicker({ v, choose }: Picker) {
  const { t } = useTranslation();
  const [name, setName] = useState(v.name);
  return (
    <PickerForm onApply={() => choose({ ...v, name, nameAuto: name === v.name && v.nameAuto })}>
      <Field
        id="cert-name"
        label={t("common.name")}
        error={name !== "" && !NAME.test(name) ? "certCreate.errors.name" : undefined}
        help={t("certCreate.help.certName")}
      >
        {(a11y) => (
          <Input
            id="cert-name"
            autoComplete="off"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </PickerForm>
  );
}

function AccountPicker({ v, ctx, choose }: Picker) {
  const { t } = useTranslation();
  const { accounts } = ctx.world;
  const known = accounts.map((a) => a.name);
  return (
    <>
      <p className="text-xs text-muted-foreground">{t("certCreate.help.account")}</p>
      {accounts.length > 0 && (
        <ChoiceList
          label={t("certCreate.cert.account")}
          choices={accounts.map((a) => ({
            id: a.name,
            label: a.name,
            detail: [a.spec.directory, a.spec.email].filter(Boolean).join(" · "),
            warn: a.status.error ? t("certs.account.error") : undefined,
            current: v.account === a.name,
            onChoose: () => choose({ ...v, account: a.name, profile: "" }),
          }))}
        />
      )}
      {accounts.length === 0 && (
        <div className="flex flex-col gap-2">
          <p className="text-xs text-muted-foreground">{t("certCreate.cert.noAccount")}</p>
          <QuickAccount
            taken={known}
            onCreated={(account) => choose({ ...v, account, profile: "" })}
          />
        </div>
      )}
    </>
  );
}

function DnsPicker({ v, ctx, choose }: Picker) {
  const { t } = useTranslation();
  const { dns } = ctx.world;
  return (
    <>
      <p className="text-xs text-muted-foreground">{t("certCreate.help.dns")}</p>
      {dns.length > 0 && (
        <ChoiceList
          label={t("certCreate.cert.dns")}
          choices={dns.map((d) => ({
            id: d.name,
            label: d.name,
            detail: [t(`certs.dnsKinds.${d.spec.provider.kind}`), ...(d.spec.zones ?? [])].join(
              " · ",
            ),
            current: v.provider === d.name,
            onChoose: () => choose({ ...v, provider: d.name }),
          }))}
        />
      )}
      {dns.length === 0 && (
        <div className="flex flex-col gap-2">
          <p className="text-xs text-muted-foreground">{t("certCreate.cert.noDns")}</p>
          <QuickDns taken={[]} onCreated={(provider) => choose({ ...v, provider })} />
        </div>
      )}
    </>
  );
}

export function certSpec(
  t: TFunction,
  queryClient: QueryClient,
  seed: CertForm | null,
): ComposerSpec<CertForm, CreateCertificateRequest, CertWorld> {
  const profiles = (v: CertForm, ctx: Ctx) =>
    ctx.world.accounts.find((a) => a.name === v.account)?.status.profiles ?? [];
  return {
    id: "certificate",
    title: () => t("certCreate.cert.title"),
    initial: (ctx) => seed ?? initialCert(ctx.world),
    cols: 2,
    panels: [
      {
        id: "names",
        title: t("certCreate.cert.names"),
        required: true,
        wide: true,
        at: { col: 1, row: 1, span: 2 },
        summary: (v) => v.names.join(", "),
        picker: (p) => <NamesPicker {...p} />,
      },
      {
        id: "name",
        title: t("common.name"),
        required: true,
        at: { col: 1, row: 2 },
        summary: (v) => v.name,
        auto: (v) => (v.nameAuto && v.name ? t("certCreate.cert.why.name") : null),
        picker: (p) => <NamePicker {...p} />,
      },
      {
        id: "account",
        title: t("certCreate.cert.account"),
        required: true,
        wide: true,
        at: { col: 2, row: 2 },
        summary: (v) => v.account,
        auto: (v, ctx) =>
          ctx.world.accounts.length === 1 && v.account === ctx.world.accounts[0]!.name
            ? t("composer.why.onlyOne")
            : null,
        picker: (p) => <AccountPicker {...p} />,
      },
      {
        id: "install",
        title: t("certCreate.cert.install"),
        wide: true,
        at: { col: 2, row: 5 },
        summary: (v) => t(`certCreate.cert.installs.${v.install}`),
        picker: ({ v, ctx, choose }) => (
          <ChoiceCards
            label={t("certCreate.cert.install")}
            choices={installs(v, ctx.world).map((install) => ({
              id: install,
              label: t(`certCreate.cert.installs.${install}`),
              description: t(`certCreate.cert.installLine.${install}`),
              current: v.install === install,
              onChoose: () =>
                choose({ ...v, install, scope: onlyShared(install) ? "shared" : v.scope }),
            }))}
          />
        ),
      },
      {
        id: "scope",
        title: t("certCreate.cert.scope"),
        wide: true,
        visible: (v) => !onlyShared(v.install),
        at: { col: 1, row: 3 },
        summary: (v) => t(`certs.scope.${v.scope}`),
        auto: (v) => (v.scope === "shared" ? t("certCreate.cert.why.scope") : null),
        picker: ({ v, choose }) => (
          <ChoiceCards
            label={t("certCreate.cert.scope")}
            choices={(["shared", "per_node"] as const).map((scope) => ({
              id: scope,
              label: t(`certs.scope.${scope}`),
              description: t(`certCreate.cert.scopeLine.${scope}`),
              current: v.scope === scope,
              onChoose: () => choose({ ...v, scope }),
            }))}
          />
        ),
      },
      {
        id: "challenge",
        title: t("certCreate.cert.challenge"),
        wide: true,
        at: { col: 2, row: 3 },
        summary: (v) => (v.challenge === "http01" ? "HTTP-01" : "DNS-01"),
        auto: (v, ctx) =>
          v.challenge === (ctx.world.dns.length > 0 ? "dns01" : "http01")
            ? t(
                ctx.world.dns.length > 0
                  ? "certCreate.cert.why.dns01"
                  : "certCreate.cert.why.http01",
              )
            : null,
        picker: ({ v, ctx, choose }) => {
          const missing = missingNodes(v, ctx.world.nodes);
          return (
            <>
              <p className="text-xs text-muted-foreground">{t("certCreate.help.challenge")}</p>
              <ChoiceList
                label={t("certCreate.cert.challenge")}
                choices={[
                  {
                    id: "http01",
                    label: "HTTP-01",
                    detail: t(
                      v.install === "load_balancer"
                        ? "certCreate.cert.challengeLine.http01Lb"
                        : v.install === "s3"
                          ? "certCreate.cert.challengeLine.http01S3"
                          : "certCreate.cert.challengeLine.http01",
                    ),
                    warn:
                      missing.length > 0
                        ? t("certCreate.cert.http01Missing", { nodes: missing.join(", ") })
                        : undefined,
                    current: v.challenge === "http01",
                    onChoose: () => choose({ ...v, challenge: "http01" }),
                  },
                  {
                    id: "dns01",
                    label: "DNS-01",
                    detail: t("certCreate.cert.challengeLine.dns01"),
                    current: v.challenge === "dns01",
                    onChoose: () =>
                      choose({
                        ...v,
                        challenge: "dns01",
                        provider: v.provider || (ctx.world.dns[0]?.name ?? ""),
                      }),
                  },
                ]}
              />
            </>
          );
        },
      },
      {
        id: "dns",
        title: t("certCreate.cert.dns"),
        required: true,
        wide: true,
        at: { col: 2, row: 4 },
        visible: (v) => v.challenge === "dns01",
        summary: (v) => v.provider,
        auto: (v, ctx) =>
          ctx.world.dns.length === 1 && v.provider === ctx.world.dns[0]!.name
            ? t("composer.why.onlyOne")
            : null,
        picker: (p) => <DnsPicker {...p} />,
      },
      {
        id: "key",
        title: t("certCreate.cert.key"),
        at: { col: 1, row: 4 },
        summary: (v) => (v.key === "ecdsa-p256" ? "ECDSA P-256" : "ECDSA P-384"),
        auto: (v) => (v.key === "ecdsa-p256" ? t("certCreate.cert.why.key") : null),
        picker: ({ v, choose }) => (
          <>
            <p className="text-xs text-muted-foreground">{t("certCreate.cert.keyHint")}</p>
            <ChoiceList
              label={t("certCreate.cert.key")}
              choices={(["ecdsa-p256", "ecdsa-p384"] as const).map((key) => ({
                id: key,
                label: key === "ecdsa-p256" ? "ECDSA P-256" : "ECDSA P-384",
                current: v.key === key,
                onChoose: () => choose({ ...v, key }),
              }))}
            />
          </>
        ),
      },
      {
        id: "profile",
        title: t("certCreate.cert.profile"),
        at: { col: 1, row: 5 },
        summary: (v) => v.profile || t("certCreate.cert.defaultProfile"),
        auto: (v) => (v.profile === "" ? t("certCreate.cert.why.profile") : null),
        picker: ({ v, ctx, choose }) => (
          <>
            <p className="text-xs text-muted-foreground">{t("certCreate.help.profile")}</p>
            <ChoiceList
              label={t("certCreate.cert.profile")}
              choices={["", ...profiles(v, ctx)].map((profile) => ({
                id: profile || "default",
                label: profile || t("certCreate.cert.defaultProfile"),
                current: v.profile === profile,
                onChoose: () => choose({ ...v, profile }),
              }))}
            />
          </>
        ),
      },
    ],
    links: [{ from: "challenge", to: "dns" }],
    problems: (v, ctx) => certProblems(v, ctx.world),
    request: (v) => certRequest(v),
    async submit(body) {
      await call(api.POST("/certificates", { body }));
      await refreshCerts(queryClient);
      toast.success(t("certCreate.cert.created", { name: body.name }));
      return { name: body.name };
    },
    sentence: (v) =>
      t("certCreate.cert.sentence", {
        name: v.name || "…",
        names: v.names.length > 0 ? v.names.join(", ") : "…",
        challenge: v.challenge === "http01" ? "HTTP-01" : "DNS-01",
        account: v.account || "…",
      }),
  };
}

/** 인증서 만들기 서랍(목록 화면이 늦게 받는다). 목록을 다 읽은 뒤 그린다(첫 값을 한 번 셈). */
export function CertCreate({
  from,
  onClose,
}: {
  /** 비슷하게 만들기의 원본 */
  from?: Certificate;
  onClose(): void;
}) {
  const perms = usePermissions();
  const accounts = useAccounts();
  const dns = useDnsProviders();
  const certs = useCertificates();
  const nodes = useList("node");
  const ready = accounts.data !== undefined && dns.data !== undefined && certs.data !== undefined;
  const ctx = useMemo<Ctx>(
    () => ({
      world: {
        certs: (certs.data ?? []).map((c) => c.name),
        accounts: accounts.data ?? [],
        dns: dns.data ?? [],
        nodes: nodes.data ?? [],
      },
      perms,
      folder: "",
      ready,
    }),
    [certs.data, accounts.data, dns.data, nodes.data, perms, ready],
  );
  return ready ? <CertComposer ctx={ctx} from={from} onClose={onClose} /> : null;
}

function CertComposer({ ctx, from, onClose }: { ctx: Ctx; from?: Certificate; onClose(): void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  // 작성기는 처음 값을 한 번 셈하므로 흐름 계약은 고정해 둔다
  const [spec] = useState(() =>
    certSpec(t, queryClient, from ? similarCert(from, ctx.world.certs) : null),
  );
  return <Composer spec={spec} ctx={ctx} as="sheet" onClose={onClose} />;
}
