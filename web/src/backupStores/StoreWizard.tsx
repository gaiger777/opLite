import { useTranslation } from "react-i18next";

import type { Weekday } from "@/api/types";
import { WEEKDAYS } from "@/backups/jobs";
import type { EncryptionChoice, StoreForm, VerifyMode } from "@/backupStores/stores";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";

// 저장소 칸 조각(만들기 작성기 `storage/create/StoreCreate`와 설정 서랍 `StoreSheet`가 함께 쓴다): 요일·잠금 날 수·검증 정책·암호화.
export const TEXTAREA =
  "w-full min-w-0 rounded-lg border border-input bg-transparent px-2.5 py-1 font-mono text-xs break-all outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30";

/** 요일 칸들(비면 매일) */
export function DaysField({
  id,
  legend,
  days,
  onChange,
}: {
  id: string;
  legend: string;
  days: Weekday[];
  onChange(days: Weekday[]): void;
}) {
  const { t } = useTranslation();
  return (
    <fieldset className="flex flex-col gap-1.5">
      <legend className="mb-1.5 text-sm font-medium">{legend}</legend>
      <div className="flex flex-wrap gap-3">
        {WEEKDAYS.map((day) => (
          <div key={day} className="flex items-center gap-1.5">
            <Checkbox
              id={`${id}-${day}`}
              checked={days.includes(day)}
              onCheckedChange={(on) =>
                onChange(on === true ? [...days, day] : days.filter((d) => d !== day))
              }
            />
            <Label htmlFor={`${id}-${day}`}>{t(`backupJobs.day.${day}`)}</Label>
          </div>
        ))}
      </div>
      <p className="text-xs text-muted-foreground">{t("backupJobs.daysHint")}</p>
    </fieldset>
  );
}

/**
 * 불변 정책 날 수 칸(계획 78 — 마법사 ③과 설정 대화상자): 비면 끔. 정책은 늘리기만 되므로 지금 값(`current`)보다 작게
 * 고르지 못하고(`min`), 줄일 수 없다는 경고를 늘 보인다.
 */
export function ImmutableField({
  id,
  value,
  current,
  error,
  onChange,
}: {
  id: string;
  value: string;
  current?: number;
  error?: string;
  onChange(value: string): void;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-1.5">
      <Field
        id={id}
        label={t("backupStores.immutable")}
        error={error}
        errorValues={current !== undefined ? { days: String(current) } : undefined}
        help={t(
          current !== undefined ? "help.backupStores.immutableSet" : "help.backupStores.immutable",
          { days: current },
        )}
        info="backupStores.immutable"
      >
        {(a11y) => (
          <Input
            id={id}
            type="number"
            inputMode="numeric"
            min={current ?? 1}
            max={3650}
            placeholder={t("backupStores.immutablePlaceholder")}
            value={value}
            onChange={(e) => onChange(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <p className="rounded-md border border-warning/40 bg-warning-soft px-3 py-2 text-xs text-warning-fg">
        {t("backups.policy.warning")}
      </p>
    </div>
  );
}

/** 검증 정책 칸(마법사 ③과 설정 대화상자가 함께 쓴다) */
export function VerifyFields({
  id,
  form,
  errors,
  onChange,
}: {
  id: string;
  form: Pick<
    StoreForm,
    "verify" | "verifyAt" | "verifyDays" | "reverifyDays" | "verifyMode" | "verifyNew"
  >;
  errors: Record<string, string>;
  onChange(part: Partial<StoreForm>): void;
}) {
  const { t } = useTranslation();
  return (
    <>
      <div className="flex items-center gap-2">
        <Checkbox
          id={`${id}-on`}
          checked={form.verify}
          onCheckedChange={(on) => onChange({ verify: on === true })}
        />
        <Label htmlFor={`${id}-on`}>{t("backupStores.verifyScheduled")}</Label>
      </div>
      {form.verify && (
        <>
          <Field
            id={`${id}-at`}
            label={t("backupStores.verifyAt")}
            error={errors.verifyAt}
            help={t("backupJobs.atHint")}
          >
            {(a11y) => (
              <Input
                id={`${id}-at`}
                placeholder="06:00"
                value={form.verifyAt}
                onChange={(e) => onChange({ verifyAt: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <DaysField
            id={`${id}-day`}
            legend={t("backupStores.verifyDays")}
            days={form.verifyDays}
            onChange={(verifyDays) => onChange({ verifyDays })}
          />
          <Field
            id={`${id}-reverify`}
            label={t("backupStores.reverifyDays")}
            error={errors.reverifyDays}
            help={t("backupStores.reverifyHint")}
          >
            {(a11y) => (
              <Input
                id={`${id}-reverify`}
                inputMode="numeric"
                value={form.reverifyDays}
                onChange={(e) => onChange({ reverifyDays: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <Field
            id={`${id}-mode`}
            label={t("backupStores.verifyMode")}
            help={t("help.backupStores.verifyMode")}
          >
            {(a11y) => (
              <NativeSelect
                id={`${id}-mode`}
                className="w-full"
                value={form.verifyMode}
                onChange={(e) => onChange({ verifyMode: e.target.value as VerifyMode })}
                {...a11y}
              >
                {(["full", "metadata"] as const).map((mode) => (
                  <NativeSelectOption key={mode} value={mode}>
                    {t(`backupStores.mode.${mode}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
          <div className="flex items-center gap-2">
            <Checkbox
              id={`${id}-new`}
              checked={form.verifyNew}
              onCheckedChange={(on) => onChange({ verifyNew: on === true })}
            />
            <Label htmlFor={`${id}-new`}>{t("backupStores.verifyNew")}</Label>
          </div>
        </>
      )}
    </>
  );
}

interface StepProps {
  form: StoreForm;
  errors: Record<string, string>;
  onChange(part: Partial<StoreForm>): void;
}

/** 암호화 칸(만들기 작성기의 암호화 창 — `storage/create/StoreCreate`) */
export function EncryptionStep({ form, errors, onChange }: StepProps) {
  const { t } = useTranslation();
  const choices: EncryptionChoice[] = form.readOnly
    ? ["none", "recovery", "escrow"]
    : ["none", "generate", "recovery", "escrow"];
  const wraps =
    !form.readOnly && (form.encryption === "generate" || form.encryption === "recovery");
  return (
    <>
      <fieldset className="flex flex-col gap-2">
        {/* 구획 제목(ⓘ 포함)이 이름을 보인다 — 묶음 이름은 읽어 주기에만 */}
        <legend className="sr-only">{t("backupStores.encryption")}</legend>
        {choices.map((choice) => (
          <label key={choice} className="flex items-start gap-2 text-sm">
            <input
              type="radio"
              name="store-encryption"
              value={choice}
              checked={form.encryption === choice}
              onChange={() => onChange({ encryption: choice })}
              className="mt-1"
            />
            <span className="flex flex-col">
              <span className="font-medium">{t(`backupStores.encrypt.${choice}`)}</span>
              <span className="text-xs text-muted-foreground">
                {t(`backupStores.encryptHint.${choice}`)}
              </span>
            </span>
          </label>
        ))}
      </fieldset>
      {form.encryption === "recovery" && (
        <Field
          id="store-recovery-key"
          label={t("backupStores.key.recoveryKey")}
          error={errors.recoveryKey}
          help={t("backupStores.recoveryKeyHint")}
        >
          {(a11y) => (
            <Input
              id="store-recovery-key"
              autoComplete="off"
              spellCheck={false}
              placeholder="OPK1-…"
              className="font-mono"
              value={form.recoveryKey}
              onChange={(e) => onChange({ recoveryKey: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
      {form.encryption === "escrow" && (
        <Field
          id="store-unlock"
          label={t("backupStores.unlockPassphrase")}
          error={errors.unlockPassphrase}
          help={t("backupStores.unlockHint")}
        >
          {(a11y) => (
            <Input
              id="store-unlock"
              type="password"
              autoComplete="new-password"
              value={form.unlockPassphrase}
              onChange={(e) => onChange({ unlockPassphrase: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
      {wraps && (
        <Field
          id="store-escrow"
          label={t("backupStores.escrowPassphrase")}
          error={errors.escrowPassphrase}
          help={t("backupStores.escrowHint")}
        >
          {(a11y) => (
            <Input
              id="store-escrow"
              type="password"
              autoComplete="new-password"
              value={form.escrowPassphrase}
              onChange={(e) => onChange({ escrowPassphrase: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
    </>
  );
}
