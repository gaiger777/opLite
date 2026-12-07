// 설정 › 에너지(계획 93-7, 설계 §7.1·§9.4·§14 — 늦게 읽는 조각, 문구 `energy.*`와 함께): 탄소 카드(기본 강도·시간대·주간
// 일정 표·PUE)와 DPM 카드(모드 셋·문턱 두 값과 막대·창·내다보기·최소 켜진 노드·조절·끄기 허용 창·HA 자동 깨우기) + 미리 보기
// (`POST /dpm/preview` — 이 설정이면 무엇을 끄고 깨우나, 노드마다 후보 아닌 까닭 표). 저장은 아래 저장 막대(카드마다
// `PATCH /settings` 하나 — `energy.carbon`은 통째, `energy.dpm`은 바뀐 칸만).
import { useQueryClient } from "@tanstack/react-query";
import { Plus, X } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { useList, useSettings } from "@/api/live";
import { InfoButton } from "@/components/InfoButton";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { energyError } from "@/energy/errors";
import { type DpmPlan, WEEKDAYS } from "@/energy/model";
import { PlanView } from "@/energy/PlanView";
import {
  type CarbonForm,
  carbonErrors,
  carbonFormOf,
  carbonOf,
  DPM_NUMBERS,
  dpmChanges,
  dpmErrors,
  type DpmForm,
  dpmFormOf,
  dpmSettingsOf,
  sameCarbon,
  type SpanForm,
} from "@/energy/settings";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { ChoiceCards, SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

type Errors = Record<string, string>;

/** 서버 기본값의 폼(기본값 배지) */
const defaults = dpmFormOf(dpmSettingsOf(undefined));

function ErrorText({ id, error }: { id: string; error?: string }) {
  const { t } = useTranslation();
  if (!error) return null;
  return (
    <p id={id} role="alert" className="text-xs text-destructive">
      {t(error)}
    </p>
  );
}

/** 숫자 칸 하나(이름·단위·오류) */
function NumberInput({
  id,
  label,
  unit,
  value,
  error,
  disabled,
  onChange,
}: {
  id: string;
  label: string;
  unit?: string;
  value: string;
  error?: string;
  disabled?: boolean;
  onChange(v: string): void;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <Label htmlFor={id} className="text-xs font-normal text-muted-foreground">
        {label}
      </Label>
      <div className="flex items-center gap-1.5">
        <Input
          id={id}
          inputMode="decimal"
          autoComplete="off"
          className="w-24"
          value={value}
          disabled={disabled}
          aria-invalid={!!error}
          aria-describedby={error ? `${id}-error` : undefined}
          onChange={(e) => onChange(e.target.value)}
        />
        {unit && <span className="text-xs text-muted-foreground">{unit}</span>}
      </div>
      <ErrorText id={`${id}-error`} error={error} />
    </div>
  );
}

/**
 * 일정·허용 창 표: 줄마다 요일 일곱(누름 단추)·시작·끝(·강도). 끝이 시작보다 이르면 자정을 넘긴다. 줄을 더하고 뺀다.
 */
function SpanTable({
  id,
  rows,
  errors,
  intensity,
  max,
  disabled,
  onChange,
}: {
  id: string;
  rows: SpanForm[];
  errors: Errors;
  intensity: boolean;
  max: number;
  disabled: boolean;
  onChange(rows: SpanForm[]): void;
}) {
  const { t } = useTranslation();
  const set = (i: number, patch: Partial<SpanForm>) =>
    onChange(rows.map((r, j) => (j === i ? { ...r, ...patch } : r)));
  return (
    <div className="flex flex-col gap-2">
      {rows.length === 0 && (
        <p className="text-[12.5px] text-muted-foreground">{t(`energy.settings.${id}.empty`)}</p>
      )}
      <ul className="flex flex-col gap-2">
        {rows.map((r, i) => {
          const key = `${id}.${i}`;
          return (
            <li
              key={i}
              data-span-row={i}
              className="flex flex-wrap items-end gap-x-3 gap-y-2 rounded-md border px-3 py-2"
            >
              <fieldset className="flex min-w-0 flex-col gap-1">
                <legend className="text-xs text-muted-foreground">
                  {t("energy.settings.days", { n: i + 1 })}
                </legend>
                <div className="flex flex-wrap gap-1">
                  {WEEKDAYS.map((d) => {
                    const on = r.days.includes(d);
                    return (
                      <button
                        key={d}
                        type="button"
                        aria-pressed={on}
                        disabled={disabled}
                        onClick={() =>
                          set(i, {
                            days: on
                              ? r.days.filter((x) => x !== d)
                              : WEEKDAYS.filter((x) => x === d || r.days.includes(x)),
                          })
                        }
                        className={
                          on
                            ? "h-7 min-w-8 rounded-md bg-brand px-1.5 text-xs font-medium text-brand-foreground"
                            : "h-7 min-w-8 rounded-md border px-1.5 text-xs text-muted-foreground"
                        }
                      >
                        {t(`energy.weekday.${d}`)}
                      </button>
                    );
                  })}
                </div>
                <ErrorText id={`${key}-days-error`} error={errors[`${key}.days`]} />
              </fieldset>
              <NumberInput
                id={`${key}-from`}
                label={t("energy.settings.from")}
                value={r.from}
                error={errors[`${key}.from`]}
                disabled={disabled}
                onChange={(from) => set(i, { from })}
              />
              <NumberInput
                id={`${key}-until`}
                label={t("energy.settings.until")}
                value={r.until}
                error={errors[`${key}.until`]}
                disabled={disabled}
                onChange={(until) => set(i, { until })}
              />
              {intensity && (
                <NumberInput
                  id={`${key}-intensity`}
                  label={t("energy.settings.intensity")}
                  unit="g/kWh"
                  value={r.intensity ?? ""}
                  error={errors[`${key}.intensity`]}
                  disabled={disabled}
                  onChange={(v) => set(i, { intensity: v })}
                />
              )}
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                disabled={disabled}
                aria-label={t("energy.settings.removeRow", { n: i + 1 })}
                onClick={() => onChange(rows.filter((_, j) => j !== i))}
              >
                <X />
              </Button>
            </li>
          );
        })}
      </ul>
      <ErrorText id={`${id}-error`} error={errors[id]} />
      {rows.length < max && (
        <Button
          type="button"
          variant="outline"
          size="sm"
          className="self-start"
          disabled={disabled}
          onClick={() =>
            onChange([
              ...rows,
              {
                days: ["mon", "tue", "wed", "thu", "fri"],
                from: id === "windows" ? "20:00" : "09:00",
                until: id === "windows" ? "07:00" : "18:00",
                ...(intensity && { intensity: "" }),
              },
            ])
          }
        >
          <Plus />
          {t(`energy.settings.${id}.add`)}
        </Button>
      )}
    </div>
  );
}

/** 탄소 카드 */
function CarbonCard({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const busy = useSettingsBusy();
  const saved = carbonFormOf(settings.data?.spec.energy?.carbon);
  const [draft, setDraft] = useState<CarbonForm | null>(null);
  const [errors, setErrors] = useState<Errors>({});
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  const f = draft ?? saved;
  const set = (patch: Partial<CarbonForm>) => setDraft({ ...f, ...patch });
  const title = t("energy.settings.carbon.title");
  const dirty = draft !== null && !sameCarbon(draft, saved);

  useSaveUnit({
    id: "energy-carbon",
    order,
    title,
    changes: dirty ? [t("energy.settings.carbon.change")] : [],
    validate() {
      const found = carbonErrors(f);
      setErrors(found);
      if (Object.keys(found).length > 0) setOpen(true);
      return Object.keys(found).length === 0;
    },
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, { energy: { carbon: carbonOf(f) } });
        setDraft(null);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setDraft(null);
      setErrors({});
      setError(null);
    },
  });

  const off = !write || busy;
  return (
    <SettingsCard
      id="energy-carbon"
      title={title}
      sub={t("energy.settings.carbon.sub")}
      actions={
        <InfoButton topic="energy.carbon" label={title} line={t("energy.settings.carbon.help")} />
      }
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="carbon-on"
        name={t("energy.settings.carbon.on")}
        description={t("energy.settings.carbon.onShort")}
        value={
          f.on
            ? t("energy.settings.carbon.value", { g: f.intensity || "—" })
            : t("energy.settings.carbon.none")
        }
        badge={f.on ? undefined : "default"}
        control={
          <Switch
            aria-labelledby="setting-carbon-on-name"
            checked={f.on}
            disabled={off}
            onCheckedChange={(on) => {
              set({ on, ...(on && !f.intensity && { intensity: "424" }) });
              setOpen(on);
            }}
          />
        }
      />
      {f.on && (
        <SettingRow
          id="carbon-detail"
          name={t("energy.settings.carbon.detail")}
          description={t("energy.settings.carbon.detailShort")}
          value={[
            f.timezone || "UTC",
            t("energy.settings.carbon.rows", { count: f.schedule.length }),
            f.pue ? `PUE ${f.pue}` : null,
          ]
            .filter(Boolean)
            .join(" · ")}
          canChange={write}
          open={open}
          onOpenChange={setOpen}
        >
          <div className="flex flex-wrap gap-x-5 gap-y-3">
            <NumberInput
              id="carbon-intensity"
              label={t("energy.settings.intensityBase")}
              unit="g CO₂e/kWh"
              value={f.intensity}
              error={errors.intensity}
              disabled={off}
              onChange={(intensity) => set({ intensity })}
            />
            <div className="flex min-w-0 flex-col gap-1">
              <Label
                htmlFor="carbon-timezone"
                className="text-xs font-normal text-muted-foreground"
              >
                {t("energy.settings.timezone")}
              </Label>
              <Input
                id="carbon-timezone"
                autoComplete="off"
                spellCheck={false}
                className="w-48"
                placeholder="Asia/Seoul"
                value={f.timezone}
                disabled={off}
                aria-invalid={!!errors.timezone}
                aria-describedby={errors.timezone ? "carbon-timezone-error" : undefined}
                onChange={(e) => set({ timezone: e.target.value })}
              />
              <ErrorText id="carbon-timezone-error" error={errors.timezone} />
            </div>
            <NumberInput
              id="carbon-pue"
              label={t("energy.settings.pue")}
              value={f.pue}
              error={errors.pue}
              disabled={off}
              onChange={(pue) => set({ pue })}
            />
          </div>
          <p className="text-[12.5px] text-muted-foreground">{t("energy.settings.scheduleHelp")}</p>
          <SpanTable
            id="schedule"
            rows={f.schedule}
            errors={errors}
            intensity
            max={64}
            disabled={off}
            onChange={(schedule) => set({ schedule })}
          />
        </SettingRow>
      )}
    </SettingsCard>
  );
}

/** 문턱 막대: 0~100 % 위에 낮음(끄기)·높음(깨우기) 자리 */
function ThresholdBar({ low, high }: { low: number; high: number }) {
  const { t } = useTranslation();
  const ok = Number.isFinite(low) && Number.isFinite(high) && low < high;
  if (!ok) return null;
  return (
    <div
      role="img"
      aria-label={t("energy.settings.bar", { low, high })}
      className="relative h-3 w-full max-w-md overflow-hidden rounded-full bg-muted"
    >
      <span className="absolute inset-y-0 left-0 bg-success/50" style={{ width: `${low}%` }} />
      <span className="absolute inset-y-0 bg-warning/50" style={{ left: `${high}%`, right: 0 }} />
    </div>
  );
}

/** DPM 카드 */
function DpmCard({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const nodes = useList("node");
  const busy = useSettingsBusy();
  const saved = dpmFormOf(dpmSettingsOf(settings.data?.spec.energy));
  const [draft, setDraft] = useState<DpmForm | null>(null);
  const [errors, setErrors] = useState<Errors>({});
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const [preview, setPreview] = useState<{ plan?: DpmPlan; error?: string; busy?: boolean }>({});
  const previewTitle = useId();
  const f = draft ?? saved;
  const set = (patch: Partial<DpmForm>) => {
    setDraft({ ...f, ...patch });
    setPreview({});
  };
  const changes = dpmChanges(f, saved);
  const changed = Object.keys(changes);
  const title = t("energy.settings.dpm.title");

  useSaveUnit({
    id: "energy-dpm",
    order,
    title,
    changes: changed.map((k) => t(`energy.settings.field.${k}`)),
    validate() {
      const found = dpmErrors(f);
      setErrors(found);
      return Object.keys(found).length === 0;
    },
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, {
          energy: { dpm: changes as Record<string, never> },
        });
        setDraft(null);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setDraft(null);
      setErrors({});
      setError(null);
      setPreview({});
    },
  });

  async function runPreview() {
    const found = dpmErrors(f);
    setErrors(found);
    if (Object.keys(found).length > 0) return;
    setPreview({ busy: true });
    try {
      const res = await call(
        api.POST("/dpm/preview", { body: { settings: changes as Record<string, never> } }),
      );
      setPreview({ plan: res.plan });
    } catch (err) {
      setPreview({ error: energyError(t, err) });
    }
  }

  const off = !write || busy;
  const names = new Map((nodes.data ?? []).map((n) => [n.id, n.name]));
  const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
  const row = (id: string, keys: (keyof DpmForm)[], children: React.ReactNode, value: string) => (
    <SettingRow
      id={`dpm-${id}`}
      name={t(`energy.settings.dpm.${id}`)}
      description={t(`energy.settings.dpm.${id}Short`)}
      value={value}
      badge={keys.every((k) => same(f[k], defaults[k])) ? "default" : undefined}
      canChange={write}
      open={open === id || keys.some((k) => errors[k as string])}
      onOpenChange={(o) => setOpen(o ? id : null)}
    >
      {children}
    </SettingRow>
  );
  const num = (k: (typeof DPM_NUMBERS)[number], unit?: string) => (
    <NumberInput
      key={k}
      id={`dpm-${k}`}
      label={t(`energy.settings.field.${k}`)}
      unit={unit}
      value={f[k]}
      error={errors[k]}
      disabled={off}
      onChange={(v) => set({ [k]: v })}
    />
  );
  const min = t("energy.unit.min");
  const modeId = "setting-dpm-mode-name";
  return (
    <SettingsCard
      id="energy-dpm"
      title={title}
      sub={t("energy.settings.dpm.sub")}
      actions={<InfoButton topic="energy.dpm" label={title} line={t("energy.settings.dpm.help")} />}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="dpm-mode"
        name={t("energy.settings.dpm.mode")}
        description={t("energy.settings.dpm.modeShort")}
        value={t(`energy.mode.${f.mode}`)}
        badge={f.mode === "off" ? "default" : undefined}
      >
        <ChoiceCards
          name="dpm-mode"
          labelledBy={modeId}
          value={f.mode}
          disabled={off}
          choices={(["off", "recommend", "auto"] as const).map((m) => ({
            value: m,
            label: t(`energy.mode.${m}`),
            description: t(`energy.settings.dpm.modeHint.${m}`),
          }))}
          onChange={(mode) => set({ mode })}
        />
      </SettingRow>
      {row(
        "thresholds",
        ["target_low_pct", "target_high_pct"],
        <>
          <div className="flex flex-wrap gap-x-5 gap-y-3">
            {num("target_low_pct", "%")}
            {num("target_high_pct", "%")}
          </div>
          <ThresholdBar low={Number(f.target_low_pct)} high={Number(f.target_high_pct)} />
        </>,
        `${f.target_low_pct} % / ${f.target_high_pct} %`,
      )}
      {row(
        "windows",
        ["off_window_mins", "on_window_mins", "lookahead_hours", "require_history"],
        <>
          <div className="flex flex-wrap gap-x-5 gap-y-3">
            {num("off_window_mins", min)}
            {num("on_window_mins", min)}
            {num("lookahead_hours", t("energy.unit.h"))}
          </div>
          <div className="flex items-center gap-2">
            <Checkbox
              id="dpm-require-history"
              checked={f.require_history}
              disabled={off}
              onCheckedChange={(v) => set({ require_history: v === true })}
            />
            <Label htmlFor="dpm-require-history" className="font-normal">
              {t("energy.settings.field.require_history")}
            </Label>
          </div>
        </>,
        t("energy.settings.dpm.windowsValue", {
          off: f.off_window_mins,
          on: f.on_window_mins,
        }),
      )}
      {row(
        "limits",
        ["min_on_hosts", "off_cooldown_mins", "min_on_mins", "max_cycles_per_day"],
        <div className="flex flex-wrap gap-x-5 gap-y-3">
          {num("min_on_hosts")}
          {num("off_cooldown_mins", min)}
          {num("min_on_mins", min)}
          {num("max_cycles_per_day")}
        </div>,
        t("energy.settings.dpm.limitsValue", { hosts: f.min_on_hosts }),
      )}
      {row(
        "allowed",
        ["windows"],
        <SpanTable
          id="windows"
          rows={f.windows}
          errors={errors}
          intensity={false}
          max={16}
          disabled={off}
          onChange={(windows) => set({ windows })}
        />,
        f.windows.length === 0
          ? t("energy.settings.dpm.anytime")
          : t("energy.settings.carbon.rows", { count: f.windows.length }),
      )}
      <SettingRow
        id="dpm-ha"
        name={t("energy.settings.field.auto_wake_for_ha")}
        description={t("energy.settings.dpm.haShort")}
        value={f.auto_wake_for_ha ? t("energy.on") : t("energy.off")}
        badge={f.auto_wake_for_ha ? "default" : undefined}
        control={
          <Switch
            aria-labelledby="setting-dpm-ha-name"
            checked={f.auto_wake_for_ha}
            disabled={off}
            onCheckedChange={(v) => set({ auto_wake_for_ha: v })}
          />
        }
      />
      <div className="flex flex-col gap-3 px-4 py-3.5 sm:px-[18px]">
        <div className="flex flex-wrap items-center gap-2">
          <h3 id={previewTitle} className="text-[13.5px] font-medium">
            {t("energy.settings.preview.title")}
          </h3>
          <span className="flex-1" />
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={preview.busy}
            onClick={() => void runPreview()}
          >
            {t("energy.settings.preview.run")}
          </Button>
        </div>
        <p className="text-[12.5px] text-muted-foreground">
          {t(
            changed.length > 0
              ? "energy.settings.preview.withChanges"
              : "energy.settings.preview.short",
          )}
        </p>
        {preview.error && (
          <p role="alert" className="text-sm text-destructive">
            {preview.error}
          </p>
        )}
        {preview.plan && (
          <div role="status" data-dpm-preview>
            <PlanView plan={preview.plan} names={names} />
          </div>
        )}
      </div>
    </SettingsCard>
  );
}

/**
 * 설정 › 에너지: 모든 노드가 `power-metrics`를 알면 탄소 카드, `dpm`을 알면 DPM 카드(옛 서버면 없음 — 부르는 쪽이 거른다).
 */
export function EnergySection({
  write,
  order,
  carbon,
  dpm,
}: {
  write: boolean;
  order: number;
  carbon: boolean;
  dpm: boolean;
}) {
  const settings = useSettings();
  if (!settings.data) return null;
  return (
    <>
      {carbon && <CarbonCard write={write} order={order} />}
      {dpm && <DpmCard write={write} order={order + 0.5} />}
    </>
  );
}
