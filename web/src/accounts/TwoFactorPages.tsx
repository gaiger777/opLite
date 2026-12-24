// 설정 › 2단계 인증(누구나 자기 것)과 설정 › 보안(2FA 정책, admin) — 계획 62 설계 §10·§13 웹.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Trash2 } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import {
  PasskeySetup,
  type Proof,
  type Prove,
  RecoveryCodes,
  TotpSetup,
} from "@/accounts/TwoFactorSetup";
import {
  LoginNoticeCard,
  PasswordPolicyCard,
  SessionPolicyCard,
} from "@/accounts/LoginPolicyCards";
import { TokenPolicyCard } from "@/accounts/TokenPolicyCard";
import { passkeysSupported } from "@/accounts/webauthn";
import { api, call } from "@/api/client";
import { useSettings } from "@/api/live";
import type { Role } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { formatDate } from "@/lib/format";
import { SaveBar, SettingsDraftProvider, useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

const TWO_FACTOR_KEY = ["2fa"] as const;

/**
 * 본인 확인: 인증 앱·복구 코드, 또는 로컬 비밀번호(외부 사용자는 코드만). 빼기·다시 만들기와, 요소가 있을 때의
 * 요소 더하기가 쓴다.
 * `run`이 실패하면 창에 오류를 보인다.
 */
function ProofDialog({
  title,
  submitLabel,
  destructive,
  onClose,
  run,
}: {
  title: string;
  submitLabel: string;
  destructive?: boolean;
  onClose(): void;
  run(proof: Proof): Promise<void>;
}) {
  const { t } = useTranslation();
  const me = usePrincipal();
  const local = !me.name.includes("@");
  const [code, setCode] = useState("");
  const [password, setPassword] = useState("");
  return (
    <FormDialog
      title={title}
      description={t(local ? "twoFactor.proofHint" : "twoFactor.proofHintCode")}
      submitLabel={submitLabel}
      destructive={destructive}
      submitDisabled={!code.trim() && !password}
      onClose={onClose}
      onSubmit={() => run(code.trim() ? { code: code.trim() } : { password })}
    >
      <Field
        id="proof-code"
        label={t("twoFactor.codeOrRecovery")}
        help={t("help.twoFactor.proofCode")}
      >
        {(a11y) => (
          <Input
            id="proof-code"
            autoComplete="one-time-code"
            value={code}
            onChange={(e) => setCode(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      {local && (
        <Field
          id="proof-password"
          label={t("twoFactor.orPassword")}
          help={t("help.twoFactor.proofPassword")}
        >
          {(a11y) => (
            <Input
              id="proof-password"
              type="password"
              autoComplete="current-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      )}
    </FormDialog>
  );
}

type Dialog =
  | { kind: "disable" }
  | { kind: "regenerate" }
  | { kind: "passkey"; id: string; name: string }
  | { kind: "add"; title: string; send(proof: Proof): Promise<void> };

/** 설정 › 2단계 인증: 인증 앱·복구 코드·패스키 */
export function AccountPage() {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const status = useQuery({
    queryKey: TWO_FACTOR_KEY,
    queryFn: () => call(api.GET("/auth/2fa")),
  });
  const [codes, setCodes] = useState<string[] | null>(null);
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const titleId = useId();
  const changed = () => queryClient.invalidateQueries({ queryKey: TWO_FACTOR_KEY });
  const gotCodes = async (got: string[]) => {
    await changed();
    if (got.length > 0) {
      setCodes(got);
    } else {
      toast.success(t("twoFactor.saved"));
    }
  };

  if (!status.data) {
    return <ListPending error={status.error} />;
  }
  const s = status.data;
  // 이미 요소가 있으면 더하기 전에 본인 확인(서버 `proof_required`)
  const prove: Prove | undefined =
    s.totp || s.passkeys.length > 0
      ? (title, send) => setDialog({ kind: "add", title, send })
      : undefined;
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id={titleId}
        nav="/settings/account"
        help="account"
        intro={t("help.account.intro")}
        actions={s.required && <Badge variant="secondary">{t("twoFactor.required")}</Badge>}
      />
      {!s.available && (
        <p role="status" className="text-sm text-warning-fg">
          {t("twoFactor.unavailable")}
        </p>
      )}
      {codes && (
        <Card>
          <CardContent className="pt-6">
            <RecoveryCodes codes={codes} onDone={() => setCodes(null)} />
          </CardContent>
        </Card>
      )}
      <Card>
        <CardHeader>
          <CardTitle>
            <h2>{t("twoFactor.app")}</h2>
          </CardTitle>
        </CardHeader>
        <CardContent className="flex flex-col gap-3">
          <p className="text-sm">{t(s.totp ? "twoFactor.appOn" : "twoFactor.appOff")}</p>
          {s.available && !s.totp && (
            <TotpSetup onDone={(got) => void gotCodes(got)} prove={prove} />
          )}
          {s.available && s.totp && (
            <div>
              <Button variant="outline" onClick={() => setDialog({ kind: "disable" })}>
                {t("twoFactor.disableApp")}
              </Button>
            </div>
          )}
        </CardContent>
      </Card>
      <Card>
        <CardHeader>
          <CardTitle>
            <h2>{t("twoFactor.recoveryTitle")}</h2>
          </CardTitle>
        </CardHeader>
        <CardContent className="flex flex-col gap-3">
          <p className="text-sm">{t("twoFactor.recoveryLeft", { count: s.recovery_codes })}</p>
          {s.available && (s.totp || s.passkeys.length > 0) && (
            <div>
              <Button variant="outline" onClick={() => setDialog({ kind: "regenerate" })}>
                {t("twoFactor.regenerate")}
              </Button>
            </div>
          )}
        </CardContent>
      </Card>
      <Card>
        <CardHeader>
          <CardTitle>
            <h2>{t("twoFactor.passkeys")}</h2>
          </CardTitle>
        </CardHeader>
        <CardContent className="flex flex-col gap-3">
          {s.passkeys.length > 0 && (
            <ul className="flex flex-col gap-1 text-sm">
              {s.passkeys.map((p) => (
                <li key={p.id} className="flex items-center justify-between gap-2">
                  <span>
                    <span className="font-medium">{p.name}</span>
                    <span className="ml-2 text-xs text-muted-foreground">
                      {p.rp_id} · {formatDate(new Date(p.created_at * 1000), i18n.language)}
                    </span>
                  </span>
                  {s.available && (
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t("common.deleteNamed", { name: p.name })}
                      onClick={() => setDialog({ kind: "passkey", id: p.id, name: p.name })}
                    >
                      <Trash2 />
                    </Button>
                  )}
                </li>
              ))}
            </ul>
          )}
          {!s.rp_id ? (
            // IP 주소 접속에서는 브라우저가 WebAuthn을 막는다(설계 §10.1).
            <p className="text-sm text-muted-foreground">{t("twoFactor.passkeyIp")}</p>
          ) : !passkeysSupported() ? (
            <p className="text-sm text-muted-foreground">{t("twoFactor.passkeyBrowser")}</p>
          ) : (
            s.available && <PasskeySetup onDone={(got) => void gotCodes(got)} prove={prove} />
          )}
        </CardContent>
      </Card>
      {dialog?.kind === "disable" && (
        <ProofDialog
          title={t("twoFactor.disableApp")}
          submitLabel={t("twoFactor.disable")}
          destructive
          onClose={() => setDialog(null)}
          run={async (proof) => {
            await call(api.DELETE("/auth/2fa/totp", { body: proof }));
            toast.success(t("twoFactor.appDisabled"));
            await changed();
          }}
        />
      )}
      {dialog?.kind === "add" && (
        <ProofDialog
          title={dialog.title}
          submitLabel={t("twoFactor.confirm")}
          onClose={() => setDialog(null)}
          run={dialog.send}
        />
      )}
      {dialog?.kind === "regenerate" && (
        <ProofDialog
          title={t("twoFactor.regenerate")}
          submitLabel={t("twoFactor.regenerate")}
          onClose={() => setDialog(null)}
          run={async (proof) => {
            const result = await call(api.POST("/auth/2fa/recovery", { body: proof }));
            await gotCodes(result.codes);
          }}
        />
      )}
      {dialog?.kind === "passkey" && (
        <ProofDialog
          title={t("twoFactor.removePasskey", { name: dialog.name })}
          submitLabel={t("common.delete")}
          destructive
          onClose={() => setDialog(null)}
          run={async (proof) => {
            await call(
              api.DELETE("/auth/2fa/webauthn/{id}", {
                params: { path: { id: dialog.id } },
                body: proof,
              }),
            );
            toast.success(t("twoFactor.passkeyRemoved", { name: dialog.name }));
            await changed();
          }}
        />
      )}
    </div>
  );
}

const POLICY_ROLES: readonly Role[] = ["admin", "operator", "auditor", "viewer", "none"];

/** 설정 › 보안: 2단계 인증 정책(전역 역할·영역, 패스키 RP ID) */
export function SecurityPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const settings = useSettings();
  if (!admin) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader nav="/settings/security" help="security" intro={t("help.security.intro")} />
        <p className="text-sm text-muted-foreground">{t("users.adminOnly")}</p>
      </div>
    );
  }
  return (
    <SettingsDraftProvider>
      <div className="flex flex-col gap-3.5">
        <PageHeader nav="/settings/security" help="security" intro={t("help.security.intro")} />
        {!settings.data ? (
          <ListPending error={settings.error} />
        ) : (
          // 저장된 정책이 바뀌면(watch) 줄을 새로 연다. 다른 설정(원격 측정·HA …)이 바뀐 것으로는 고치던 값을 버리지 않는다.
          <>
            <PolicyCard
              key={JSON.stringify(settings.data.spec.two_factor ?? null)}
              policy={settings.data.spec.two_factor ?? null}
            />
            {/* API 토큰 정책(계획 122) */}
            <TokenPolicyCard
              key={JSON.stringify(settings.data.spec.api_tokens ?? null)}
              saved={settings.data.spec.api_tokens ?? null}
            />
            {/* 로그인 정책(계획 127) */}
            <PasswordPolicyCard
              key={`pw${JSON.stringify(settings.data.spec.passwords ?? null)}`}
              saved={settings.data.spec.passwords ?? null}
            />
            <SessionPolicyCard
              key={`se${JSON.stringify(settings.data.spec.sessions ?? null)}`}
              saved={settings.data.spec.sessions ?? null}
            />
            <LoginNoticeCard
              key={`ln${JSON.stringify(settings.data.spec.login_notice ?? null)}`}
              saved={settings.data.spec.login_notice ?? null}
            />
          </>
        )}
        <SaveBar />
      </div>
    </SettingsDraftProvider>
  );
}

type Policy = { roles?: Role[]; realms?: string[]; rp_id?: string } | null;

/**
 * 2단계 인증 정책 카드(계획 85-7 — 설정 틀의 줄 + 저장 막대): 역할 · 로그인 방식 · 패스키 도메인 줄, "바꾸기"로 펴고 저장 막대가
 * 저장한다. 보내는 본문은 전과 같다(`two_factor` 통째 — 역할은 정한 차례, 영역은 고른 차례).
 */
function PolicyCard({ policy }: { policy: Policy }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const busy = useSettingsBusy();
  const realms = useQuery({
    queryKey: ["realms"],
    queryFn: () => call(api.GET("/realms")),
    select: (list) => list.items,
  });
  const savedRoles = policy?.roles ?? [];
  const savedRealms = policy?.realms ?? [];
  const savedRp = policy?.rp_id ?? "";
  const [roles, setRoles] = useState<ReadonlySet<string>>(() => new Set(savedRoles));
  const [realmSet, setRealmSet] = useState<ReadonlySet<string>>(() => new Set(savedRealms));
  const [rpId, setRpId] = useState(savedRp);
  const [open, setOpen] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // OIDC 영역은 IdP가 MFA를 맡는다(서버도 400).
  const known = [
    "local",
    ...(realms.data ?? []).filter((r) => r.backend.kind === "ldap").map((r) => r.name),
  ];
  // 정책에 남은 지운 영역도 보인다: 서버가 모르는 영역을 400으로 막으니 여기서 끌 수 있어야 한다(리뷰 2).
  const existing = new Set(["local", ...(realms.data ?? []).map((r) => r.name)]);
  const gone = realms.isSuccess ? savedRealms.filter((r) => !existing.has(r)) : [];
  const realmNames = [...known, ...gone];
  const realmLabel = (realm: string) =>
    realm === "local"
      ? t("login.localRealm")
      : gone.includes(realm)
        ? t("common.deletedName", { name: realm })
        : realm;
  const flip = (set: ReadonlySet<string>, value: string, on: boolean) => {
    const next = new Set(set);
    if (on) {
      next.add(value);
    } else {
      next.delete(value);
    }
    return next;
  };
  const sameSet = (a: ReadonlySet<string>, b: readonly string[]) =>
    a.size === b.length && b.every((x) => a.has(x));
  const title = t("settingsUi.security.title");
  const changes = [
    !sameSet(roles, savedRoles) && t("twoFactor.policyRoles"),
    !sameSet(realmSet, savedRealms) && t("twoFactor.policyRealms"),
    rpId.trim() !== savedRp && t("twoFactor.rpId"),
  ].filter((c): c is string => !!c);

  useSaveUnit({
    id: "two-factor",
    order: 1,
    title,
    changes,
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, {
          two_factor: {
            roles: POLICY_ROLES.filter((r) => roles.has(r)),
            realms: [...realmSet],
            ...(rpId.trim() && { rp_id: rpId.trim() }),
          },
        });
        setOpen(null);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setRoles(new Set(savedRoles));
      setRealmSet(new Set(savedRealms));
      setRpId(savedRp);
      setError(null);
    },
  });

  const none = t("settingsUi.security.none");
  const toggle = (id: string) => (next: boolean) => setOpen(next ? id : null);
  return (
    <SettingsCard
      id="two-factor"
      title={title}
      sub={t("settingsUi.allNodes")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="policy-roles"
        name={t("twoFactor.policyRoles")}
        description={t("settingsUi.security.rolesShort")}
        value={
          POLICY_ROLES.filter((r) => roles.has(r))
            .map((r) => t(`roles.${r}`))
            .join(", ") || none
        }
        badge={roles.size === 0 ? "default" : undefined}
        canChange
        open={open === "roles"}
        onOpenChange={toggle("roles")}
      >
        <fieldset disabled={busy} className="flex flex-wrap gap-x-5 gap-y-2">
          <legend className="sr-only">{t("twoFactor.policyRoles")}</legend>
          {POLICY_ROLES.map((role) => (
            <div key={role} className="flex items-center gap-2">
              <Checkbox
                id={`policy-role-${role}`}
                checked={roles.has(role)}
                onCheckedChange={(v) => setRoles(flip(roles, role, v === true))}
              />
              <Label htmlFor={`policy-role-${role}`}>{t(`roles.${role}`)}</Label>
            </div>
          ))}
        </fieldset>
      </SettingRow>
      <SettingRow
        id="policy-realms"
        name={t("twoFactor.policyRealms")}
        description={t("settingsUi.security.realmsShort")}
        value={[...realmSet].map(realmLabel).join(", ") || none}
        badge={realmSet.size === 0 ? "default" : undefined}
        canChange
        open={open === "realms"}
        onOpenChange={toggle("realms")}
      >
        <fieldset disabled={busy} className="flex flex-wrap gap-x-5 gap-y-2">
          <legend className="sr-only">{t("twoFactor.policyRealms")}</legend>
          {realmNames.map((realm) => (
            <div key={realm} className="flex items-center gap-2">
              <Checkbox
                id={`policy-realm-${realm}`}
                checked={realmSet.has(realm)}
                onCheckedChange={(v) => setRealmSet(flip(realmSet, realm, v === true))}
              />
              <Label htmlFor={`policy-realm-${realm}`}>{realmLabel(realm)}</Label>
            </div>
          ))}
        </fieldset>
      </SettingRow>
      <SettingRow
        id="policy-rp"
        name={t("twoFactor.rpId")}
        description={t("settingsUi.security.rpShort")}
        value={rpId.trim() || t("settingsUi.security.rpAuto")}
        badge={rpId.trim() === "" ? "default" : undefined}
        canChange
        open={open === "rp"}
        onOpenChange={toggle("rp")}
      >
        <Field id="policy-rp" label={t("twoFactor.rpId")} help={t("twoFactor.rpIdHint")}>
          {(a11y) => (
            <Input
              id="policy-rp"
              className="w-72 max-w-full"
              placeholder="opl.example.com"
              value={rpId}
              disabled={busy}
              onChange={(e) => setRpId(e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      </SettingRow>
    </SettingsCard>
  );
}
