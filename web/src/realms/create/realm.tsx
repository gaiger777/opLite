// 영역 작성기 서랍(만들기 개편 CX-5, 설계 §10 줄 18·§4.8): 만들기와 고치기가 같은 작성기다. 패널은 종류 카드(LDAP·OIDC·SAML, 만들 때만)·
// 이름·연결(OIDC 되돌림 주소 복사 그대로)·바인드(클라이언트 비밀)·사용자 찾기(고급 — 기본값이면 "자동")·TLS·시간·그룹 → 역할 행·
// 기본 역할. SAML은 바인드·TLS 대신 IdP에 등록할 값 패널이 있다. 값 꼴·검사·요청은 지금 폼 그대로(`realms.ts`의 `RealmForm`·`checkForm`·`requestOf` — 바이트 같음).
import { Plus, X } from "lucide-react";
import { type ReactNode, useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import type { Role } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { CopyButton } from "@/components/CopyButton";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceCards, ChoiceList, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { Problem } from "@/composer/problems";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import {
  checkForm,
  DEFAULT_GROUP_ATTR,
  DEFAULT_GROUPS_CLAIM,
  DEFAULT_SCOPES,
  DEFAULT_TIMEOUT_SECS,
  DEFAULT_USER_FILTER,
  DEFAULT_USERNAME_CLAIM,
  emptyForm,
  formOf,
  type GroupRow,
  type RealmForm,
  type RealmRequest,
  type RealmView,
  redirectUri,
  requestOf,
  samlUrl,
} from "@/realms/realms";

const ROLES: readonly Role[] = ["admin", "operator", "auditor", "viewer"];

interface RealmWorld {
  /** 있는 영역 이름(만들 때) */
  taken: readonly string[];
  /** 고칠 영역 */
  realm: RealmView | null;
}

type Picker = PickerProps<RealmForm, RealmWorld>;

/** 검사 오류 키 → 패널·칸 */
const PLACE: Record<string, [panel: string, field: string]> = {
  name: ["name", "realm-name"],
  url: ["connection", "realm-url"],
  baseDn: ["connection", "realm-base-dn"],
  issuer: ["connection", "realm-issuer"],
  clientId: ["connection", "realm-client-id"],
  idpEntityId: ["connection", "realm-idp-entity-id"],
  ssoUrl: ["connection", "realm-sso-url"],
  certificates: ["connection", "realm-certificates"],
  bindDn: ["bind", "realm-bind-dn"],
  bindPassword: ["bind", "realm-bind-password"],
  clientSecret: ["bind", "realm-client-secret"],
  userFilter: ["search", "realm-user-filter"],
  groupAttr: ["search", "realm-group-attr"],
  scopes: ["search", "realm-scopes"],
  usernameClaim: ["search", "realm-username-claim"],
  groupsClaim: ["search", "realm-groups-claim"],
  groupsAttribute: ["search", "realm-groups-attribute"],
  timeout: ["tls", "realm-timeout"],
};

const errorsOf = (v: RealmForm, w: RealmWorld) =>
  checkForm(v, w.realm ? null : [...w.taken], w.realm);

/** 고르기 창의 칸 오류: 만들기를 누르기 전에는 아직 비운 칸의 것을 감춘다(처음 연 창이 빨갛지 않게) */
function fieldErrors(v: RealmForm, w: RealmWorld, tried = false) {
  const errors = errorsOf(v, w);
  if (tried) {
    return errors;
  }
  const blank = (key: string) => {
    const row = /^group-(\d+)$/.exec(key);
    const value = row ? v.groups[Number(row[1])]?.group : v[key as keyof RealmForm];
    return typeof value === "string" && value.trim() === "";
  };
  return Object.fromEntries(Object.entries(errors).filter(([key]) => !blank(key)));
}

/** 지금 폼 검사(`checkForm`)를 패널의 문제로 */
export function realmProblems(v: RealmForm, w: RealmWorld): Problem[] {
  return Object.entries(errorsOf(v, w)).map(([key, message]) => {
    const row = /^group-(\d+)$/.exec(key);
    const [at, field] = row ? ["groups", `realm-group-${row[1]}`] : PLACE[key]!;
    return { at, key: message, level: "error", source: "browser", field };
  });
}

/** 요청 보기에서 비밀을 가린다 */
export function maskRealm(req: RealmRequest): RealmRequest {
  const backend = { ...req.backend } as Record<string, unknown>;
  for (const key of ["bind_password", "client_secret"]) {
    if (typeof backend[key] === "string" && backend[key] !== "") {
      backend[key] = "••••••";
    }
  }
  return { ...req, backend: backend as RealmRequest["backend"] };
}

/**
 * 작은 폼(고친 칸만 들고 있다가 적용·Enter에 넣는다 — 목록으로 보기에서 다른 패널의 값을 덮지 않게). 칸 오류는 지금 값의 검사.
 */
function FormPicker({
  v,
  ctx,
  choose,
  tried,
  children,
}: Picker & {
  children(
    f: RealmForm,
    change: (part: Partial<RealmForm>) => void,
    errors: Record<string, string>,
  ): ReactNode;
}) {
  const [changes, setChanges] = useState<Partial<RealmForm>>({});
  const f = { ...v, ...changes };
  return (
    <PickerForm onApply={() => choose(f)}>
      {children(
        f,
        (part) => setChanges((c) => ({ ...c, ...part })),
        fieldErrors(v, ctx.world, tried),
      )}
    </PickerForm>
  );
}

function TextField({
  id,
  label,
  value,
  error,
  help,
  info,
  readOnly,
  onChange,
}: {
  id: string;
  label: string;
  value: string;
  error?: string;
  help?: string;
  info?: string;
  readOnly?: boolean;
  onChange(value: string): void;
}) {
  return (
    <Field id={id} label={label} error={error} help={help} info={info}>
      {(a11y) => (
        <Input
          id={id}
          autoComplete="off"
          spellCheck={false}
          readOnly={readOnly}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          {...a11y}
        />
      )}
    </Field>
  );
}

function AreaField({
  id,
  label,
  value,
  error,
  help,
  rows,
  onChange,
}: {
  id: string;
  label: string;
  value: string;
  error?: string;
  help: string;
  rows: number;
  onChange(value: string): void;
}) {
  return (
    <Field id={id} label={label} error={error} help={help}>
      {(a11y) => (
        <textarea
          id={id}
          rows={rows}
          spellCheck={false}
          autoComplete="off"
          value={value}
          onChange={(e) => onChange(e.target.value)}
          className="w-full min-w-0 rounded-lg border border-input bg-transparent px-2.5 py-1 font-mono text-xs break-all outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30"
          {...a11y}
        />
      )}
    </Field>
  );
}

/** IdP에 옮겨 적을 값(읽기 전용 + 복사) */
function CopyField({
  id,
  label,
  value,
  help,
  copy,
}: {
  id: string;
  label: string;
  value: string;
  help: string;
  copy: string;
}) {
  return (
    <Field id={id} label={label} help={help}>
      {(a11y) => (
        <div className="flex items-center gap-2">
          <Input
            id={id}
            readOnly
            className="font-mono text-xs"
            value={value}
            onFocus={(e) => e.target.select()}
            {...a11y}
          />
          <CopyButton text={value} label={copy} />
        </div>
      )}
    </Field>
  );
}

function SecretField({
  id,
  label,
  value,
  error,
  help,
  disabled,
  onChange,
}: {
  id: string;
  label: string;
  value: string;
  error?: string;
  help: string;
  disabled: boolean;
  onChange(value: string): void;
}) {
  return (
    <Field id={id} label={label} error={error} help={help}>
      {(a11y) => (
        <Input
          id={id}
          type="password"
          autoComplete="new-password"
          disabled={disabled}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          {...a11y}
        />
      )}
    </Field>
  );
}

/** 그룹 → 역할 행(적용·Enter에 넣음) */
function GroupRows({ v, ctx, choose, tried }: Picker) {
  const { t } = useTranslation();
  const [rows, setRows] = useState<GroupRow[]>(() => v.groups.map((g) => ({ ...g })));
  const sso = v.kind !== "ldap";
  // 지금 값의 행 오류(행을 더하거나 빼기 전까지 — 번호가 다른 행을 가리키지 않게)
  const errors = rows.length === v.groups.length ? fieldErrors(v, ctx.world, tried) : {};
  return (
    <PickerForm onApply={() => choose({ ...v, groups: rows })}>
      <p className="text-xs text-muted-foreground">
        {t(sso ? "create.realm.oidcGroupsHint" : "create.realm.groupsHint")}
      </p>
      {rows.map((row, i) => {
        const n = i + 1;
        const error = errors[`group-${i}`];
        const errorId = `realm-group-${i}-error`;
        return (
          <div key={i} className="flex flex-col gap-1">
            <div className="flex items-center gap-2">
              <Input
                id={`realm-group-${i}`}
                className="min-w-0 flex-1"
                aria-label={t("create.realm.groupN", { n })}
                aria-invalid={error ? true : undefined}
                aria-describedby={error ? errorId : undefined}
                spellCheck={false}
                placeholder={sso ? "opl-operators" : "cn=ops,ou=groups,dc=example,dc=com"}
                value={row.group}
                onChange={(e) =>
                  setRows(rows.map((g, j) => (j === i ? { ...g, group: e.target.value } : g)))
                }
              />
              <NativeSelect
                className="min-w-28 shrink-0"
                aria-label={t("create.realm.groupRoleN", { n })}
                value={row.role}
                onChange={(e) =>
                  setRows(
                    rows.map((g, j) => (j === i ? { ...g, role: e.target.value as Role } : g)),
                  )
                }
              >
                {ROLES.map((role) => (
                  <NativeSelectOption key={role} value={role}>
                    {t(`roles.${role}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t("create.realm.removeGroupN", { n })}
                onClick={() => setRows(rows.filter((_, j) => j !== i))}
              >
                <X />
              </Button>
            </div>
            {error && (
              <p id={errorId} className="text-xs text-destructive">
                {t(error)}
              </p>
            )}
          </div>
        );
      })}
      <Button
        type="button"
        variant="outline"
        size="sm"
        className="self-start"
        onClick={() => setRows([...rows, { group: "", role: "viewer" }])}
      >
        <Plus />
        {t("create.realm.addGroup")}
      </Button>
    </PickerForm>
  );
}

const ldapSearchDefault = (v: RealmForm) =>
  v.userFilter === DEFAULT_USER_FILTER && v.groupAttr === DEFAULT_GROUP_ATTR;
const oidcClaimsDefault = (v: RealmForm) =>
  v.scopes === DEFAULT_SCOPES &&
  v.usernameClaim === DEFAULT_USERNAME_CLAIM &&
  v.groupsClaim === DEFAULT_GROUPS_CLAIM;
const samlAttributesDefault = (v: RealmForm) =>
  v.usernameAttribute.trim() === "" && v.groupsAttribute === DEFAULT_GROUPS_CLAIM;
const tlsDefault = (v: RealmForm) =>
  v.caPem.trim() === "" && v.timeout === String(DEFAULT_TIMEOUT_SECS);

function realmSpec(
  t: TFunction,
  realm: RealmView | null,
  seed: RealmForm | null,
  onDone: () => Promise<unknown>,
): ComposerSpec<RealmForm, RealmRequest, RealmWorld> {
  const editing = realm !== null;
  const saml = (v: RealmForm) => v.kind === "saml";
  // 정하지 않은 우리 쪽 entityID의 기본값(영역 id가 들어가 만든 뒤에 안다)
  const spDefault = realm ? `urn:orbivisor:${realm.id}` : "";
  const saved = (realm?.backend.kind === "ldap" && realm.backend.has_bind_password) || false;
  const savedSecret = (realm?.backend.kind === "oidc" && realm.backend.has_client_secret) || false;
  return {
    id: "realm",
    title: (v) =>
      editing
        ? t("create.realm.editTitle", { name: realm.name })
        : t(
            {
              ldap: "realms.createTitle",
              oidc: "create.realm.createOidcTitle",
              saml: "create.realm.createSamlTitle",
            }[v.kind],
          ),
    initial: () => seed ?? (realm ? formOf(realm) : emptyForm()),
    cols: 2,
    panels: [
      {
        id: "kind",
        title: t("realms.kind"),
        required: true,
        wide: true,
        at: { col: 1, row: 1 },
        visible: () => !editing,
        summary: (v) => t(`realms.kinds.${v.kind}`),
        picker: ({ v, choose }) => (
          <ChoiceCards
            label={t("realms.kind")}
            choices={(["ldap", "oidc", "saml"] as const).map((kind) => ({
              id: kind,
              label: t(`realms.kinds.${kind}`),
              description: t(`create.realm.kindLine.${kind}`),
              when: t(`create.realm.kindWhen.${kind}`),
              current: v.kind === kind,
              onChoose: () => choose({ ...v, kind }),
            }))}
          />
        ),
      },
      {
        id: "name",
        title: t("create.realm.name"),
        required: !editing,
        at: { col: editing ? 1 : 2, row: 1, span: editing ? 2 : 1 },
        summary: (v) => [v.name, v.display.trim()].filter(Boolean).join(" — "),
        filled: (v) => v.name !== "",
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) => (
              <>
                <TextField
                  id="realm-name"
                  label={t("common.name")}
                  value={f.name}
                  error={errors.name}
                  help={t("create.realm.nameHelp")}
                  readOnly={editing}
                  onChange={(name) => change({ name })}
                />
                <TextField
                  id="realm-display"
                  label={t("realms.display")}
                  value={f.display}
                  help={t("create.realm.displayHint")}
                  onChange={(display) => change({ display })}
                />
              </>
            )}
          </FormPicker>
        ),
      },
      {
        id: "connection",
        title: t("create.realm.connection"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
        summary: (v) =>
          v.kind === "oidc"
            ? v.issuer.trim()
            : saml(v)
              ? v.metadataXml.trim()
                ? t("create.realm.metadataEntered")
                : v.idpEntityId.trim()
              : v.url.trim(),
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) =>
              f.kind === "saml" ? (
                <>
                  <AreaField
                    id="realm-metadata"
                    label={t("create.realm.metadata")}
                    value={f.metadataXml}
                    help={t(editing ? "create.realm.metadataEdit" : "create.realm.metadataHint")}
                    rows={4}
                    onChange={(metadataXml) => change({ metadataXml })}
                  />
                  {!f.metadataXml.trim() && (
                    <>
                      <TextField
                        id="realm-idp-entity-id"
                        label={t("create.realm.idpEntityId")}
                        value={f.idpEntityId}
                        error={errors.idpEntityId}
                        help={t("create.realm.idpEntityIdHelp")}
                        onChange={(idpEntityId) => change({ idpEntityId })}
                      />
                      <TextField
                        id="realm-sso-url"
                        label={t("create.realm.ssoUrl")}
                        value={f.ssoUrl}
                        error={errors.ssoUrl}
                        help={t("create.realm.ssoUrlHelp")}
                        onChange={(ssoUrl) => change({ ssoUrl })}
                      />
                      <AreaField
                        id="realm-certificates"
                        label={t("create.realm.certificates")}
                        value={f.certificates}
                        error={errors.certificates}
                        help={t("create.realm.certificatesHelp")}
                        rows={4}
                        onChange={(certificates) => change({ certificates })}
                      />
                    </>
                  )}
                </>
              ) : f.kind === "oidc" ? (
                <>
                  <TextField
                    id="realm-issuer"
                    label={t("create.realm.issuer")}
                    value={f.issuer}
                    error={errors.issuer}
                    help={t("create.realm.issuerHint")}
                    onChange={(issuer) => change({ issuer })}
                  />
                  <TextField
                    id="realm-client-id"
                    label={t("create.realm.clientId")}
                    value={f.clientId}
                    error={errors.clientId}
                    help={t("create.realm.clientIdHelp")}
                    onChange={(clientId) => change({ clientId })}
                  />
                  <Field
                    id="realm-redirect-uri"
                    label={t("create.realm.redirectUri")}
                    help={t("create.realm.redirectUriHint")}
                  >
                    {(a11y) => (
                      <div className="flex items-center gap-2">
                        <Input
                          id="realm-redirect-uri"
                          readOnly
                          className="font-mono text-xs"
                          value={redirectUri()}
                          onFocus={(e) => e.target.select()}
                          {...a11y}
                        />
                        <CopyButton
                          text={redirectUri()}
                          label={t("create.realm.copyRedirectUri")}
                        />
                      </div>
                    )}
                  </Field>
                </>
              ) : (
                <>
                  <TextField
                    id="realm-url"
                    label={t("realms.url")}
                    value={f.url}
                    error={errors.url}
                    help={t("create.realm.urlHint")}
                    onChange={(url) => change({ url })}
                  />
                  <TextField
                    id="realm-base-dn"
                    label={t("create.realm.baseDn")}
                    value={f.baseDn}
                    error={errors.baseDn}
                    help={t("create.realm.baseDnHelp")}
                    onChange={(baseDn) => change({ baseDn })}
                  />
                </>
              )
            }
          </FormPicker>
        ),
      },
      {
        id: "sp",
        title: t("create.realm.sp"),
        at: { col: 2, row: 2 },
        wide: true,
        visible: saml,
        summary: (v) => v.spEntityId.trim() || spDefault || t("create.realm.spDefault"),
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change) => (
              <>
                <TextField
                  id="realm-sp-entity-id"
                  label={t("create.realm.spEntityId")}
                  value={f.spEntityId}
                  help={
                    spDefault
                      ? t("create.realm.spEntityIdSaved", { id: spDefault })
                      : t("create.realm.spEntityIdHelp")
                  }
                  onChange={(spEntityId) => change({ spEntityId })}
                />
                {f.name && (
                  <>
                    <CopyField
                      id="realm-acs-url"
                      label={t("create.realm.acsUrl")}
                      value={samlUrl(f.name, "acs")}
                      help={t("create.realm.acsUrlHelp")}
                      copy={t("create.realm.copyAcsUrl")}
                    />
                    <CopyField
                      id="realm-metadata-url"
                      label={t("create.realm.spMetadataUrl")}
                      value={samlUrl(f.name, "metadata")}
                      help={t("create.realm.spMetadataUrlHelp")}
                      copy={t("create.realm.copySpMetadataUrl")}
                    />
                  </>
                )}
              </>
            )}
          </FormPicker>
        ),
      },
      {
        id: "bind",
        title: t("create.realm.bind"),
        at: { col: 2, row: 2 },
        wide: true,
        visible: (v) => !saml(v),
        summary: (v) =>
          v.kind === "oidc"
            ? v.clearClientSecret
              ? t("create.realm.publicClient")
              : v.clientSecret
                ? t("create.realm.secretEntered")
                : savedSecret
                  ? t("create.realm.secretSaved")
                  : t("create.realm.publicClient")
            : v.bindDn.trim() || t("create.realm.anonymous"),
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) =>
              f.kind === "oidc" ? (
                <>
                  <SecretField
                    id="realm-client-secret"
                    label={t("create.realm.clientSecret")}
                    value={f.clientSecret}
                    error={errors.clientSecret}
                    help={t(
                      savedSecret
                        ? "create.realm.clientSecretSaved"
                        : "create.realm.clientSecretHint",
                    )}
                    disabled={f.clearClientSecret}
                    onChange={(clientSecret) => change({ clientSecret })}
                  />
                  {savedSecret && (
                    <div className="flex items-center gap-2">
                      <Checkbox
                        id="realm-clear-secret"
                        checked={f.clearClientSecret}
                        onCheckedChange={(on) => change({ clearClientSecret: on === true })}
                      />
                      <Label htmlFor="realm-clear-secret">
                        {t("create.realm.clearClientSecret")}
                      </Label>
                    </div>
                  )}
                </>
              ) : (
                <>
                  <TextField
                    id="realm-bind-dn"
                    label={t("create.realm.bindDn")}
                    value={f.bindDn}
                    error={errors.bindDn}
                    help={t("create.realm.bindDnHint")}
                    onChange={(bindDn) => change({ bindDn })}
                  />
                  <SecretField
                    id="realm-bind-password"
                    label={t("create.realm.bindPassword")}
                    value={f.bindPassword}
                    error={errors.bindPassword}
                    help={
                      saved
                        ? t("create.realm.bindPasswordSaved")
                        : t("create.realm.bindPasswordHelp")
                    }
                    disabled={f.clearBindPassword}
                    onChange={(bindPassword) => change({ bindPassword })}
                  />
                  {saved && (
                    <div className="flex items-center gap-2">
                      <Checkbox
                        id="realm-clear-password"
                        checked={f.clearBindPassword}
                        onCheckedChange={(on) => change({ clearBindPassword: on === true })}
                      />
                      <Label htmlFor="realm-clear-password">
                        {t("create.realm.clearBindPassword")}
                      </Label>
                    </div>
                  )}
                </>
              )
            }
          </FormPicker>
        ),
      },
      {
        id: "search",
        title: t("create.realm.search"),
        at: { col: 1, row: 3 },
        wide: true,
        summary: (v) =>
          v.kind === "oidc"
            ? `${v.usernameClaim.trim()} · ${v.groupsClaim.trim()}`
            : saml(v)
              ? `${v.usernameAttribute.trim() || "NameID"} · ${v.groupsAttribute.trim()}`
              : `${v.userFilter.trim()} · ${v.groupAttr.trim()}`,
        auto: (v) =>
          (
            v.kind === "oidc"
              ? oidcClaimsDefault(v)
              : saml(v)
                ? samlAttributesDefault(v)
                : ldapSearchDefault(v)
          )
            ? t("create.realm.defaults")
            : null,
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) =>
              f.kind === "saml" ? (
                <>
                  <TextField
                    id="realm-username-attribute"
                    label={t("create.realm.usernameAttribute")}
                    value={f.usernameAttribute}
                    help={t("create.realm.usernameAttributeHelp")}
                    onChange={(usernameAttribute) => change({ usernameAttribute })}
                  />
                  <TextField
                    id="realm-groups-attribute"
                    label={t("create.realm.groupsAttribute")}
                    value={f.groupsAttribute}
                    error={errors.groupsAttribute}
                    help={t("create.realm.groupsAttributeHelp")}
                    onChange={(groupsAttribute) => change({ groupsAttribute })}
                  />
                </>
              ) : f.kind === "oidc" ? (
                <>
                  <TextField
                    id="realm-scopes"
                    label={t("create.realm.scopes")}
                    value={f.scopes}
                    error={errors.scopes}
                    help={t("create.realm.scopesHint")}
                    onChange={(scopes) => change({ scopes })}
                  />
                  <TextField
                    id="realm-username-claim"
                    label={t("create.realm.usernameClaim")}
                    value={f.usernameClaim}
                    error={errors.usernameClaim}
                    help={t("create.realm.usernameClaimHelp")}
                    onChange={(usernameClaim) => change({ usernameClaim })}
                  />
                  <TextField
                    id="realm-groups-claim"
                    label={t("create.realm.groupsClaim")}
                    value={f.groupsClaim}
                    error={errors.groupsClaim}
                    help={t("create.realm.groupsClaimHint")}
                    onChange={(groupsClaim) => change({ groupsClaim })}
                  />
                </>
              ) : (
                <>
                  <TextField
                    id="realm-user-filter"
                    label={t("create.realm.userFilter")}
                    value={f.userFilter}
                    error={errors.userFilter}
                    help={t("create.realm.userFilterHint")}
                    info="create.realm.userFilter"
                    onChange={(userFilter) => change({ userFilter })}
                  />
                  <TextField
                    id="realm-group-attr"
                    label={t("create.realm.groupAttr")}
                    value={f.groupAttr}
                    error={errors.groupAttr}
                    help={t("create.realm.groupAttrHelp")}
                    onChange={(groupAttr) => change({ groupAttr })}
                  />
                </>
              )
            }
          </FormPicker>
        ),
      },
      {
        id: "tls",
        title: t("create.realm.tls"),
        visible: (v) => !saml(v),
        at: { col: 2, row: 3 },
        wide: true,
        summary: (v) =>
          t(v.caPem.trim() ? "create.realm.tlsCa" : "create.realm.tlsSystem", {
            secs: v.timeout,
          }),
        auto: (v) => (tlsDefault(v) ? t("create.realm.defaults") : null),
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) => (
              <>
                <Field
                  id="realm-ca"
                  label={t("create.realm.caPem")}
                  help={t(
                    f.kind === "oidc" ? "create.realm.oidcCaPemHint" : "create.realm.caPemHint",
                  )}
                >
                  {(a11y) => (
                    <textarea
                      id="realm-ca"
                      rows={3}
                      spellCheck={false}
                      autoComplete="off"
                      value={f.caPem}
                      onChange={(e) => change({ caPem: e.target.value })}
                      className="w-full min-w-0 rounded-lg border border-input bg-transparent px-2.5 py-1 font-mono text-xs break-all outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30"
                      {...a11y}
                    />
                  )}
                </Field>
                <Field
                  id="realm-timeout"
                  label={t("create.realm.timeout")}
                  error={errors.timeout}
                  help={t("create.realm.timeoutHelp")}
                >
                  {(a11y) => (
                    <Input
                      id="realm-timeout"
                      inputMode="numeric"
                      value={f.timeout}
                      onChange={(e) => change({ timeout: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
              </>
            )}
          </FormPicker>
        ),
      },
      {
        id: "groups",
        title: t("create.realm.groups"),
        at: { col: 1, row: 4 },
        wide: true,
        summary: (v) =>
          v.groups.length === 0 ? "" : t("create.realm.groupCount", { count: v.groups.length }),
        picker: (p) => <GroupRows {...p} />,
      },
      {
        id: "defaultRole",
        title: t("create.realm.defaultRole"),
        at: { col: 2, row: 4 },
        summary: (v) =>
          v.defaultRole ? t(`roles.${v.defaultRole}`) : t("create.realm.noDefaultRole"),
        picker: ({ v, choose }) => (
          <ChoiceList
            label={t("create.realm.defaultRole")}
            choices={(["", ...ROLES] as const).map((role) => ({
              id: role || "none",
              label: role ? t(`roles.${role}`) : t("create.realm.noDefaultRole"),
              detail: role ? undefined : t("create.realm.defaultRoleHelp"),
              current: v.defaultRole === role,
              onChoose: () => choose({ ...v, defaultRole: role }),
            }))}
          />
        ),
      },
    ],
    links: [
      { from: "connection", to: "bind" },
      { from: "connection", to: "sp" },
      { from: "groups", to: "defaultRole" },
    ],
    problems: (v, ctx) => realmProblems(v, ctx.world),
    request: (v) => requestOf(v, editing),
    mask: maskRealm,
    submit: async (body) => {
      if (realm) {
        await call(
          api.PUT("/realms/{key}", {
            params: { path: { key: realm.name }, header: { "If-Match": realm.revision } },
            body,
          }),
        );
        toast.success(t("create.realm.saved", { name: realm.name }));
      } else {
        await call(api.POST("/realms", { body }));
        toast.success(t("create.realm.created", { name: body.name }));
      }
      await onDone();
      return { name: realm?.name ?? body.name ?? "" };
    },
    sentence: (v) =>
      t("create.realm.sentence", {
        kind: t(`realms.kinds.${v.kind}`),
        name: v.name || "…",
        count: v.groups.length,
      }),
  };
}

export function RealmComposer({
  realm,
  seed,
  taken,
  onClose,
  onDone,
}: {
  /** 고칠 영역(없으면 만들기) */
  realm: RealmView | null;
  /** 만들기의 첫 값(비슷하게 만들기) */
  seed?: RealmForm;
  taken: readonly string[];
  onClose(): void;
  onDone(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  // 작성기는 처음 값을 한 번 셈하므로 흐름 계약은 고정해 둔다
  const [spec] = useState(() => realmSpec(t, realm, seed ?? null, onDone));
  const ctx = useMemo<CreateCtx<RealmWorld>>(
    () => ({ world: { taken, realm }, perms, folder: "", ready: true }),
    [taken, realm, perms],
  );
  return <Composer spec={spec} ctx={ctx} as="sheet" edit={realm !== null} onClose={onClose} />;
}
