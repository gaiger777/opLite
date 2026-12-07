// 알림 대상 작성기 서랍(만들기 개편 CX-7, 설계 §10 줄 28): 만들기와 고치기가 같은 작성기다. 패널은 종류 카드(웹훅·메일, 만들 때만)·
// 이름 — 메일은 서버(호스트·포트·TLS)·로그인·주소, 웹훅은 보낼 곳(URL·형식)·토큰(ntfy·Gotify)·헤더·TLS. 값 꼴·검사·요청은 지금
// 것 그대로(`targets.ts`의 `TargetForm`·`checkTargetForm`·`targetRequestOf` — 바이트 같음). 요청 보기는 비밀을 가린다.
// 경보 규칙 작성기의 알림 패널이 대상이 없을 때 쓰는 빠른 카드(`QuickTarget` — 웹훅 이름·URL)도 여기.
import { useQueryClient } from "@tanstack/react-query";
import { Plus, X } from "lucide-react";
import { type ReactNode, useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import type { NotificationTargetRequest, NotificationTargetView } from "@/alerts/alerts";
import {
  checkTargetForm,
  emptyTargetForm,
  type HeaderRow,
  SMTP_TLS,
  targetFormOf,
  targetRequestOf,
  type TargetForm,
  usesToken,
  WEBHOOK_FORMATS,
} from "@/alerts/targets";
import { type ApiClient, call, useApi } from "@/api/client";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceCards, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { Problem } from "@/composer/problems";
import { QuickCreate } from "@/composer/QuickCreate";
import { uniqueName } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";

export interface TargetValues extends TargetForm {
  /** 이름을 사람이 고치기 전(종류를 바꾸면 이름도 따라 바뀜) */
  nameAuto: boolean;
}

interface TargetWorld {
  /** 고칠 대상 */
  target: NotificationTargetView | null;
  /** 있는 대상 이름(만들 때) */
  taken: string[];
}

type Picker = PickerProps<TargetValues, TargetWorld>;

/** 검사 오류 키 → 패널·칸 */
const PLACE: Record<string, [panel: string, field: string]> = {
  name: ["name", "target-name"],
  host: ["server", "target-host"],
  port: ["server", "target-port"],
  password: ["login", "target-password"],
  from: ["addresses", "target-from"],
  to: ["addresses", "target-to"],
  url: ["destination", "target-url"],
  headers: ["headers", "target-headers"],
};

const nameBase = (kind: TargetForm["kind"]) => (kind === "smtp" ? "mail" : "webhook");

const errorsOf = (v: TargetValues, w: TargetWorld) => checkTargetForm(v, w.target, w.taken);

/** 고르기 창의 칸 오류: 만들기를 누르기 전에는 아직 비운 칸의 것을 감춘다 */
function fieldErrors(v: TargetValues, w: TargetWorld, tried = false) {
  const errors = errorsOf(v, w);
  if (tried) {
    return errors;
  }
  return Object.fromEntries(
    Object.entries(errors).filter(([key]) => {
      const value = v[key as keyof TargetForm];
      return !(typeof value === "string" && value.trim() === "");
    }),
  );
}

/** 지금 폼 검사(`checkTargetForm`)를 패널의 문제로 */
export function targetProblems(v: TargetValues, w: TargetWorld): Problem[] {
  return Object.entries(errorsOf(v, w)).map(([key, message]) => {
    // 토큰을 쓰지 않는 형식의 토큰 오류는 보낼 곳(형식) 패널에
    const [at, field] =
      key === "token"
        ? usesToken(v.format)
          ? ["token", "target-token"]
          : ["destination", "target-format"]
        : PLACE[key]!;
    return { at, key: message, level: "error", source: "browser", field };
  });
}

/** 요청 보기에서 비밀(비밀번호·토큰·헤더 값)을 가린다 */
export function maskTarget(req: NotificationTargetRequest): NotificationTargetRequest {
  const target = { ...req.target } as Record<string, unknown>;
  for (const key of ["password", "token"]) {
    if (typeof target[key] === "string" && target[key] !== "") {
      target[key] = "••••••";
    }
  }
  if (target.headers && typeof target.headers === "object") {
    target.headers = Object.fromEntries(
      Object.entries(target.headers as Record<string, string>).map(([k, v]) => [
        k,
        v === "" ? "" : "••••••",
      ]),
    );
  }
  return { ...req, target: target as NotificationTargetRequest["target"] };
}

/** 비슷하게 만들기: 같은 꼴, 이름은 겹치지 않게, 비밀·URL(서버가 줄여 돌려줌)은 비움 */
export function similarTarget(view: NotificationTargetView, taken: string[]): TargetValues {
  const form = targetFormOf(view);
  return {
    ...form,
    name: uniqueName(view.name, taken),
    nameAuto: false,
    url: "",
    headers: form.headers.map((h) => ({ ...h, value: "", saved: false })),
  };
}

/** 작은 폼(고친 칸만 들고 있다가 적용·Enter에 넣는다) */
function FormPicker({
  v,
  ctx,
  choose,
  tried,
  children,
}: Picker & {
  children(
    f: TargetValues,
    change: (part: Partial<TargetValues>) => void,
    errors: Record<string, string>,
  ): ReactNode;
}) {
  const [changes, setChanges] = useState<Partial<TargetValues>>({});
  const f = { ...v, ...changes };
  return (
    <PickerForm onApply={() => choose(f)}>
      {children(
        f,
        (part) => setChanges((c) => ({ ...c, ...part })),
        fieldErrors(f, ctx.world, tried),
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
  secret,
  disabled,
  onChange,
}: {
  id: string;
  label: string;
  value: string;
  error?: string;
  help?: string;
  info?: string;
  readOnly?: boolean;
  secret?: boolean;
  disabled?: boolean;
  onChange(value: string): void;
}) {
  return (
    <Field id={id} label={label} error={error} help={help} info={info}>
      {(a11y) => (
        <Input
          id={id}
          type={secret ? "password" : undefined}
          autoComplete={secret ? "new-password" : "off"}
          spellCheck={false}
          readOnly={readOnly}
          disabled={disabled}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          {...a11y}
        />
      )}
    </Field>
  );
}

function Check({
  id,
  label,
  checked,
  onChange,
}: {
  id: string;
  label: string;
  checked: boolean;
  onChange(on: boolean): void;
}) {
  return (
    <div className="flex items-center gap-2">
      <Checkbox id={id} checked={checked} onCheckedChange={(on) => onChange(on === true)} />
      <Label htmlFor={id}>{label}</Label>
    </div>
  );
}

/** 헤더 줄(적용·Enter에 넣음) */
function HeaderRows({ v, ctx, choose, tried }: Picker) {
  const { t } = useTranslation();
  const [rows, setRows] = useState<HeaderRow[]>(() => v.headers.map((h) => ({ ...h })));
  const error = fieldErrors({ ...v, headers: rows }, ctx.world, tried).headers;
  const setRow = (i: number, part: Partial<HeaderRow>) =>
    setRows(rows.map((h, j) => (j === i ? { ...h, ...part } : h)));
  return (
    <PickerForm onApply={() => choose({ ...v, headers: rows })}>
      <p id="target-headers" tabIndex={-1} className="text-xs text-muted-foreground outline-none">
        {t("alertCreate.target.help.headers")}
      </p>
      {rows.map((header, i) => (
        <div key={i} className="grid grid-cols-[1fr_1fr_auto] items-center gap-2">
          <Input
            aria-label={t("alertCreate.target.headerName", { n: i + 1 })}
            autoComplete="off"
            spellCheck={false}
            readOnly={header.saved}
            value={header.name}
            onChange={(e) => setRow(i, { name: e.target.value })}
          />
          <Input
            aria-label={t("alertCreate.target.headerValue", { n: i + 1 })}
            type="password"
            autoComplete="new-password"
            placeholder={header.saved ? t("alertCreate.target.headerKept") : ""}
            value={header.value}
            onChange={(e) => setRow(i, { value: e.target.value })}
          />
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("alertCreate.target.removeHeader", { n: i + 1 })}
            onClick={() => setRows(rows.filter((_, j) => j !== i))}
          >
            <X />
          </Button>
        </div>
      ))}
      {error && <p className="text-xs text-destructive">{t(error)}</p>}
      <Button
        type="button"
        variant="outline"
        size="sm"
        className="self-start"
        onClick={() => setRows([...rows, { name: "", value: "", saved: false }])}
      >
        <Plus />
        {t("alertCreate.target.addHeader")}
      </Button>
    </PickerForm>
  );
}

function targetSpec(
  api: ApiClient,
  t: TFunction,
  target: NotificationTargetView | null,
  first: TargetValues,
  onDone: () => Promise<unknown>,
): ComposerSpec<TargetValues, NotificationTargetRequest, TargetWorld> {
  const editing = target !== null;
  const saved = target?.target;
  const hasPassword = saved?.kind === "smtp" && saved.has_password;
  const hasToken = saved?.kind === "webhook" && saved.has_token;
  const smtp = (v: TargetValues) => v.kind === "smtp";
  const webhook = (v: TargetValues) => v.kind === "webhook";
  return {
    id: "notification-target",
    title: () =>
      editing
        ? t("alertCreate.target.editTitle", { name: target.name })
        : t("alerts.targets.createTitle"),
    initial: () => first,
    cols: 2,
    panels: [
      {
        id: "kind",
        title: t("alertCreate.target.kind"),
        required: true,
        wide: true,
        at: { col: 1, row: 1 },
        visible: () => !editing,
        summary: (v) => t(`alerts.targets.kinds.${v.kind}`),
        picker: ({ v, ctx, choose }) => (
          <ChoiceCards
            label={t("alertCreate.target.kind")}
            choices={(["webhook", "smtp"] as const).map((kind) => ({
              id: kind,
              label: t(`alerts.targets.kinds.${kind}`),
              description: t(`alertCreate.target.kindLine.${kind}`),
              when: t(`alertCreate.target.kindWhen.${kind}`),
              current: v.kind === kind,
              onChoose: () =>
                choose({
                  ...v,
                  kind,
                  ...(v.nameAuto && { name: uniqueName(nameBase(kind), ctx.world.taken) }),
                }),
            }))}
          />
        ),
      },
      {
        id: "name",
        title: t("common.name"),
        required: !editing,
        at: { col: editing ? 1 : 2, row: 1, span: editing ? 2 : 1 },
        summary: (v) =>
          v.enabled ? v.name : v.name && t("alertCreate.target.nameOff", { name: v.name }),
        filled: (v) => v.name !== "",
        auto: (v) => (v.nameAuto && v.name ? t("alertCreate.target.autoName") : null),
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) => (
              <>
                <TextField
                  id="target-name"
                  label={t("common.name")}
                  value={f.name}
                  error={errors.name}
                  help={t("alertCreate.target.help.name")}
                  readOnly={editing}
                  onChange={(name) => change({ name, nameAuto: false })}
                />
                <Check
                  id="target-enabled"
                  label={t("alertCreate.target.enabled")}
                  checked={f.enabled}
                  onChange={(enabled) => change({ enabled })}
                />
              </>
            )}
          </FormPicker>
        ),
      },
      // 메일(SMTP)
      {
        id: "server",
        title: t("alertCreate.target.server"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
        visible: smtp,
        summary: (v) =>
          v.host.trim()
            ? `${v.host.trim()}:${v.port} · ${t(`alertCreate.target.tlsModes.${v.tls}`)}`
            : "",
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) => (
              <>
                <TextField
                  id="target-host"
                  label={t("alertCreate.target.host")}
                  value={f.host}
                  error={errors.host}
                  help={t("alertCreate.target.help.host")}
                  onChange={(host) => change({ host })}
                />
                <div className="grid grid-cols-2 gap-2">
                  <TextField
                    id="target-port"
                    label={t("alertCreate.target.port")}
                    value={f.port}
                    error={errors.port}
                    help={t("alertCreate.target.help.port")}
                    onChange={(port) => change({ port })}
                  />
                  <Field
                    id="target-tls"
                    label={t("alertCreate.target.tls")}
                    help={t("alertCreate.target.help.tls")}
                  >
                    {(a11y) => (
                      <NativeSelect
                        id="target-tls"
                        className="w-full"
                        value={f.tls}
                        onChange={(e) => change({ tls: e.target.value as TargetForm["tls"] })}
                        {...a11y}
                      >
                        {SMTP_TLS.map((tls) => (
                          <NativeSelectOption key={tls} value={tls}>
                            {t(`alertCreate.target.tlsModes.${tls}`)}
                          </NativeSelectOption>
                        ))}
                      </NativeSelect>
                    )}
                  </Field>
                </div>
              </>
            )}
          </FormPicker>
        ),
      },
      {
        id: "login",
        title: t("alertCreate.target.login"),
        wide: true,
        at: { col: 2, row: 2 },
        visible: smtp,
        summary: (v) =>
          v.user.trim()
            ? v.password || (hasPassword && !v.clearPassword)
              ? t("alertCreate.target.withPassword", { user: v.user.trim() })
              : v.user.trim()
            : t("alertCreate.target.noLogin"),
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) => (
              <>
                <TextField
                  id="target-user"
                  label={t("alertCreate.target.user")}
                  value={f.user}
                  help={t("alertCreate.target.userHint")}
                  onChange={(user) => change({ user })}
                />
                <TextField
                  id="target-password"
                  label={t("alertCreate.target.password")}
                  value={f.password}
                  error={errors.password}
                  help={
                    hasPassword
                      ? t("alertCreate.target.secretSaved")
                      : t("alertCreate.target.help.password")
                  }
                  secret
                  disabled={f.clearPassword}
                  onChange={(password) => change({ password })}
                />
                {hasPassword && (
                  <Check
                    id="target-clear-password"
                    label={t("alertCreate.target.clearPassword")}
                    checked={f.clearPassword}
                    onChange={(on) => change({ clearPassword: on, password: "" })}
                  />
                )}
              </>
            )}
          </FormPicker>
        ),
      },
      {
        id: "addresses",
        title: t("alertCreate.target.addresses"),
        required: true,
        wide: true,
        at: { col: 1, row: 3, span: 2 },
        visible: smtp,
        summary: (v) => (v.from.trim() && v.to.trim() ? `${v.from.trim()} → ${v.to.trim()}` : ""),
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) => (
              <>
                <TextField
                  id="target-from"
                  label={t("alertCreate.target.from")}
                  value={f.from}
                  error={errors.from}
                  help={t("alertCreate.target.help.from")}
                  onChange={(from) => change({ from })}
                />
                <TextField
                  id="target-to"
                  label={t("alertCreate.target.to")}
                  value={f.to}
                  error={errors.to}
                  help={t("alertCreate.target.toHint")}
                  onChange={(to) => change({ to })}
                />
              </>
            )}
          </FormPicker>
        ),
      },
      // 웹훅
      {
        id: "destination",
        title: t("alertCreate.target.destination"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
        visible: webhook,
        summary: (v) =>
          v.url.trim() ? `${t(`alerts.targets.formats.${v.format}`)} · ${v.url.trim()}` : "",
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) => (
              <>
                <TextField
                  id="target-url"
                  label={t("alertCreate.target.url")}
                  value={f.url}
                  error={errors.url}
                  help={
                    editing ? t("alertCreate.target.urlSaved") : t("alertCreate.target.urlHint")
                  }
                  onChange={(url) => change({ url })}
                />
                <Field
                  id="target-format"
                  label={t("alertCreate.target.format")}
                  error={usesToken(f.format) ? undefined : errors.token}
                  help={t("alertCreate.target.help.format")}
                  info="notificationTargets.format"
                >
                  {(a11y) => (
                    <NativeSelect
                      id="target-format"
                      className="w-full"
                      value={f.format}
                      onChange={(e) => change({ format: e.target.value as TargetForm["format"] })}
                      {...a11y}
                    >
                      {WEBHOOK_FORMATS.map((x) => (
                        <NativeSelectOption key={x} value={x}>
                          {t(`alerts.targets.formats.${x}`)}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  )}
                </Field>
              </>
            )}
          </FormPicker>
        ),
      },
      {
        id: "token",
        title: t("alertCreate.target.token"),
        wide: true,
        at: { col: 2, row: 2 },
        visible: (v) => webhook(v) && usesToken(v.format),
        summary: (v) =>
          v.token
            ? t("alertCreate.target.secretEntered")
            : hasToken && !v.clearToken
              ? t("alertCreate.target.savedValue")
              : t("alertCreate.target.noToken"),
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change, errors) => (
              <>
                <TextField
                  id="target-token"
                  label={t("alertCreate.target.token")}
                  value={f.token}
                  error={errors.token}
                  help={
                    hasToken
                      ? t("alertCreate.target.secretSaved")
                      : t("alertCreate.target.help.token")
                  }
                  secret
                  disabled={f.clearToken}
                  onChange={(token) => change({ token })}
                />
                {hasToken && (
                  <Check
                    id="target-clear-token"
                    label={t("alertCreate.target.clearToken")}
                    checked={f.clearToken}
                    onChange={(on) => change({ clearToken: on, token: "" })}
                  />
                )}
              </>
            )}
          </FormPicker>
        ),
      },
      {
        id: "headers",
        title: t("alertCreate.target.headers"),
        wide: true,
        at: { col: 1, row: 3 },
        visible: webhook,
        summary: (v) =>
          v.headers.length === 0
            ? t("alertCreate.target.noHeaders")
            : v.headers.map((h) => h.name.trim()).join(", "),
        picker: (p) => <HeaderRows {...p} />,
      },
      {
        id: "tls",
        title: t("alertCreate.target.tlsPanel"),
        wide: true,
        at: { col: 2, row: 3 },
        visible: webhook,
        summary: (v) =>
          t(v.caPem.trim() ? "alertCreate.target.tlsCa" : "alertCreate.target.tlsSystem"),
        auto: (v) => (v.caPem.trim() ? null : t("alertCreate.target.tlsWhy")),
        picker: (p) => (
          <FormPicker {...p}>
            {(f, change) => (
              <Field
                id="target-ca"
                label={t("alertCreate.target.caPem")}
                help={t("alertCreate.target.caPemHint")}
              >
                {(a11y) => (
                  <textarea
                    id="target-ca"
                    rows={4}
                    spellCheck={false}
                    className="w-full min-w-0 rounded-lg border border-input bg-transparent px-2.5 py-1 font-mono text-xs break-all outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 dark:bg-input/30"
                    value={f.caPem}
                    onChange={(e) => change({ caPem: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            )}
          </FormPicker>
        ),
      },
    ],
    links: [
      { from: "server", to: "addresses" },
      { from: "destination", to: "headers" },
    ],
    problems: (v, ctx) => targetProblems(v, ctx.world),
    request: (v) => targetRequestOf(v, target),
    mask: maskTarget,
    submit: async (body) => {
      if (target) {
        await call(
          api.PUT("/notification-targets/{key}", {
            params: { path: { key: target.id }, header: { "If-Match": target.revision } },
            body,
          }),
        );
        toast.success(t("alertCreate.target.saved", { name: target.name }));
      } else {
        await call(api.POST("/notification-targets", { body }));
        toast.success(t("alertCreate.target.created", { name: body.name }));
      }
      await onDone();
      return { name: target?.name ?? body.name ?? "" };
    },
    sentence: (v) =>
      t(
        v.kind === "smtp"
          ? "alertCreate.target.sentenceSmtp"
          : "alertCreate.target.sentenceWebhook",
        {
          name: v.name || "…",
          to: (v.kind === "smtp" ? v.to.trim() : v.url.trim()) || "…",
        },
      ),
  };
}

export function TargetComposer({
  target,
  seed,
  taken,
  onClose,
  onDone,
}: {
  /** 고칠 대상(없으면 만들기) */
  target: NotificationTargetView | null;
  /** 비슷하게 만들기의 원본 */
  seed?: NotificationTargetView;
  taken: string[];
  onClose(): void;
  onDone(): Promise<unknown>;
}) {
  const { t } = useTranslation();
  const api = useApi();
  const perms = usePermissions();
  // 작성기는 처음 값을 한 번 셈하므로 흐름 계약은 고정해 둔다
  const [spec] = useState(() => {
    const first: TargetValues = target
      ? { ...targetFormOf(target), nameAuto: false }
      : seed
        ? similarTarget(seed, taken)
        : { ...emptyTargetForm(), name: uniqueName(nameBase("webhook"), taken), nameAuto: true };
    return targetSpec(api, t, target, first, onDone);
  });
  const ctx = useMemo<CreateCtx<TargetWorld>>(
    () => ({ world: { target, taken }, perms, folder: "", ready: true }),
    [target, taken, perms],
  );
  return <Composer spec={spec} ctx={ctx} as="sheet" edit={target !== null} onClose={onClose} />;
}

/**
 * 경보 규칙의 알림 패널 안 빠른 카드(대상이 하나도 없을 때 — 한 겹만): 웹훅 이름·URL(JSON 형식). 만들면 목록을 다시 읽고 그
 * 대상을 고른다.
 */
export function QuickTarget({
  taken,
  onCreated,
}: {
  taken: readonly string[];
  onCreated(name: string): void;
}) {
  const { t } = useTranslation();
  // 원격 범위(계획 90-4)의 규칙 작성기 안이면 규칙과 같은 클러스터에 만든다
  const api = useApi();
  const queryClient = useQueryClient();
  return (
    <QuickCreate<{ name: string; url: string; format: TargetForm["format"] }>
      title={t("alertCreate.target.quickTitle")}
      openLabel={t("alertCreate.target.quickTitle")}
      defaultOpen
      initial={() => ({ name: uniqueName("webhook", taken), url: "", format: "json" })}
      fields={(f, set) => (
        <>
          <label className="flex flex-col gap-1 text-sm">
            {t("common.name")}
            <Input
              autoComplete="off"
              spellCheck={false}
              value={f.name}
              onChange={(e) => set({ name: e.target.value })}
            />
          </label>
          <label className="flex flex-col gap-1 text-sm">
            {t("alertCreate.target.url")}
            <Input
              autoComplete="off"
              spellCheck={false}
              placeholder="https://hooks.example.com/…"
              value={f.url}
              onChange={(e) => set({ url: e.target.value })}
            />
          </label>
          <label className="flex flex-col gap-1 text-sm">
            {t("alertCreate.target.format")}
            <NativeSelect
              value={f.format}
              onChange={(e) => set({ format: e.target.value as TargetForm["format"] })}
            >
              {WEBHOOK_FORMATS.filter((x) => !usesToken(x)).map((x) => (
                <NativeSelectOption key={x} value={x}>
                  {t(`alerts.targets.formats.${x}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </label>
        </>
      )}
      problem={(f) => {
        const errors = checkTargetForm(
          { ...emptyTargetForm(), name: f.name, url: f.url, format: f.format },
          null,
          [...taken],
        );
        const first = errors.name ?? errors.url;
        return first ? t(first) : null;
      }}
      onCreate={async (f) => {
        const body = targetRequestOf(
          { ...emptyTargetForm(), name: f.name, url: f.url, format: f.format },
          null,
        );
        await call(api.POST("/notification-targets", { body }));
        await queryClient.invalidateQueries({ queryKey: ["notification-targets"] });
        onCreated(f.name);
        return t("alertCreate.target.created", { name: f.name });
      }}
    />
  );
}
