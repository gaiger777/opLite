import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import { DISCLOSURE_KEY } from "@/assistant/api";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { Section } from "@/components/Section";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { MultiPick } from "@/composer/Choices";
import {
  ACTIONS,
  checkForm,
  formOf,
  type Language,
  newForm,
  type Policy,
  type PolicyForm as Values,
  REMEDIATION_KEY,
  type Severity,
  specOf,
} from "@/remediations/remediations";

/** 정책을 활성화하면 무엇이 어디로 나가는가. 도우미가 꺼져 있으면 조사하지 않으므로 그것을 알린다. */
export function useDisclosure(): { on?: boolean; text: string } {
  const { t } = useTranslation();
  const { data } = useQuery({
    queryKey: DISCLOSURE_KEY,
    queryFn: () => call(api.GET("/ai/disclosure")),
  });
  return {
    on: data?.enabled,
    text: data?.enabled
      ? t("remediation.sends", { host: data.host, model: data.model })
      : t("remediation.assistantOff"),
  };
}

/** 정책의 추가·수정 서랍(계획 204): 어떤 경보를 누구의 권한으로 조사하고, 무엇까지 제안하게 할지 */
export function PolicyForm({
  policy,
  taken,
  returnFocus,
  onClose,
}: {
  /** 고칠 정책. 없으면 추가 */
  policy?: Policy;
  /** 다른 정책의 이름 */
  taken: readonly string[];
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const users = useQuery({ queryKey: ["users"], queryFn: () => call(api.GET("/users")) });
  const rules = useQuery({
    queryKey: ["alert-rules"],
    queryFn: () => call(api.GET("/alert-rules")),
  });
  const disclosure = useDisclosure();
  const [v, setV] = useState<Values>(() =>
    policy ? formOf(policy) : newForm(i18n.language.startsWith("ko") ? "ko" : "en"),
  );
  const set = (patch: Partial<Values>) => setV({ ...v, ...patch });
  const [errors, setErrors] = useState<Record<string, string>>({});
  const text = (key: string) => errors[key] && t(errors[key]);

  async function submit() {
    const found = checkForm(v, policy ? null : taken);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    const spec = specOf(v);
    if (policy) {
      await call(
        api.PUT("/remediation-policies/{key}", {
          params: { path: { key: policy.id }, header: { "If-Match": policy.revision } },
          body: { spec, labels: policy.labels },
        }),
      );
    } else {
      await call(api.POST("/remediation-policies", { body: { name: v.name, spec } }));
    }
    await queryClient.invalidateQueries({ queryKey: REMEDIATION_KEY });
  }

  const number = (key: "verifyMinutes" | "maxPerHour") => (
    <Field
      id={`remediation-${key}`}
      label={t(`remediation.form.${key}`)}
      error={text(key)}
      help={t(`remediation.form.${key}Help`)}
    >
      {(a11y) => (
        <Input
          id={`remediation-${key}`}
          inputMode="numeric"
          value={v[key]}
          onChange={(e) => set({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  const ruleNames = new Set([...(rules.data?.items ?? []).map((r) => r.name), ...v.rules]);
  return (
    <CreateSheet
      title={policy ? t("remediation.form.edit", { name: policy.name }) : t("remediation.add")}
      description={t("remediation.form.description")}
      submitLabel={t(policy ? "common.save" : "remediation.form.submit")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {!policy && (
        <Field id="remediation-name" label={t("common.name")} error={text("name")}>
          {(a11y) => (
            <Input
              id="remediation-name"
              autoComplete="off"
              placeholder="all-alerts"
              value={v.name}
              onChange={(e) => set({ name: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
      <Section level={3} title={t("remediation.form.what")}>
        <Field
          id="remediation-severity"
          label={t("remediation.form.minSeverity")}
          help={t("remediation.form.minSeverityHelp")}
        >
          {(a11y) => (
            <NativeSelect
              id="remediation-severity"
              className="w-full"
              value={v.minSeverity}
              onChange={(e) => set({ minSeverity: e.target.value as Severity })}
              {...a11y}
            >
              {(["info", "warning", "critical"] as const).map((x) => (
                <NativeSelectOption key={x} value={x}>
                  {t(`remediation.form.severities.${x}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        <div className="flex flex-col gap-1.5">
          <span className="text-sm font-medium">{t("remediation.form.rules")}</span>
          <MultiPick
            label={t("remediation.form.rules")}
            focus={false}
            items={[...ruleNames].sort().map((name) => ({ id: name, label: name }))}
            value={v.rules}
            onChange={(next) => set({ rules: next })}
          />
          <p className="text-xs text-muted-foreground">{t("remediation.form.rulesHelp")}</p>
        </div>
      </Section>
      <Section level={3} title={t("remediation.form.how")}>
        <Field
          id="remediation-account"
          label={t("remediation.form.account")}
          error={text("account")}
          help={t("remediation.form.accountHelp")}
        >
          {(a11y) => (
            <NativeSelect
              id="remediation-account"
              className="w-full"
              value={v.account}
              onChange={(e) => set({ account: e.target.value })}
              {...a11y}
            >
              <NativeSelectOption value="">{t("remediation.form.pickAccount")}</NativeSelectOption>
              {(users.data?.items ?? []).map((u) => (
                <NativeSelectOption key={u.id} value={u.id}>
                  {u.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        <Field id="remediation-language" label={t("remediation.form.language")}>
          {(a11y) => (
            <NativeSelect
              id="remediation-language"
              className="w-full"
              value={v.language}
              onChange={(e) => set({ language: e.target.value as Language })}
              {...a11y}
            >
              <NativeSelectOption value="ko">한국어</NativeSelectOption>
              <NativeSelectOption value="en">English</NativeSelectOption>
            </NativeSelect>
          )}
        </Field>
        {number("maxPerHour")}
      </Section>
      <Section
        level={3}
        title={t("remediation.form.actions")}
        description={t("remediation.form.actionsHint")}
      >
        {ACTIONS.map((a) => (
          <div key={a} className="flex items-start gap-2">
            <Checkbox
              id={`remediation-action-${a}`}
              className="mt-0.5"
              checked={v.actions.includes(a)}
              onCheckedChange={(on) =>
                set({
                  actions: on === true ? [...v.actions, a] : v.actions.filter((x) => x !== a),
                })
              }
            />
            <Label htmlFor={`remediation-action-${a}`}>{t(`remediation.action.${a}`)}</Label>
          </div>
        ))}
        {errors.actions && (
          <p role="alert" className="text-sm text-destructive">
            {text("actions")}
          </p>
        )}
      </Section>
      <Section level={3} title={t("remediation.form.approve")}>
        <Field
          id="remediation-approvals"
          label={t("remediation.form.approvals")}
          help={t("remediation.form.approvalsHelp")}
        >
          {(a11y) => (
            <NativeSelect
              id="remediation-approvals"
              className="w-full"
              value={v.approvals}
              onChange={(e) => set({ approvals: e.target.value })}
              {...a11y}
            >
              {(["1", "2"] as const).map((n) => (
                <NativeSelectOption key={n} value={n}>
                  {t(`remediation.form.people.${n}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        {number("verifyMinutes")}
      </Section>
      <Section level={3} title={t("remediation.form.enable")}>
        <div className="flex items-start gap-2">
          <Checkbox
            id="remediation-enabled"
            className="mt-0.5"
            checked={v.enabled}
            aria-describedby="remediation-enabled-help"
            onCheckedChange={(on) => set({ enabled: on === true })}
          />
          <div className="flex min-w-0 flex-col gap-0.5">
            <Label htmlFor="remediation-enabled">{t("remediation.form.enabled")}</Label>
            <p
              id="remediation-enabled-help"
              className="text-xs [overflow-wrap:anywhere] text-muted-foreground"
            >
              {disclosure.text}{" "}
              {disclosure.on === false && (
                <Link to="/settings/assistant" className="underline underline-offset-4">
                  {t("remediation.openAssistant")}
                </Link>
              )}
            </p>
          </div>
        </div>
      </Section>
    </CreateSheet>
  );
}
