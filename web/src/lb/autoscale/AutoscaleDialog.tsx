import { useQueryClient } from "@tanstack/react-query";
import { type RefObject, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import {
  type AutoscaleForm,
  autoscaleForm,
  checkAutoscale,
  sourceChoices,
} from "@/lb/autoscale/autoscale";
import { type LoadBalancer, refreshLbs } from "@/lb/lb";

/** 자동 확장 설정(계획 156): 복제할 VM·최대 수, 바쁠 때 늘리기, 한가할 때 줄이기 */
export function AutoscaleDialog({
  lb,
  returnFocus,
  onClose,
}: {
  lb: LoadBalancer;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const id = useId();
  const choices = sourceChoices(lb);
  const old = lb.spec.autoscale;
  const locked = (lb.status.autoscale?.clones ?? []).length > 0;
  const [form, setForm] = useState(() =>
    autoscaleForm(old, choices.length === 1 ? choices[0]?.[0] : undefined),
  );
  const [tried, setTried] = useState(false);
  const { errors, value } = checkAutoscale(form);
  const set = (change: Partial<AutoscaleForm>) => setForm((f) => ({ ...f, ...change }));
  const errorOf = (key: keyof AutoscaleForm) => (tried ? errors[key] : undefined);

  async function submit() {
    setTried(true);
    if (Object.keys(errors).length > 0) {
      return false;
    }
    await call(
      api.PATCH("/load-balancers/{key}", {
        params: { path: { key: lb.id } },
        body: { autoscale: value },
      }),
    );
    await refreshLbs(queryClient);
    toast.success(t("lbAutoscale.saved", { name: lb.name }));
  }

  const number = (key: keyof AutoscaleForm, label: string, help?: string) => (
    <Field id={`${id}-${key}`} label={t(label)} error={errorOf(key)} help={help && t(help)}>
      {(a11y) => (
        <Input
          id={`${id}-${key}`}
          inputMode="numeric"
          value={String(form[key])}
          onChange={(e) => set({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  const check = (key: "enabled" | "useCpu" | "useMemory", label: string, help?: string) => {
    const error = errorOf(key);
    const hint = `${id}-${key}-hint`;
    return (
      <div className="flex flex-col gap-1">
        <Label className="flex items-center gap-2">
          <Checkbox
            checked={form[key]}
            onCheckedChange={(on) => set({ [key]: on === true })}
            aria-invalid={error ? true : undefined}
            aria-describedby={error || help ? hint : undefined}
          />
          {t(label)}
        </Label>
        {(error || help) && (
          <p
            id={hint}
            className={error ? "text-xs text-destructive" : "text-xs text-muted-foreground"}
          >
            {t(error ?? help!)}
          </p>
        )}
      </div>
    );
  };
  const group = (title: string, hint: string, children: React.ReactNode) => (
    <fieldset className="flex flex-col gap-3 rounded-lg border p-3">
      <legend className="px-1 text-sm font-medium">{t(title)}</legend>
      <p className="text-xs text-muted-foreground">{t(hint)}</p>
      {children}
    </fieldset>
  );

  return (
    <FormDialog
      title={t("lbAutoscale.dialogTitle", { name: lb.name })}
      description={t("lbAutoscale.intro")}
      submitLabel={t("lbAutoscale.save")}
      submitDisabled={choices.length === 0 && !old}
      size="lg"
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {old && check("enabled", "lbAutoscale.enabled", "lbAutoscale.enabledHint")}
      <Field
        id={`${id}-source`}
        label={t("lbAutoscale.source")}
        error={errorOf("source")}
        help={t(
          locked
            ? "lbAutoscale.sourceLocked"
            : choices.length === 0
              ? "lbAutoscale.noSource"
              : "lbAutoscale.sourceHint",
        )}
      >
        {(a11y) => (
          <NativeSelect
            id={`${id}-source`}
            className="w-full"
            value={form.source}
            disabled={locked}
            onChange={(e) => set({ source: e.target.value })}
            {...a11y}
          >
            <NativeSelectOption value="" disabled>
              {t("lbAutoscale.choose")}
            </NativeSelectOption>
            {form.source && !choices.some(([vm]) => vm === form.source) && (
              <NativeSelectOption value={form.source}>
                {t("lbAutoscale.hiddenVm")}
              </NativeSelectOption>
            )}
            {choices.map(([vm, name]) => (
              <NativeSelectOption key={vm} value={vm}>
                {name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {number("max", "lbAutoscale.max", "lbAutoscale.maxHint")}
      {group(
        "lbAutoscale.out",
        "lbAutoscale.outHint",
        <>
          {check("useCpu", "lbAutoscale.useCpu")}
          {form.useCpu && number("cpu", "lbAutoscale.cpuPercent")}
          {check("useMemory", "lbAutoscale.useMemory", "lbAutoscale.memoryHint")}
          {form.useMemory && number("memory", "lbAutoscale.memoryPercent")}
          {number("outMinutes", "lbAutoscale.minutes")}
        </>,
      )}
      {group(
        "lbAutoscale.in",
        "lbAutoscale.inHint",
        <>
          {number("inPercent", "lbAutoscale.inPercent")}
          {number("inMinutes", "lbAutoscale.minutes")}
        </>,
      )}
      <p className="text-xs text-muted-foreground">{t("lbAutoscale.note")}</p>
    </FormDialog>
  );
}
