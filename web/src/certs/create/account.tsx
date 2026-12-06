// ACME 계정 빠른 카드(만들기 개편 CX-8, 설계 §10 줄 33 — Q): 이름·연락처·약관 세 칸, 디렉터리는 "자동" 칩(Let's Encrypt), "자세히…"는
// EAB·사내 CA 루트를 카드 안에 펼친다(ZeroSSL·Google·다른 URL을 고르면 EAB 칸도 펼친다). 요청은 옛 서랍 그대로(`POST /acme-accounts`),
// EAB HMAC 키는 카드 상태에만 있고 만든 뒤 비운다. 인증서 작성기의 계정 창 안에서도 쓴다(계정이 없을 때 — 한 겹만).
import { useQueryClient } from "@tanstack/react-query";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { type CreateAccountRequest, DIRECTORIES, refreshCerts } from "@/certs/api";
import { Check, FIELDS, NAME, TEXTAREA } from "@/certs/create/common";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { uniqueName } from "@/composer/suggest";

export interface AccountForm {
  name: string;
  /** 이름을 작성기가 지었는지(사람이 고치면 거짓 — 디렉터리를 바꿔도 그대로) */
  nameAuto: boolean;
  /** 디렉터리 별명 또는 "custom"(URL) */
  directory: string;
  url: string;
  email: string;
  tos: boolean;
  kid: string;
  hmac: string;
  ca: string;
}

/** 디렉터리마다 첫 이름 */
const BASE: Record<string, string> = {
  letsencrypt: "le",
  "letsencrypt-staging": "le-staging",
  zerossl: "zerossl",
  google: "google",
  custom: "acme",
};

export function initialAccount(taken: readonly string[]): AccountForm {
  return {
    name: uniqueName("le", taken),
    nameAuto: true,
    directory: "letsencrypt",
    url: "",
    email: "",
    tos: true,
    kid: "",
    hmac: "",
    ca: "",
  };
}

/** 옛 서랍의 검사 그대로(차례도) — 첫 오류의 번역 키 */
export function accountError(v: AccountForm): string | null {
  if (!NAME.test(v.name)) {
    return "certCreate.errors.name";
  }
  if (v.directory === "custom" && !/^https:\/\/\S+$/.test(v.url.trim())) {
    return "certCreate.errors.url";
  }
  if (!v.tos) {
    return "certCreate.errors.tos";
  }
  if ((v.kid.trim() === "") !== (v.hmac.trim() === "")) {
    return "certCreate.errors.eab";
  }
  return null;
}

/** 옛 서랍이 보내던 `POST /acme-accounts` 본문 그대로 */
export function accountRequest(v: AccountForm): CreateAccountRequest {
  const custom = v.directory === "custom";
  return {
    name: v.name,
    directory: custom ? v.url.trim() : v.directory,
    agree_tos: true,
    ...(v.email.trim() && { email: v.email.trim() }),
    ...(v.kid.trim() && { eab: { kid: v.kid.trim(), hmac_key: v.hmac.trim() } }),
    ...(v.ca.trim() && { ca_bundle: v.ca.trim() }),
  };
}

export function QuickAccount({
  open,
  onOpenChange,
  taken,
  onCreated,
}: {
  /** 바깥이 펼침을 쥘 때(목록 카드 머리 단추) */
  open?: boolean;
  onOpenChange?(open: boolean): void;
  /** 있는 계정 이름(겹치지 않는 첫 이름) */
  taken: readonly string[];
  onCreated?(name: string): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [more, setMore] = useState(false);
  // 만든 뒤 바로 다음 이름을 셀 때 목록을 다시 읽기 전이라도 겹치지 않게
  const made = useRef<string[]>([]);
  const all = () => [...taken, ...made.current];
  const directoryLabel = (d: string) => t(`certCreate.directories.${d}`);
  return (
    <QuickCreate<AccountForm>
      title={t("certCreate.account.title")}
      openLabel={t("certs.account.open")}
      open={open}
      onOpenChange={onOpenChange}
      initial={() => initialAccount(all())}
      fields={(v, set) => {
        const eab = more || !v.directory.startsWith("letsencrypt");
        return (
          <div className={FIELDS}>
            <Field id="account-name" label={t("common.name")} help={t("certCreate.help.name")}>
              {(a11y) => (
                <Input
                  id="account-name"
                  autoComplete="off"
                  value={v.name}
                  onFocus={(e) => e.target.select()}
                  onChange={(e) => set({ name: e.target.value, nameAuto: false })}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id="account-email"
              label={t("certCreate.account.email")}
              help={t("certCreate.help.email")}
            >
              {(a11y) => (
                <Input
                  id="account-email"
                  type="email"
                  autoComplete="off"
                  value={v.email}
                  onChange={(e) => set({ email: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            {v.directory === "custom" && (
              <Field
                id="account-url"
                label={t("certCreate.account.url")}
                help={t("certCreate.help.url")}
              >
                {(a11y) => (
                  <Input
                    id="account-url"
                    autoComplete="off"
                    placeholder="https://ca.example.com/acme/directory"
                    value={v.url}
                    onChange={(e) => set({ url: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            )}
            {eab && (
              <>
                <Field
                  id="account-kid"
                  label={t("certCreate.account.kid")}
                  help={t("certCreate.help.kid")}
                >
                  {(a11y) => (
                    <Input
                      id="account-kid"
                      autoComplete="off"
                      value={v.kid}
                      onChange={(e) => set({ kid: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
                <Field
                  id="account-hmac"
                  label={t("certCreate.account.hmac")}
                  help={t("certCreate.help.hmac")}
                >
                  {(a11y) => (
                    <Input
                      id="account-hmac"
                      type="password"
                      autoComplete="off"
                      value={v.hmac}
                      onChange={(e) => set({ hmac: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
              </>
            )}
            {more && (
              <Field
                id="account-ca"
                label={t("certCreate.account.ca")}
                help={t("certCreate.help.caHint")}
              >
                {(a11y) => (
                  <textarea
                    id="account-ca"
                    rows={3}
                    spellCheck={false}
                    autoComplete="off"
                    value={v.ca}
                    onChange={(e) => set({ ca: e.target.value })}
                    className={TEXTAREA}
                    {...a11y}
                  />
                )}
              </Field>
            )}
            <div className="col-span-full">
              <Check id="account-tos" checked={v.tos} onChange={(tos) => set({ tos })}>
                {t("certCreate.account.tos", { ca: directoryLabel(v.directory) })}
              </Check>
            </div>
          </div>
        );
      }}
      chips={(v, set) => [
        {
          id: "directory",
          label: t("certCreate.account.directory"),
          value: directoryLabel(v.directory),
          why: v.directory === "letsencrypt" ? t("certCreate.account.why.directory") : undefined,
          field: (
            <Field
              id="account-directory"
              label={t("certCreate.account.directory")}
              help={t("certCreate.help.directory")}
              info="certs.directory"
            >
              {(a11y) => (
                <NativeSelect
                  id="account-directory"
                  className="w-full"
                  value={v.directory}
                  onChange={(e) => {
                    const directory = e.target.value;
                    set({
                      directory,
                      ...(v.nameAuto && { name: uniqueName(BASE[directory] ?? "acme", all()) }),
                    });
                  }}
                  {...a11y}
                >
                  {[...DIRECTORIES, "custom"].map((d) => (
                    <NativeSelectOption key={d} value={d}>
                      {directoryLabel(d)}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          ),
        },
      ]}
      problem={(v) => {
        const error = accountError(v);
        return error && t(error);
      }}
      onMore={() => setMore((m) => !m)}
      onCreate={async (v) => {
        await call(api.POST("/acme-accounts", { body: accountRequest(v) }));
        await refreshCerts(queryClient);
        made.current.push(v.name);
        setMore(false);
        onCreated?.(v.name);
        return t("certCreate.account.created", { name: v.name });
      }}
    />
  );
}
