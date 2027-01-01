import { useTranslation } from "react-i18next";

import type { Weekday } from "@/api/types";
import { browserOffset, offsetName, WEEKDAYS } from "@/backups/jobs";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useClusterFeature } from "@/flows/feature";
import { hasTime, type ScheduleRow, SNAPSHOT_TIME } from "@/snapshots/schedule";

/** 예약 스냅샷의 주기·시각·요일·보존 개수(VM 수정과 스냅샷 메뉴가 함께 쓴다). `off`면 "사용 안 함"도 고른다. */
export function ScheduleFields({
  row,
  errors,
  off = false,
  onChange,
}: {
  row: ScheduleRow;
  /** `scheduleErrors`의 번역 키 */
  errors: { keep?: string; days?: string };
  off?: boolean;
  onChange(patch: Partial<ScheduleRow>): void;
}) {
  const { t } = useTranslation();
  // 옛 노드가 섞인 클러스터는 시각을 받지 않는다.
  const timed = useClusterFeature(SNAPSHOT_TIME) !== "no" && hasTime(row);
  const days = row.days ?? [];
  const toggle = (day: Weekday) =>
    onChange({ days: WEEKDAYS.filter((d) => (d === day) !== days.includes(d)) });
  return (
    <>
      <Field
        id="vm-schedule-every"
        label={t("vmForm.scheduleEvery")}
        help={t("vmForm.scheduleNote")}
        info="vmForm.schedule"
      >
        {(a11y) => (
          <NativeSelect
            id="vm-schedule-every"
            {...a11y}
            className="w-full"
            value={row.every}
            onChange={(e) => onChange({ every: e.target.value as ScheduleRow["every"] })}
          >
            {off && <NativeSelectOption value="off">{t("vmForm.scheduleOff")}</NativeSelectOption>}
            {(["hourly", "daily", "weekly"] as const).map((every) => (
              <NativeSelectOption key={every} value={every}>
                {t(`snapshots.every.${every}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {timed && (
        <Field
          id="vm-schedule-at"
          label={t("vmForm.scheduleAt", { zone: offsetName(browserOffset()) })}
          help={t("vmForm.scheduleAtNote")}
        >
          {(a11y) => (
            <Input
              id="vm-schedule-at"
              {...a11y}
              type="time"
              value={row.at ?? ""}
              onChange={(e) => onChange({ at: e.target.value })}
            />
          )}
        </Field>
      )}
      {timed && row.every === "weekly" && row.at && (
        <fieldset
          className="flex flex-col gap-1.5 sm:col-span-2"
          aria-describedby={errors.days && "vm-schedule-days-error"}
        >
          <legend className="mb-1.5 text-sm font-medium">{t("vmForm.scheduleDays")}</legend>
          <div className="flex flex-wrap gap-3">
            {WEEKDAYS.map((day) => (
              <div key={day} className="flex items-center gap-1.5">
                <Checkbox
                  id={`vm-schedule-${day}`}
                  checked={days.includes(day)}
                  onCheckedChange={() => toggle(day)}
                />
                <Label htmlFor={`vm-schedule-${day}`}>{t(`backupJobs.day.${day}`)}</Label>
              </div>
            ))}
          </div>
          {errors.days && (
            <p id="vm-schedule-days-error" className="text-xs text-destructive">
              {t(errors.days)}
            </p>
          )}
        </fieldset>
      )}
      {/* 끄면 보관 개수는 쓰지 않으므로 묻지 않는다. */}
      {row.every !== "off" && (
        <Field
          id="vm-schedule-keep"
          label={t("vmForm.scheduleKeep")}
          error={errors.keep}
          help={t("help.vmForm.scheduleKeep")}
        >
          {(a11y) => (
            <Input
              id="vm-schedule-keep"
              {...a11y}
              type="number"
              min={1}
              max={100}
              value={row.keep}
              onChange={(e) => onChange({ keep: e.target.value })}
            />
          )}
        </Field>
      )}
    </>
  );
}
