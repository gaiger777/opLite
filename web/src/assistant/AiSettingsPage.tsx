// 설정 › AI 도우미(계획 84 §3·§8.3, admin만). 설정 줄 + 아래 저장 막대(계획 80-8 틀): 켜기, API 키(쓰기 전용 — 값은 한 번도
// 화면에 돌아오지 않는다), 모델·생각의 깊이, 공급자 주소·CA(고급), 도구 묶음, 가리기, 한도·보존, 바깥에 연결할 노드, 공개 문구,
// 연결 시험, 사용량 표. 저장은 `PUT /ai/settings` 하나다(설정 전체). 공급자는 Anthropic과 OpenAI 호환(로컬 모델 — 계획 125):
// OpenAI 호환은 주소가 꼭 있고 키는 선택이며, 생각의 깊이·대체 모델은 쓰지 않는다. http는 "http 허용"을 켤 때만(루프백·사설 IP).
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { api, ApiError, call } from "@/api/client";
import { useList } from "@/api/live";
import {
  AI_SETTINGS_KEY,
  AI_USAGE_KEY,
  type AiMcpServer,
  type AiMcpTest,
  type AiSettings,
  type AiSettingsTest,
  type AiSpec,
  DISCLOSURE_KEY,
  TOOL_GROUPS,
} from "@/assistant/api";
import { explainError } from "@/assistant/errors";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { useRows } from "@/components/Pager";
import { useOpener } from "@/components/RowActions";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Switch } from "@/components/ui/switch";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { UsageBar } from "@/components/UsageBar";
import { SaveBar, SettingsDraftProvider, useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { Pill, SettingRow, SettingsCard } from "@/settings/parts";

/** 저장하는 칸들(응답 전용 `has_api_key`·`mcp_secrets_set`·`revision`은 뺀다) */
type Draft = Omit<AiSettings, "has_api_key" | "mcp_secrets_set" | "revision">;

function specOf(view: AiSettings): Draft {
  const copy: Partial<AiSettings> = { ...view, mcp_servers: view.mcp_servers ?? [] };
  delete copy.has_api_key;
  delete copy.mcp_secrets_set;
  delete copy.revision;
  return copy as Draft;
}

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
/** Anthropic의 기본 모델과 OpenAI 호환을 고를 때 넣어 주는 로컬 모델(서버 `DEFAULT_MODEL`·`SUGGESTED_LOCAL_MODEL`) */
const DEFAULT_MODEL = "claude-opus-5-5";
const LOCAL_MODEL = "qwen3:30b-a3b-instruct-2507-q4_K_M";
/** 이보다 작은 문맥이면 로컬 모델이 도구를 잊거나 답이 잘린다 */
const MIN_CONTEXT = 32768;
const blank = (v: string | undefined) => (v ?? "").trim();
const number = (n: number) => n.toLocaleString("en-US");

const TEXTAREA =
  "min-h-24 w-full rounded-lg border border-input bg-transparent px-3 py-2 text-[13px] outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-60";

function Form({ view }: { view: AiSettings }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const busy = useSettingsBusy();
  const nodes = useList("node");
  const saved = specOf(view);
  const [edits, setEdits] = useState<Partial<Draft>>({});
  // API 키는 쓰기 전용이다: 서버가 돌려주지 않고, 이 칸은 저장된 값으로 채워지지 않는다
  const [apiKey, setApiKey] = useState("");
  // 바깥 MCP 서버의 비밀(이름 → 새 값)도 쓰기 전용이다
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [open, setOpen] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [test, setTest] = useState<AiSettingsTest | null>(null);
  const [testing, setTesting] = useState(false);
  const [testError, setTestError] = useState<string | null>(null);
  const [removing, setRemoving] = useState(false);
  const opener = useOpener();
  const spec: Draft = { ...saved, ...edits };
  const set = <K extends keyof Draft>(key: K, value: Draft[K]) =>
    setEdits((old) => ({ ...old, [key]: value }));
  // 빈 글과 "없음"은 같은 값이다(주소·CA·공개 문구)
  const unchanged = (key: keyof Draft) =>
    key === "base_url" || key === "ca_pem" || key === "notice"
      ? blank(spec[key]) === blank(saved[key])
      : same(spec[key], saved[key]);
  const changedKeys = (Object.keys(edits) as (keyof Draft)[]).filter((key) => !unchanged(key));
  const local = spec.provider === "openai_compatible";
  const addressChanged =
    blank(spec.base_url) !== blank(saved.base_url) ||
    blank(spec.ca_pem) !== blank(saved.ca_pem) ||
    spec.provider !== saved.provider;
  // 저장된 키가 있는데 주소·CA·공급자를 바꾸면 키를 다시 입력해야 한다(서버 400 — 저장된 키가 새 주소로 따라가지 않게).
  // OpenAI 호환은 키가 선택이라 서버가 저장된 키를 버린다
  const keyNeeded = !local && view.has_api_key && addressChanged && apiKey === "";
  const httpUrl = blank(spec.base_url).toLowerCase().startsWith("http://");
  const servers = spec.mcp_servers ?? [];
  const secretsSet = view.mcp_secrets_set ?? [];
  const newSecrets = Object.fromEntries(Object.entries(secrets).filter(([, v]) => v !== ""));
  // 저장된 비밀이 있는 서버의 주소·머리를 바꾸면 비밀을 다시 넣어야 한다(서버 400 — API 키와 같은 규칙)
  const secretNeeded = servers.find((s) => {
    const old = (saved.mcp_servers ?? []).find((o) => o.name === s.name);
    return (
      secretsSet.includes(s.name) &&
      !newSecrets[s.name] &&
      old !== undefined &&
      (blank(old.url) !== blank(s.url) || blank(old.header) !== blank(s.header))
    );
  });
  const toggle = (id: string) => (next: boolean) => setOpen(next ? id : null);
  const title = t("assistant.settings.use.title");

  useSaveUnit({
    id: "ai",
    order: 1,
    title: t("nav.aiAssistant"),
    own: true,
    changes: [
      ...changedKeys.map((key) => t(`assistant.settings.field.${key}`)),
      ...(apiKey !== "" ? [t("assistant.settings.field.api_key")] : []),
      ...(Object.keys(newSecrets).length > 0 ? [t("assistant.settings.mcp.secret")] : []),
    ],
    validate() {
      if (local && blank(spec.base_url) === "") {
        setError(t("assistant.settings.baseUrlNeeded"));
        setOpen("base_url");
        return false;
      }
      if (httpUrl && !spec.allow_http) {
        setError(t("assistant.settings.http.needed"));
        setOpen("base_url");
        return false;
      }
      if (keyNeeded) {
        setError(t("assistant.settings.keyNeeded"));
        setOpen("api_key");
        return false;
      }
      if (secretNeeded) {
        setError(t("assistant.settings.mcp.secretNeeded", { name: secretNeeded.name }));
        setOpen("mcp_servers");
        return false;
      }
      return true;
    },
    async save() {
      setError(null);
      try {
        const body: AiSpec = {
          ...spec,
          ...(blank(spec.base_url) === "" && { base_url: undefined }),
          ...(blank(spec.ca_pem) === "" && { ca_pem: undefined }),
          ...(blank(spec.notice) === "" && { notice: undefined }),
          ...(apiKey !== "" && { api_key: apiKey }),
          mcp_servers: servers.map((server) => ({
            ...server,
            url: server.url.trim(),
            header: blank(server.header) === "" ? undefined : server.header,
          })),
          mcp_secrets: newSecrets,
        };
        const next = await call(
          api.PUT("/ai/settings", {
            body,
            ...(view.revision !== undefined && {
              params: { header: { "If-Match": view.revision } },
            }),
          }),
        );
        queryClient.setQueryData(AI_SETTINGS_KEY, next);
        void queryClient.invalidateQueries({ queryKey: DISCLOSURE_KEY });
        setEdits({});
        setApiKey("");
        setSecrets({});
        setOpen(null);
        setTest(null);
      } catch (err) {
        // 주소·CA를 바꿨는데 키가 빠졌다는 400은 무엇을 해야 하는지로 바꿔 말한다
        const needsKey =
          err instanceof ApiError && err.status === 400 && /needs api_key/.test(err.message);
        if (needsKey) {
          setOpen("api_key");
        }
        setError(needsKey ? t("assistant.settings.keyNeeded") : explainError(t, err));
        throw err;
      }
    },
    discard() {
      setEdits({});
      setApiKey("");
      setSecrets({});
      setOpen(null);
      setError(null);
    },
  });

  // 설정 지우기(키 포함): 한 번도 저장하지 않은 상태로 되돌린다(서버 `DELETE /ai/settings`)
  async function remove() {
    setError(null);
    try {
      await call(
        api.DELETE("/ai/settings", {
          ...(view.revision !== undefined && {
            params: { header: { "If-Match": view.revision } },
          }),
        }),
      );
      setEdits({});
      setApiKey("");
      setOpen(null);
      setTest(null);
      await queryClient.invalidateQueries({ queryKey: AI_SETTINGS_KEY });
      void queryClient.invalidateQueries({ queryKey: DISCLOSURE_KEY });
      void queryClient.invalidateQueries({ queryKey: AI_USAGE_KEY });
    } catch (err) {
      setError(explainError(t, err));
      throw err;
    }
  }

  async function runTest() {
    setTesting(true);
    setTest(null);
    setTestError(null);
    try {
      setTest(await call(api.POST("/ai/settings/test")));
    } catch (err) {
      setTestError(explainError(t, err));
    } finally {
      setTesting(false);
    }
  }

  const disabled = busy;
  // 공급자를 바꾸면 그 공급자에 맞는 모델 이름을 넣어 준다(고친 이름은 그대로 둔다)
  function chooseProvider(next: Draft["provider"]) {
    setEdits((old) => {
      const model = old.model ?? saved.model;
      const swap =
        next === "openai_compatible"
          ? model === DEFAULT_MODEL && { model: LOCAL_MODEL }
          : model === LOCAL_MODEL && { model: DEFAULT_MODEL };
      return { ...old, provider: next, ...swap };
    });
  }
  const dirty = changedKeys.length > 0 || apiKey !== "" || Object.keys(newSecrets).length > 0;
  const nodeNames = [
    ...new Set([...(nodes.data ?? []).map((n) => n.name), ...spec.egress_nodes]),
  ].sort();
  const numberRow = (
    key: "max_tokens" | "retention_days",
    min: number,
    max: number,
  ): React.ReactNode => (
    <SettingRow
      id={`ai-${key}`}
      name={t(`assistant.settings.field.${key}`)}
      description={t(`assistant.settings.help.${key}`)}
      value={number(spec[key])}
      canChange
      open={open === key}
      onOpenChange={toggle(key)}
    >
      <Field id={`ai-${key}-input`} label={t(`assistant.settings.field.${key}`)} hideLabel>
        <Input
          id={`ai-${key}-input`}
          type="number"
          min={min}
          max={max}
          value={spec[key]}
          disabled={disabled}
          onChange={(e) => set(key, Number(e.target.value))}
        />
      </Field>
    </SettingRow>
  );
  const limitRow = (
    key: "daily_tokens_per_user" | "daily_tokens_cluster" | "max_conversations_per_user",
  ): React.ReactNode => (
    <SettingRow
      id={`ai-${key}`}
      name={t(`assistant.settings.limit.${key}`)}
      description={t(`assistant.settings.limitHelp.${key}`)}
      value={number(spec.limits[key])}
      canChange
      open={open === key}
      onOpenChange={toggle(key)}
    >
      <Field id={`ai-${key}-input`} label={t(`assistant.settings.limit.${key}`)} hideLabel>
        <Input
          id={`ai-${key}-input`}
          type="number"
          min={1}
          value={spec.limits[key]}
          disabled={disabled}
          onChange={(e) => set("limits", { ...spec.limits, [key]: Number(e.target.value) })}
        />
      </Field>
    </SettingRow>
  );

  return (
    <>
      <SettingsCard
        id="ai"
        title={title}
        alert={
          error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )
        }
        actions={
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={testing || busy}
            onClick={() => void runTest()}
          >
            {t(testing ? "assistant.settings.test.running" : "assistant.settings.test.run")}
          </Button>
        }
      >
        {(test || testError || dirty) && (
          <div className="px-4 py-3 text-[13px] sm:px-[18px]" data-test-result>
            {test?.ok && (
              <p role="status" className="text-success-fg">
                {t("assistant.settings.test.ok", {
                  model: test.model ?? "?",
                  ms: test.latency_ms,
                })}
                {test.context_tokens !== undefined &&
                  ` · ${t("assistant.settings.test.context", { tokens: number(test.context_tokens) })}`}
              </p>
            )}
            {test?.ok && local && (
              <p
                className={
                  test.context_tokens !== undefined && test.context_tokens < MIN_CONTEXT
                    ? "text-warning-fg"
                    : "text-xs text-muted-foreground"
                }
              >
                {test.context_tokens === undefined
                  ? t("assistant.settings.test.contextHint")
                  : test.context_tokens < MIN_CONTEXT
                    ? t("assistant.settings.test.contextSmall")
                    : null}
              </p>
            )}
            {test && !test.ok && (
              <p role="alert" className="text-danger-fg">
                {t(`assistant.settings.test.${test.error?.code ?? "failed"}`, {
                  defaultValue: t("assistant.settings.test.failed"),
                })}
                {test.error?.status !== undefined && ` (HTTP ${test.error.status})`}
              </p>
            )}
            {testError && (
              <p role="alert" className="text-danger-fg">
                {testError}
              </p>
            )}
            {dirty && (
              <p className="text-xs text-muted-foreground">{t("assistant.settings.test.saved")}</p>
            )}
          </div>
        )}
        <SettingRow
          id="ai-enabled"
          name={t("assistant.settings.field.enabled")}
          description={t("assistant.settings.help.enabled")}
          control={
            <Switch
              aria-labelledby="setting-ai-enabled-name"
              checked={spec.enabled}
              disabled={disabled}
              onCheckedChange={(next) => set("enabled", next)}
            />
          }
        />
        <SettingRow
          id="ai-provider-kind"
          name={t("assistant.settings.field.provider")}
          description={t("assistant.settings.help.provider")}
          control={
            <NativeSelect
              aria-labelledby="setting-ai-provider-kind-name"
              value={spec.provider}
              disabled={disabled}
              onChange={(e) => chooseProvider(e.target.value as Draft["provider"])}
            >
              {(["anthropic", "openai_compatible"] as const).map((provider) => (
                <NativeSelectOption key={provider} value={provider}>
                  {t(`assistant.provider.${provider}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          }
        />
        <SettingRow
          id="ai-api_key"
          name={t("assistant.settings.field.api_key")}
          description={t(
            local ? "assistant.settings.help.api_key_optional" : "assistant.settings.help.api_key",
          )}
          value={
            apiKey !== ""
              ? t("assistant.settings.key.typed")
              : view.has_api_key
                ? t("assistant.settings.key.stored")
                : t("assistant.settings.key.none")
          }
          canChange
          open={open === "api_key"}
          onOpenChange={toggle("api_key")}
        >
          <Field
            id="ai-api-key-input"
            label={t("assistant.settings.field.api_key")}
            hideLabel
            help={t(
              view.has_api_key
                ? "assistant.settings.key.replaceHint"
                : "assistant.settings.key.newHint",
            )}
          >
            {(a11y) => (
              <Input
                id="ai-api-key-input"
                type="password"
                // 비밀번호 관리자가 로그인 비밀번호로 채우거나 이 키를 저장하겠다고 묻지 않게(리뷰 2)
                autoComplete="new-password"
                data-1p-ignore
                data-lpignore="true"
                spellCheck={false}
                value={apiKey}
                disabled={disabled}
                placeholder={view.has_api_key ? t("assistant.settings.key.placeholder") : ""}
                onChange={(e) => setApiKey(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
        </SettingRow>
        <SettingRow
          id="ai-model"
          name={t("assistant.settings.field.model")}
          description={t("assistant.settings.help.model")}
          value={<span className="font-mono text-xs">{spec.model}</span>}
          canChange
          open={open === "model"}
          onOpenChange={toggle("model")}
        >
          <Field id="ai-model-input" label={t("assistant.settings.field.model")} hideLabel>
            <Input
              id="ai-model-input"
              value={spec.model}
              spellCheck={false}
              disabled={disabled}
              onChange={(e) => set("model", e.target.value)}
            />
          </Field>
        </SettingRow>
        {/* 생각의 깊이는 Anthropic 전용(OpenAI 호환에는 보내지 않는다) */}
        {!local && (
          <SettingRow
            id="ai-effort"
            name={t("assistant.settings.field.effort")}
            description={t("assistant.settings.help.effort")}
            control={
              <NativeSelect
                aria-labelledby="setting-ai-effort-name"
                value={spec.effort}
                disabled={disabled}
                onChange={(e) => set("effort", e.target.value as Draft["effort"])}
              >
                {(["low", "medium", "high", "xhigh"] as const).map((effort) => (
                  <NativeSelectOption key={effort} value={effort}>
                    {t(`assistant.settings.effort.${effort}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            }
          />
        )}
      </SettingsCard>

      <SettingsCard
        id="ai-provider"
        title={t("assistant.settings.provider.title")}
        sub={t("assistant.settings.provider.sub")}
      >
        <SettingRow
          id="ai-base_url"
          name={t("assistant.settings.field.base_url")}
          description={t(
            local ? "assistant.settings.help.base_url_local" : "assistant.settings.help.base_url",
          )}
          value={
            blank(spec.base_url) ||
            (local ? t("assistant.settings.base.required") : "https://api.anthropic.com")
          }
          badge={blank(spec.base_url) === "" && !local ? "default" : undefined}
          canChange
          open={open === "base_url"}
          onOpenChange={toggle("base_url")}
        >
          <Field
            id="ai-base-url-input"
            label={t("assistant.settings.field.base_url")}
            hideLabel
            help={
              view.has_api_key
                ? t(
                    local
                      ? "assistant.settings.keyDroppedHint"
                      : "assistant.settings.keyNeededHint",
                  )
                : undefined
            }
          >
            {(a11y) => (
              <Input
                id="ai-base-url-input"
                type="url"
                placeholder={local ? "http://127.0.0.1:11434/v1" : "https://"}
                value={spec.base_url ?? ""}
                disabled={disabled}
                onChange={(e) => set("base_url", e.target.value)}
                {...a11y}
              />
            )}
          </Field>
        </SettingRow>
        <SettingRow
          id="ai-ca_pem"
          name={t("assistant.settings.field.ca_pem")}
          description={t("assistant.settings.help.ca_pem")}
          value={
            blank(spec.ca_pem) ? t("assistant.settings.ca.set") : t("assistant.settings.ca.none")
          }
          canChange
          open={open === "ca_pem"}
          onOpenChange={toggle("ca_pem")}
        >
          <Field
            id="ai-ca-input"
            label={t("assistant.settings.field.ca_pem")}
            hideLabel
            help={view.has_api_key ? t("assistant.settings.keyNeededHint") : undefined}
          >
            {(a11y) => (
              <textarea
                id="ai-ca-input"
                className={`${TEXTAREA} font-mono text-xs`}
                spellCheck={false}
                placeholder="-----BEGIN CERTIFICATE-----"
                value={spec.ca_pem ?? ""}
                disabled={disabled}
                onChange={(e) => set("ca_pem", e.target.value)}
                {...a11y}
              />
            )}
          </Field>
        </SettingRow>
        <SettingRow
          id="ai-allow_http"
          name={t("assistant.settings.field.allow_http")}
          description={t("assistant.settings.help.allow_http")}
          control={
            <span className="flex items-center gap-2">
              {spec.allow_http && (
                <Pill tone="warning">{t("assistant.settings.http.warning")}</Pill>
              )}
              <Switch
                aria-labelledby="setting-ai-allow_http-name"
                checked={spec.allow_http}
                disabled={disabled}
                onCheckedChange={(next) => set("allow_http", next)}
              />
            </span>
          }
        />
        {/* 대체 모델은 Anthropic 전용 */}
        {!local && (
          <SettingRow
            id="ai-server_fallback"
            name={t("assistant.settings.field.server_fallback")}
            description={t("assistant.settings.help.server_fallback")}
            control={
              <Switch
                aria-labelledby="setting-ai-server_fallback-name"
                checked={spec.server_fallback}
                disabled={disabled}
                onCheckedChange={(next) => set("server_fallback", next)}
              />
            }
          />
        )}
        {numberRow("max_tokens", 1024, 64000)}
        <SettingRow
          id="ai-egress_nodes"
          name={t("assistant.settings.field.egress_nodes")}
          description={t("assistant.settings.help.egress_nodes")}
          value={
            spec.egress_nodes.length > 0
              ? spec.egress_nodes.join(", ")
              : t("assistant.settings.egress.any")
          }
          canChange
          open={open === "egress_nodes"}
          onOpenChange={toggle("egress_nodes")}
        >
          <ul className="flex flex-col gap-1.5">
            {nodeNames.map((name) => (
              <li key={name}>
                <label className="flex items-center gap-2 text-[13px]">
                  <Checkbox
                    checked={spec.egress_nodes.includes(name)}
                    disabled={disabled}
                    onCheckedChange={(next) =>
                      set(
                        "egress_nodes",
                        next === true
                          ? [...spec.egress_nodes, name].sort()
                          : spec.egress_nodes.filter((n) => n !== name),
                      )
                    }
                  />
                  {name}
                </label>
              </li>
            ))}
          </ul>
        </SettingRow>
      </SettingsCard>

      <SettingsCard
        id="ai-tools"
        title={t("assistant.settings.tools.title")}
        sub={t("assistant.settings.tools.sub")}
        alert={
          local && (
            <p className="text-[13px] text-muted-foreground">
              {t("assistant.settings.tools.local")}
            </p>
          )
        }
      >
        {TOOL_GROUPS.map((group) => (
          <SettingRow
            key={group}
            id={`ai-tool-${group}`}
            name={t(`assistant.tools.${group}.name`)}
            description={t(`assistant.tools.${group}.sends`)}
            control={
              <Switch
                aria-labelledby={`setting-ai-tool-${group}-name`}
                checked={spec.tools.includes(group)}
                disabled={disabled}
                onCheckedChange={(next) =>
                  set(
                    "tools",
                    TOOL_GROUPS.filter((g) => (g === group ? next : spec.tools.includes(g))),
                  )
                }
              />
            }
          />
        ))}
      </SettingsCard>

      <SettingsCard
        id="ai-redaction"
        title={t("assistant.settings.redaction.title")}
        sub={t("assistant.settings.redaction.sub")}
      >
        {(["ip", "mac", "users", "names"] as const).map((key) => (
          <SettingRow
            key={key}
            id={`ai-redact-${key}`}
            name={t(`assistant.redaction.${key}`)}
            description={t(`assistant.settings.redaction.${key}`)}
            control={
              <Switch
                aria-labelledby={`setting-ai-redact-${key}-name`}
                checked={spec.redaction[key]}
                disabled={disabled}
                onCheckedChange={(next) => set("redaction", { ...spec.redaction, [key]: next })}
              />
            }
          />
        ))}
        <SettingRow
          id="ai-redact-free_text"
          name={t("assistant.redaction.free_text")}
          description={t("assistant.settings.redaction.free_text")}
          control={
            <NativeSelect
              aria-labelledby="setting-ai-redact-free_text-name"
              value={spec.redaction.free_text}
              disabled={disabled}
              onChange={(e) =>
                set("redaction", {
                  ...spec.redaction,
                  free_text: e.target.value as Draft["redaction"]["free_text"],
                })
              }
            >
              {(["keep", "truncate", "drop"] as const).map((mode) => (
                <NativeSelectOption key={mode} value={mode}>
                  {t(`assistant.freeText.${mode}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          }
        />
      </SettingsCard>

      <SettingsCard id="ai-mcp" title={t("assistant.settings.mcp.title")}>
        <SettingRow
          id="ai-mcp_server"
          name={t("assistant.settings.field.mcp_server")}
          description={t("assistant.settings.help.mcp_server")}
          control={
            <Switch
              aria-labelledby="setting-ai-mcp_server-name"
              checked={spec.mcp_server}
              disabled={disabled}
              onCheckedChange={(next) => set("mcp_server", next)}
            />
          }
        />
        {spec.mcp_server && (
          <SettingRow
            id="ai-mcp-endpoint"
            name={t("assistant.settings.mcp.endpoint")}
            description={t("assistant.settings.mcp.endpointHelp")}
            value={
              <code className="text-xs break-all">{`${window.location.origin}/api/v1/mcp`}</code>
            }
          />
        )}
        <SettingRow
          id="ai-mcp_servers"
          name={t("assistant.settings.field.mcp_servers")}
          description={t("assistant.settings.help.mcp_servers")}
          value={
            servers.length === 0
              ? t("assistant.settings.mcp.none")
              : servers.map((s) => s.name).join(", ")
          }
          canChange
          open={open === "mcp_servers"}
          onOpenChange={toggle("mcp_servers")}
        >
          <McpServers
            servers={servers}
            saved={saved.mcp_servers ?? []}
            secretsSet={secretsSet}
            secrets={secrets}
            disabled={disabled}
            onChange={(next) => set("mcp_servers", next)}
            onSecret={(name, value) => setSecrets((old) => ({ ...old, [name]: value }))}
          />
        </SettingRow>
      </SettingsCard>

      <SettingsCard id="ai-limits" title={t("assistant.settings.limits.title")}>
        {limitRow("daily_tokens_per_user")}
        {limitRow("daily_tokens_cluster")}
        {limitRow("max_conversations_per_user")}
        {numberRow("retention_days", 1, 365)}
        <SettingRow
          id="ai-admin_transcripts"
          name={t("assistant.settings.field.admin_transcripts")}
          description={t("assistant.settings.help.admin_transcripts")}
          control={
            <Switch
              aria-labelledby="setting-ai-admin_transcripts-name"
              checked={spec.admin_transcripts}
              disabled={disabled}
              onCheckedChange={(next) => set("admin_transcripts", next)}
            />
          }
        />
        <SettingRow
          id="ai-notice"
          name={t("assistant.settings.field.notice")}
          description={t("assistant.settings.help.notice")}
          value={
            blank(spec.notice)
              ? t("assistant.settings.notice.set")
              : t("assistant.settings.notice.none")
          }
          canChange
          open={open === "notice"}
          onOpenChange={toggle("notice")}
        >
          <Field id="ai-notice-input" label={t("assistant.settings.field.notice")} hideLabel>
            <textarea
              id="ai-notice-input"
              className={TEXTAREA}
              maxLength={2000}
              value={spec.notice ?? ""}
              disabled={disabled}
              onChange={(e) => set("notice", e.target.value)}
            />
          </Field>
        </SettingRow>
        {/* 저장된 설정이 있을 때만: 키를 클러스터에서 없애는 길(키만 지우는 저장은 없다) */}
        {view.revision !== undefined && (
          <SettingRow
            id="ai-remove"
            name={t("assistant.settings.remove.name")}
            description={t("assistant.settings.remove.help")}
            control={
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="text-destructive"
                disabled={disabled}
                onClick={(e) => opener.from(e.currentTarget, () => setRemoving(true))}
              >
                {t("assistant.settings.remove.open")}
              </Button>
            }
          />
        )}
      </SettingsCard>
      <ConfirmDialog
        open={removing}
        onOpenChange={setRemoving}
        title={t("assistant.settings.remove.title")}
        description={t("assistant.settings.remove.body")}
        confirmLabel={t("assistant.settings.remove.confirm")}
        returnFocus={opener.ref}
        onConfirm={remove}
      />
    </>
  );
}

/** 바깥 MCP 서버 목록(계획 125-3): 서버마다 이름·주소·http 허용·인증 머리·비밀(쓰기 전용)·허용 도구와 연결 시험 */
function McpServers({
  servers,
  saved,
  secretsSet,
  secrets,
  disabled,
  onChange,
  onSecret,
}: {
  servers: AiMcpServer[];
  saved: AiMcpServer[];
  secretsSet: string[];
  secrets: Record<string, string>;
  disabled: boolean;
  onChange(next: AiMcpServer[]): void;
  onSecret(name: string, value: string): void;
}) {
  const { t } = useTranslation();
  const [tests, setTests] = useState<Record<string, AiMcpTest | string>>({});
  // 허용 도구 칸의 글 그대로(쉼표를 치는 동안 지워지지 않게) — 목록은 고칠 때마다 다시 나눈다
  const [toolText, setToolText] = useState<Record<number, string>>({});
  const update = (i: number, patch: Partial<AiMcpServer>) =>
    onChange(servers.map((s, j) => (j === i ? { ...s, ...patch } : s)));
  // 저장된 그대로인 서버만 시험한다(시험은 저장된 설정으로 돈다)
  const isSaved = (server: AiMcpServer) =>
    saved.some((s) => same(s, server)) && !secrets[server.name];
  async function runTest(name: string) {
    setTests((old) => ({ ...old, [name]: "running" }));
    try {
      const result = await call(api.POST("/ai/mcp-servers/test", { body: { name } }));
      setTests((old) => ({ ...old, [name]: result }));
    } catch (err) {
      setTests((old) => ({ ...old, [name]: explainError(t, err) }));
    }
  }
  return (
    <div className="space-y-3">
      {servers.map((server, i) => {
        const id = `ai-mcp-${i}`;
        const result = tests[server.name];
        return (
          <div key={i} className="space-y-3 rounded-lg border p-3" data-testid={id}>
            <div className="grid gap-3 sm:grid-cols-2">
              <Field id={`${id}-name`} label={t("assistant.settings.mcp.name")}>
                {(a11y) => (
                  <Input
                    id={`${id}-name`}
                    value={server.name}
                    maxLength={16}
                    placeholder="wiki"
                    disabled={disabled}
                    onChange={(e) => update(i, { name: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              <Field id={`${id}-url`} label={t("assistant.settings.mcp.url")}>
                {(a11y) => (
                  <Input
                    id={`${id}-url`}
                    type="url"
                    value={server.url}
                    placeholder="https://mcp.example.com/mcp"
                    disabled={disabled}
                    onChange={(e) => update(i, { url: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              <Field id={`${id}-header`} label={t("assistant.settings.mcp.header")}>
                {(a11y) => (
                  <Input
                    id={`${id}-header`}
                    value={server.header ?? ""}
                    placeholder="Authorization"
                    disabled={disabled}
                    onChange={(e) => update(i, { header: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              <Field id={`${id}-secret`} label={t("assistant.settings.mcp.secret")}>
                {(a11y) => (
                  <Input
                    id={`${id}-secret`}
                    type="password"
                    autoComplete="off"
                    value={secrets[server.name] ?? ""}
                    placeholder={
                      secretsSet.includes(server.name)
                        ? t("assistant.settings.mcp.secretStored")
                        : "Bearer …"
                    }
                    disabled={disabled}
                    onChange={(e) => onSecret(server.name, e.target.value)}
                    {...a11y}
                  />
                )}
              </Field>
            </div>
            <Field
              id={`${id}-tools`}
              label={t("assistant.settings.mcp.tools")}
              help={t("assistant.settings.mcp.toolsHelp")}
            >
              {(a11y) => (
                <Input
                  id={`${id}-tools`}
                  value={toolText[i] ?? (server.tools ?? []).join(", ")}
                  placeholder="search, get_page"
                  disabled={disabled}
                  onChange={(e) => {
                    const text = e.target.value;
                    setToolText((old) => ({ ...old, [i]: text }));
                    update(i, {
                      tools: text
                        .split(",")
                        .map((tool) => tool.trim())
                        .filter((tool) => tool !== ""),
                    });
                  }}
                  {...a11y}
                />
              )}
            </Field>
            <div className="flex flex-wrap items-center gap-3">
              <label className="flex items-center gap-2 text-[13px]">
                <Checkbox
                  checked={server.allow_http ?? false}
                  disabled={disabled}
                  onCheckedChange={(next) => update(i, { allow_http: next === true })}
                />
                {t("assistant.settings.field.allow_http")}
              </label>
              {server.allow_http && (
                <Pill tone="warning">{t("assistant.settings.http.warning")}</Pill>
              )}
              <span className="ml-auto flex gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={disabled || !isSaved(server) || result === "running"}
                  onClick={() => void runTest(server.name)}
                >
                  {t(
                    result === "running"
                      ? "assistant.settings.test.running"
                      : "assistant.settings.test.run",
                  )}
                </Button>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  className="text-destructive"
                  disabled={disabled}
                  onClick={() => {
                    setToolText({});
                    onChange(servers.filter((_, j) => j !== i));
                  }}
                >
                  {t("assistant.settings.mcp.remove")}
                </Button>
              </span>
            </div>
            {typeof result === "string" && result !== "running" && (
              <p className="text-[13px] text-destructive" role="alert">
                {result}
              </p>
            )}
            {typeof result === "object" && (
              <p
                className={`text-[13px] ${result.ok ? "text-muted-foreground" : "text-destructive"}`}
                role="status"
              >
                {result.ok
                  ? t("assistant.settings.mcp.testOk", {
                      ms: number(result.latency_ms),
                      tools: (result.tools ?? []).join(", ") || "-",
                    })
                  : t("assistant.settings.mcp.testFailed", { error: result.error ?? "" })}
              </p>
            )}
          </div>
        );
      })}
      {servers.length < 16 && (
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={disabled}
          onClick={() => onChange([...servers, { name: "", url: "https://", tools: [] }])}
        >
          {t("assistant.settings.mcp.add")}
        </Button>
      )}
    </div>
  );
}

/** 오늘(UTC)의 사용량: 클러스터 합과 사용자별·노드별 표 */
function UsageCard() {
  const { t } = useTranslation();
  const usage = useQuery({
    queryKey: AI_USAGE_KEY,
    queryFn: () => call(api.GET("/ai/usage")),
    retry: false,
    staleTime: 30_000,
  });
  const u = usage.data;
  const unreachable = u?.unreachable ?? [];
  const users = [...(u?.users ?? [])].sort((a, b) => b.tokens - a.tokens);
  const { rows, pager } = useRows("ai-usage", users);
  return (
    <SettingsCard
      id="ai-usage"
      title={t("assistant.settings.usage.title")}
      sub={u ? t("assistant.settings.usage.day", { day: u.day }) : undefined}
      alert={
        unreachable.length > 0 && (
          <p
            role="status"
            className="flex flex-wrap items-center gap-2 text-[13px] text-warning-fg"
          >
            <Pill tone="warning">{t("assistant.settings.usage.partial")}</Pill>
            {t("assistant.settings.usage.unreachable", { nodes: unreachable.join(", ") })}
          </p>
        )
      }
    >
      {usage.isPending && (
        <p className="px-4 py-3 text-[13px] text-muted-foreground">{t("common.loading")}</p>
      )}
      {usage.error && (
        // 꺼져 있으면 사용량 끝점은 404다 — 오류가 아니라 "아직 없음"으로 말한다
        <p className="px-4 py-3 text-[13px] text-muted-foreground">
          {usage.error instanceof ApiError && usage.error.code === "ai_disabled"
            ? t("assistant.settings.usage.off")
            : explainError(t, usage.error)}
        </p>
      )}
      {u && (
        <>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 py-3 sm:px-[18px]">
            <span className="text-[13.5px] font-medium">
              {t("assistant.settings.usage.cluster")}
            </span>
            <UsageBar
              label={t("assistant.settings.usage.cluster")}
              value={u.cluster_tokens}
              total={u.daily_tokens_cluster}
              text={`${number(u.cluster_tokens)} / ${number(u.daily_tokens_cluster)}`}
            />
          </div>
          <div className="overflow-x-auto">
            <Table aria-label={t("assistant.settings.usage.title")}>
              <TableHeader>
                <TableRow>
                  <TableHead>{t("assistant.settings.usage.user")}</TableHead>
                  <TableHead>{t("assistant.settings.usage.tokens")}</TableHead>
                  <TableHead>{t("assistant.settings.usage.byNode")}</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {users.length === 0 && (
                  <TableRow>
                    <TableCell colSpan={3} className="text-muted-foreground">
                      {t("assistant.settings.usage.none")}
                    </TableCell>
                  </TableRow>
                )}
                {rows.map((row) => (
                  <TableRow key={row.user}>
                    <TableCell className="font-medium">
                      {row.name ?? t("assistant.settings.usage.deletedUser")}
                    </TableCell>
                    <TableCell>
                      <UsageBar
                        label={row.name ?? row.user}
                        value={row.tokens}
                        total={u.daily_tokens_per_user}
                        text={`${number(row.tokens)} / ${number(u.daily_tokens_per_user)}`}
                      />
                    </TableCell>
                    <TableCell className="text-xs text-muted-foreground">
                      {Object.entries(row.nodes)
                        .sort(([a], [b]) => a.localeCompare(b))
                        .map(([node, tokens]) => `${node} ${number(tokens)}`)
                        .join(" · ")}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
          {pager && <div className="px-4 py-2">{pager}</div>}
        </>
      )}
    </SettingsCard>
  );
}

/** 설정 › AI 도우미 */
export function AiSettingsPage() {
  const { t } = useTranslation();
  const admin = usePermissions().has("cluster.admin");
  const settings = useQuery({
    queryKey: AI_SETTINGS_KEY,
    queryFn: () => call(api.GET("/ai/settings")),
    retry: false,
    enabled: admin,
  });
  const upgrading =
    settings.error instanceof ApiError && settings.error.code === "cluster_upgrading";
  return (
    <SettingsDraftProvider>
      <div className="flex flex-col gap-3.5">
        <PageHeader nav="/settings/ai" intro={t("assistant.settings.description")} />
        {!admin ? (
          <p className="text-sm text-muted-foreground">{t("settings.adminOnly")}</p>
        ) : upgrading ? (
          <p role="status" className="rounded-md bg-warning-soft px-3 py-2 text-sm text-warning-fg">
            {t("assistant.state.upgrade")} {t("assistant.state.upgradeBody")}
          </p>
        ) : settings.data ? (
          <>
            {/* 다른 사람(브라우저)이 저장하면 고친 값 없이 새 값으로 다시 그린다 */}
            <Form key={settings.data.revision ?? 0} view={settings.data} />
            <UsageCard />
          </>
        ) : (
          <ListPending error={settings.error} />
        )}
        <SaveBar />
      </div>
    </SettingsDraftProvider>
  );
}
