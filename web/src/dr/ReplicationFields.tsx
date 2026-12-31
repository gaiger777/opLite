import { useId } from "react";
import { useTranslation } from "react-i18next";

import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import type { ReplicationDraft } from "@/dr/model";

/** 연속 복제 설정(계획 196): 켜기, 간격, 보존할 복구 지점 수, 속도 상한, 파일 시스템 고정. 계획 탭과 새 계획이 함께 쓴다. */
export function ReplicationFields({
  value,
  errors,
  onChange,
}: {
  value: ReplicationDraft;
  /** `validate`의 `rep.*` */
  errors: Record<string, string>;
  onChange(value: ReplicationDraft): void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const field = (key: "minutes" | "last" | "hourly" | "daily" | "bandwidth") => (
    <Field
      id={`${id}-${key}`}
      label={t(`dr.replication.${key}`)}
      error={errors[`rep.${key}`]}
      help={t(`dr.replication.${key}Hint`)}
    >
      {(a11y) => (
        <Input
          id={`${id}-${key}`}
          inputMode="decimal"
          autoComplete="off"
          value={value[key]}
          onChange={(e) => onChange({ ...value, [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  const check = (key: "on" | "quiesce") => (
    <div className="flex items-center gap-2">
      <Checkbox
        id={`${id}-${key}`}
        checked={value[key]}
        onCheckedChange={(v) => onChange({ ...value, [key]: v === true })}
      />
      <Label htmlFor={`${id}-${key}`} className="text-sm font-normal">
        {t(`dr.replication.${key}`)}
      </Label>
    </div>
  );
  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center gap-1">
        {check("on")}
        <InfoButton topic="dr.replication" label={t("dr.replication.title")} />
      </div>
      <p className="text-xs text-muted-foreground">
        {t(value.on ? "dr.replication.onHint" : "dr.replication.offHint")}
      </p>
      {value.on && (
        <>
          <div className="grid gap-3 sm:grid-cols-2">
            {field("minutes")}
            {field("bandwidth")}
          </div>
          <fieldset className="grid gap-3 sm:grid-cols-3">
            <legend className="mb-1.5 text-sm font-medium">{t("dr.replication.keep")}</legend>
            {field("last")}
            {field("hourly")}
            {field("daily")}
          </fieldset>
          {check("quiesce")}
        </>
      )}
    </div>
  );
}
