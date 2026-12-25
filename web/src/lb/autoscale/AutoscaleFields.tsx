import { useTranslation } from "react-i18next";

import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import type { AutoscaleErrors, AutoscaleForm } from "@/lb/autoscale/autoscale";

/** 자동 확장의 설정 칸들: 서랍의 설정 창과 부하 분산기 만들기가 함께 쓴다. 칸 id는 `<id>-<칸>`이다. */
export function AutoscaleFields({
  id,
  form,
  set,
  errors,
  choices,
  locked = false,
  pausable = false,
}: {
  id: string;
  form: AutoscaleForm;
  set(change: Partial<AutoscaleForm>): void;
  errors: AutoscaleErrors;
  /** 복제할 수 있는 VM(id, 이름) */
  choices: [string, string][];
  /** 복제가 있어 원본을 바꿀 수 없음 */
  locked?: boolean;
  /** 이미 있는 설정: 멈추기 칸을 보인다 */
  pausable?: boolean;
}) {
  const { t } = useTranslation();
  const number = (key: keyof AutoscaleForm, label: string, help?: string) => (
    <Field id={`${id}-${key}`} label={t(label)} error={errors[key]} help={help && t(help)}>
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
    const error = errors[key];
    const hint = `${id}-${key}-hint`;
    return (
      <div className="flex flex-col gap-1">
        <Label className="flex items-center gap-2">
          <Checkbox
            id={`${id}-${key}`}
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
    <>
      {pausable && check("enabled", "lbAutoscale.enabled", "lbAutoscale.enabledHint")}
      <Field
        id={`${id}-source`}
        label={t("lbAutoscale.source")}
        error={errors.source}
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
    </>
  );
}
