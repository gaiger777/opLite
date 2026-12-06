// DNS 공급자 빠른 카드(만들기 개편 CX-8, 설계 §10 줄 34 — Q): 종류와 그 종류의 꼭 필요한 칸만 보이고(비밀 칸은 비밀번호 칸), 이름은
// "자동" 칩(종류에서), "자세히…"는 고를 수 있는 칸과 맡는 영역을 카드 안에 펼친다. 요청은 옛 서랍 그대로(`POST /acme-dns`), 비밀은 카드
// 상태에만 있고 만든 뒤 비운다. 인증서 작성기의 DNS 창 안에서도 쓴다(공급자가 없을 때 — 한 겹만).
import { useQueryClient } from "@tanstack/react-query";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import {
  type CreateDnsRequest,
  DNS_KINDS,
  type DnsKind,
  type DnsProvider,
  refreshCerts,
  splitNames,
} from "@/certs/api";
import { FIELDS, NAME } from "@/certs/create/common";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { uniqueName } from "@/composer/suggest";

/** 공급자 종류마다 칸(이름 → 비밀인지) — 옛 서랍 그대로 */
export const DNS_FIELDS: Record<DnsKind, { key: string; secret?: boolean; optional?: boolean }[]> =
  {
    cloudflare: [
      { key: "api_token", secret: true },
      { key: "zone_id", optional: true },
    ],
    route53: [
      { key: "access_key_id" },
      { key: "secret_access_key", secret: true },
      { key: "region", optional: true },
      { key: "hosted_zone_id", optional: true },
    ],
    rfc2136: [
      { key: "server" },
      { key: "key_name" },
      { key: "secret", secret: true },
      { key: "zone", optional: true },
    ],
    power_dns: [
      { key: "url" },
      { key: "api_key", secret: true },
      { key: "server_id", optional: true },
    ],
    hook: [{ key: "path" }],
  };

/** 종류마다 첫 이름 */
const BASE: Record<DnsKind, string> = {
  cloudflare: "cloudflare",
  route53: "route53",
  rfc2136: "rfc2136",
  power_dns: "powerdns",
  hook: "hook",
};

export interface DnsForm {
  name: string;
  /** 이름을 작성기가 지었는지(사람이 고치면 거짓 — 종류를 바꿔도 그대로) */
  nameAuto: boolean;
  kind: DnsKind;
  values: Record<string, string>;
  zones: string;
}

export function initialDns(taken: readonly string[]): DnsForm {
  return {
    name: uniqueName(BASE.cloudflare, taken),
    nameAuto: true,
    kind: "cloudflare",
    values: {},
    zones: "",
  };
}

// 옛 훅 디렉터리(/etc/opl/acme-hooks/)도 서버가 받는다(이름 바꾸기 앞에 저장된 spec).
const hookBad = (v: DnsForm) =>
  v.kind === "hook" &&
  !["/etc/orbivisor/acme-hooks/", "/etc/opl/acme-hooks/"].some((d) =>
    (v.values.path ?? "").trim().startsWith(d),
  );

/** 옛 서랍의 검사(이름 → 빈 필수 칸 → 훅 자리) — 첫 오류의 번역 키와 끼울 칸 이름 열쇠 */
export function dnsError(v: DnsForm): { key: string; field?: string } | null {
  if (!NAME.test(v.name)) {
    return { key: "certCreate.errors.name" };
  }
  const missing = DNS_FIELDS[v.kind].find((f) => !f.optional && !(v.values[f.key] ?? "").trim());
  if (missing) {
    return { key: "certCreate.errors.requiredField", field: missing.key };
  }
  if (hookBad(v)) {
    return { key: "certCreate.errors.hook" };
  }
  return null;
}

/** 옛 서랍이 보내던 `POST /acme-dns` 본문 그대로 */
export function dnsRequest(v: DnsForm): CreateDnsRequest {
  const provider = Object.fromEntries([
    ["kind", v.kind],
    ...DNS_FIELDS[v.kind]
      .map((f) => [f.key, (v.values[f.key] ?? "").trim()] as const)
      .filter(([, x]) => x !== ""),
  ]) as DnsProvider;
  const zones = splitNames(v.zones);
  return { name: v.name, provider, ...(zones.length && { zones }) };
}

export function QuickDns({
  open,
  onOpenChange,
  taken,
  onCreated,
}: {
  open?: boolean;
  onOpenChange?(open: boolean): void;
  /** 있는 공급자 이름(겹치지 않는 첫 이름) */
  taken: readonly string[];
  onCreated?(name: string): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [more, setMore] = useState(false);
  const made = useRef<string[]>([]);
  const all = () => [...taken, ...made.current];
  return (
    <QuickCreate<DnsForm>
      title={t("certCreate.dns.title")}
      openLabel={t("certs.dns.open")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => initialDns(all())}
      fields={(v, set) => (
        <div className={FIELDS}>
          <Field id="dns-kind" label={t("certCreate.dns.kind")} help={t("certCreate.help.dnsKind")}>
            {(a11y) => (
              <NativeSelect
                id="dns-kind"
                className="w-full"
                value={v.kind}
                onChange={(e) => {
                  const kind = e.target.value as DnsKind;
                  set({
                    kind,
                    values: {},
                    ...(v.nameAuto && { name: uniqueName(BASE[kind], all()) }),
                  });
                }}
                {...a11y}
              >
                {DNS_KINDS.map((k) => (
                  <NativeSelectOption key={k} value={k}>
                    {t(`certs.dnsKinds.${k}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
          {DNS_FIELDS[v.kind]
            .filter((f) => more || !f.optional)
            .map((f) => (
              <Field
                key={`${v.kind}-${f.key}`}
                id={`dns-${f.key}`}
                label={t(`certCreate.dnsFields.${f.key}`)}
                help={t(`certCreate.help.dnsFields.${f.key}`)}
              >
                {(a11y) => (
                  <Input
                    id={`dns-${f.key}`}
                    type={f.secret ? "password" : "text"}
                    autoComplete="off"
                    value={v.values[f.key] ?? ""}
                    onChange={(e) => set({ values: { ...v.values, [f.key]: e.target.value } })}
                    {...a11y}
                  />
                )}
              </Field>
            ))}
          {more && (
            <Field
              id="dns-zones"
              label={t("certCreate.dns.zones")}
              help={t("certCreate.dns.zonesHint")}
            >
              {(a11y) => (
                <Input
                  id="dns-zones"
                  placeholder="example.com"
                  value={v.zones}
                  onChange={(e) => set({ zones: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          )}
        </div>
      )}
      chips={(v, set) => [
        {
          id: "name",
          label: t("common.name"),
          value: v.name || "—",
          why: v.nameAuto ? t("certCreate.dns.why.name") : undefined,
          field: (
            <Field id="dns-name" label={t("common.name")} help={t("certCreate.help.dnsName")}>
              {(a11y) => (
                <Input
                  id="dns-name"
                  autoComplete="off"
                  value={v.name}
                  onChange={(e) => set({ name: e.target.value, nameAuto: false })}
                  {...a11y}
                />
              )}
            </Field>
          ),
        },
      ]}
      problem={(v) => {
        const error = dnsError(v);
        return (
          error &&
          t(error.key, error.field ? { field: t(`certCreate.dnsFields.${error.field}`) } : {})
        );
      }}
      onMore={() => setMore((m) => !m)}
      onCreate={async (v) => {
        await call(api.POST("/acme-dns", { body: dnsRequest(v) }));
        await refreshCerts(queryClient);
        made.current.push(v.name);
        setMore(false);
        onCreated?.(v.name);
        return t("certCreate.dns.created", { name: v.name });
      }}
    />
  );
}
