import { useQueryClient } from "@tanstack/react-query";
import { type ReactNode, type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { Section } from "@/components/Section";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { MultiPick } from "@/composer/Choices";
import {
  checkForm,
  formOf,
  newForm,
  type Policy,
  type PolicyForm as Values,
  RANSOMWARE_KEY,
  specOf,
  type ThreatLevel,
} from "@/ransomware/ransomware";

/** 켜고 끄는 대응 하나와 그 설명 */
export function Choice({
  id,
  label,
  help,
  checked,
  onChange,
}: {
  id: string;
  label: string;
  help: ReactNode;
  checked: boolean;
  onChange(on: boolean): void;
}) {
  return (
    <div className="flex items-start gap-2">
      <Checkbox
        id={id}
        className="mt-0.5"
        checked={checked}
        aria-describedby={`${id}-help`}
        onCheckedChange={(on) => onChange(on === true)}
      />
      <div className="flex min-w-0 flex-col gap-0.5">
        <Label htmlFor={id}>{label}</Label>
        <p id={`${id}-help`} className="text-xs text-muted-foreground">
          {help}
        </p>
      </div>
    </div>
  );
}

/** 정책의 추가·수정 서랍(계획 203): 어느 VM을, 의심되면 무엇을 자동으로 할지 */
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
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const vms = useList("vm");
  const [v, setV] = useState<Values>(() => (policy ? formOf(policy) : newForm()));
  const set = (patch: Partial<Values>) => setV({ ...v, ...patch });
  const [errors, setErrors] = useState<Record<string, string>>({});
  const text = (key: string) => errors[key] && t(errors[key]);

  async function submit() {
    const found = checkForm(v, policy ? null : taken);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    const spec = specOf(v, policy?.spec.enabled ?? true);
    if (policy) {
      await call(
        api.PUT("/ransomware-policies/{key}", {
          params: { path: { key: policy.id }, header: { "If-Match": policy.revision } },
          body: { spec, labels: policy.labels },
        }),
      );
    } else {
      await call(api.POST("/ransomware-policies", { body: { name: v.name, spec } }));
    }
    await queryClient.invalidateQueries({ queryKey: RANSOMWARE_KEY });
  }

  const real = (vms.data ?? []).filter((vm) => !vm.spec.template);
  const choice = (key: "snapshot" | "canary" | "isolate" | "limitWrites") => (
    <Choice
      id={`ransomware-${key}`}
      label={t(`ransomware.does.${key}`)}
      help={t(`ransomware.form.${key}Help`)}
      checked={v[key]}
      onChange={(on) => set({ [key]: on })}
    />
  );
  return (
    <CreateSheet
      title={policy ? t("ransomware.form.edit", { name: policy.name }) : t("ransomware.add")}
      description={t("ransomware.form.description")}
      submitLabel={t(policy ? "common.save" : "ransomware.form.submit")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {!policy && (
        <Field id="ransomware-name" label={t("common.name")} error={text("name")}>
          {(a11y) => (
            <Input
              id="ransomware-name"
              autoComplete="off"
              placeholder="all-vms"
              value={v.name}
              onChange={(e) => set({ name: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
      <Section level={3} title={t("ransomware.form.what")}>
        <Field
          id="ransomware-target"
          label={t("ransomware.form.target")}
          error={text("vms")}
          help={t("ransomware.form.targetHelp")}
        >
          {(a11y) => (
            <NativeSelect
              id="ransomware-target"
              className="w-full"
              value={v.target}
              onChange={(e) => set({ target: e.target.value as Values["target"] })}
              {...a11y}
            >
              {(["all", "names", "labels"] as const).map((x) => (
                <NativeSelectOption key={x} value={x}>
                  {t(`ransomware.form.targets.${x}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        {v.target === "names" && (
          <MultiPick
            label={t("ransomware.form.target")}
            focus={false}
            items={[...new Set([...real.map((vm) => vm.name), ...v.names])]
              .sort()
              .map((name) => ({ id: name, label: name }))}
            value={v.names}
            onChange={(names) => set({ names })}
          />
        )}
        {v.target === "labels" && (
          <Field
            id="ransomware-labels"
            label={t("ransomware.form.labels")}
            help={t("ransomware.form.labelsHelp")}
          >
            {(a11y) => (
              <Input
                id="ransomware-labels"
                autoComplete="off"
                placeholder="tier=prod"
                value={v.labels}
                onChange={(e) => set({ labels: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        )}
      </Section>
      <Section
        level={3}
        title={t("ransomware.form.protect")}
        description={t("ransomware.form.protectHint")}
      >
        {choice("canary")}
        {choice("snapshot")}
      </Section>
      <Section
        level={3}
        title={t("ransomware.form.contain")}
        description={t("ransomware.form.containHint")}
      >
        {choice("isolate")}
        {choice("limitWrites")}
        {(v.isolate || v.limitWrites) && (
          <div className="grid gap-4 sm:grid-cols-2">
            <Field
              id="ransomware-containAt"
              label={t("ransomware.form.containAt")}
              help={t(`ransomware.form.containAtHelp.${v.containAt}`)}
            >
              {(a11y) => (
                <NativeSelect
                  id="ransomware-containAt"
                  className="w-full"
                  value={v.containAt}
                  onChange={(e) => set({ containAt: e.target.value as ThreatLevel })}
                  {...a11y}
                >
                  {(["attack", "suspected"] as const).map((level) => (
                    <NativeSelectOption key={level} value={level}>
                      {t(`ransomware.form.containAts.${level}`)}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
            <Field
              id="ransomware-maxContained"
              label={t("ransomware.form.maxContained")}
              error={text("maxContained")}
              help={t("ransomware.form.maxContainedHelp")}
            >
              {(a11y) => (
                <Input
                  id="ransomware-maxContained"
                  inputMode="numeric"
                  value={v.maxContained}
                  onChange={(e) => set({ maxContained: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          </div>
        )}
      </Section>
    </CreateSheet>
  );
}
