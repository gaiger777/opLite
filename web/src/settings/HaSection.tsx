import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useSettings } from "@/api/live";
import type { Settings, SettingsPatch, ShutdownPolicy } from "@/api/types";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

type ReserveKind = "none" | "nodes" | "percent";

/** 서버의 범위: 노드 1~8대, 1~90%, 동시 시작 1~32(기본 4) */
const RESERVE_MAX: Record<Exclude<ReserveKind, "none">, number> = { nodes: 8, percent: 90 };
const MAX_CONCURRENCY = 32;
const DEFAULT_CONCURRENCY = 4;
/** 플랩 감지(계획 117): 끊김 2~20번(기본 3), 기간 60~86400초(기본 600 — 칸은 분) */
const FLAP_COUNT = { min: 2, max: 20, default: 3 };
const FLAP_SECS = { min: 60, max: 86_400, default: 600 };

const POLICIES: ShutdownPolicy[] = ["conditional", "freeze", "failover", "migrate"];

interface HaValues {
  kind: ReserveKind;
  amount: string;
  concurrency: string;
  /** 호스트 종료 때 HA VM(기본 conditional은 저장하지 않으므로 없으면 기본이다) */
  policy: ShutdownPolicy;
  flapCount: string;
  /** 플랩 기간(분) */
  flapMinutes: string;
  premigrate: boolean;
}

/** 저장된 설정의 폼 값. 예약·동시 시작은 기본이면 저장하지 않으므로 없으면 기본이다. */
function fromSpec(spec: Settings["spec"]): HaValues {
  const reserve = spec.ha_reserve;
  const kind: ReserveKind = !reserve ? "none" : "nodes" in reserve ? "nodes" : "percent";
  const amount = !reserve ? "" : "nodes" in reserve ? reserve.nodes : reserve.percent;
  return {
    kind,
    amount: String(amount),
    concurrency: String(spec.ha_start_concurrency ?? DEFAULT_CONCURRENCY),
    policy: spec.shutdown_policy ?? "conditional",
    flapCount: String(spec.ha_flap?.count ?? FLAP_COUNT.default),
    flapMinutes: String((spec.ha_flap?.window_secs ?? FLAP_SECS.default) / 60),
    premigrate: spec.ha_flap?.premigrate ?? false,
  };
}

function intIn(value: string, min: number, max: number): boolean {
  const n = Number(value);
  return /^\d+$/.test(value) && n >= min && n <= max;
}

/** 분 칸의 초. 초 단위로 떨어지지 않거나 범위 밖이면 null */
function flapSecs(minutes: string): number | null {
  const secs = Number(minutes) * 60;
  return /^\d+(\.\d+)?$/.test(minutes) &&
    Number.isInteger(secs) &&
    secs >= FLAP_SECS.min &&
    secs <= FLAP_SECS.max
    ? secs
    : null;
}

type ErrorField = "amount" | "concurrency" | "flapCount" | "flapMinutes";

/** 입력 오류(번역 키). 없으면 빈 객체 */
export function haErrors(v: HaValues): Partial<Record<ErrorField, string>> {
  return {
    ...(v.kind !== "none" &&
      !intIn(v.amount, 1, RESERVE_MAX[v.kind]) && { amount: `settings.ha.errors.${v.kind}` }),
    ...(!intIn(v.concurrency, 1, MAX_CONCURRENCY) && {
      concurrency: "settings.ha.errors.concurrency",
    }),
    ...(!intIn(v.flapCount, FLAP_COUNT.min, FLAP_COUNT.max) && {
      flapCount: "settingsUi.ha.flapErrors.count",
    }),
    ...(flapSecs(v.flapMinutes) === null && { flapMinutes: "settingsUi.ha.flapErrors.minutes" }),
  };
}

type Row = "reserve" | "policy" | "concurrency" | "flap";

/** 바뀐 줄 */
function changedRows(v: HaValues, current: HaValues): Row[] {
  return [
    ...(v.kind !== current.kind || (v.kind !== "none" && v.amount !== current.amount)
      ? (["reserve"] as const)
      : []),
    ...(v.policy !== current.policy ? (["policy"] as const) : []),
    ...(v.concurrency !== current.concurrency ? (["concurrency"] as const) : []),
    ...(v.flapCount !== current.flapCount ||
    v.flapMinutes !== current.flapMinutes ||
    v.premigrate !== current.premigrate
      ? (["flap"] as const)
      : []),
  ];
}

/** 폼 값의 설정 바꾸기: 바뀐 칸만 보낸다(종료 정책을 모르는 옛 노드가 있어도 예약만 바꿀 수 있게). */
export function haPatch(v: HaValues, current: HaValues): SettingsPatch {
  const rows = changedRows(v, current);
  const amount = Number(v.amount);
  return {
    ...(rows.includes("reserve") && {
      ha_reserve:
        v.kind === "none" ? "none" : v.kind === "nodes" ? { nodes: amount } : { percent: amount },
    }),
    ...(rows.includes("policy") && { shutdown_policy: v.policy }),
    ...(rows.includes("concurrency") && { ha_start_concurrency: Number(v.concurrency) }),
    // 서버는 `ha_flap`을 통째로 바꾼다 — 세 칸을 모두 보낸다.
    ...(rows.includes("flap") && {
      ha_flap: {
        count: Number(v.flapCount),
        window_secs: flapSecs(v.flapMinutes) ?? FLAP_SECS.default,
        premigrate: v.premigrate,
      },
    }),
  };
}

/**
 * 고가용성 카드: HA 용량 예약, 호스트 종료 때 HA VM, 대상 노드당 동시 시작 수, 불안정 노드 판단(플랩). 리더가 쓰는 클러스터 설정이다. 줄마다
 * "바꾸기"로 펼쳐 고치고 저장은 아래 저장 막대가 한다(카드 하나가 PATCH 하나).
 */
export function HaSection({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const busy = useSettingsBusy();
  // 고친 칸만 든다. 고치지 않은 칸은 서버의 값을 보인다(watch로 바뀌어도 따라간다).
  const [edited, setEdited] = useState<Partial<HaValues> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [shown, setShown] = useState<ReturnType<typeof haErrors>>({});
  const [open, setOpen] = useState<Partial<Record<Row, boolean>>>({});
  const current = settings.data ? fromSpec(settings.data.spec) : null;
  const values = current && { ...current, ...edited };
  const rows = values && current ? changedRows(values, current) : [];
  const names: Record<Row, string> = {
    reserve: t("settings.ha.reserve"),
    policy: t("settings.shutdown.title"),
    concurrency: t("settingsUi.ha.concurrency"),
    flap: t("settingsUi.ha.flap"),
  };
  const title = t("settingsUi.ha.title");

  useSaveUnit({
    id: "ha",
    order,
    title,
    changes: rows.map((row) => names[row]),
    validate() {
      const errors = values ? haErrors(values) : {};
      setShown(errors);
      if (errors.amount || errors.concurrency || errors.flapCount || errors.flapMinutes) {
        setOpen((o) => ({
          ...o,
          ...(errors.amount && { reserve: true }),
          ...(errors.concurrency && { concurrency: true }),
          ...((errors.flapCount || errors.flapMinutes) && { flap: true }),
        }));
        return false;
      }
      return true;
    },
    async save(latest) {
      if (!values || !current) {
        return;
      }
      setError(null);
      try {
        // 고친 줄만 보낸다 — 그 사이 다른 사람이 바꾼 다른 줄을 되돌리지 않는다.
        await patchSettings(queryClient, latest.revision, haPatch(values, current));
        setEdited(null);
        setOpen({});
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setEdited(null);
      setError(null);
      setShown({});
      setOpen({});
    },
  });

  if (!values || !current) {
    return null;
  }
  const change = (patch: Partial<HaValues>) => setEdited((e) => ({ ...e, ...patch }));
  const toggle = (row: Row) => (next: boolean) => setOpen((o) => ({ ...o, [row]: next }));
  const amount = Number(values.amount);
  const disabled = !write || busy;
  const flapDefault =
    values.flapCount === String(FLAP_COUNT.default) &&
    flapSecs(values.flapMinutes) === FLAP_SECS.default &&
    !values.premigrate;

  return (
    <SettingsCard
      id="ha"
      title={title}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="haReserve"
        name={names.reserve}
        description={t("settingsUi.ha.reserveShort")}
        value={
          values.kind === "none"
            ? t("settingsUi.ha.reserveValue.none")
            : t(`settingsUi.ha.reserveValue.${values.kind}`, { count: amount })
        }
        badge={
          values.kind === "none"
            ? "default"
            : values.kind === "nodes" && amount === 1
              ? "recommended"
              : "changed"
        }
        canChange={write}
        open={open.reserve ?? false}
        onOpenChange={toggle("reserve")}
      >
        <Field
          id="settings-ha-reserve"
          label={names.reserve}
          hideLabel
          help={t("settings.ha.reserveHint")}
        >
          {(a11y) => (
            <NativeSelect
              id="settings-ha-reserve"
              value={values.kind}
              disabled={disabled}
              onChange={(e) => {
                const kind = e.target.value as ReserveKind;
                change({ kind, amount: kind === "none" ? "" : kind === "nodes" ? "1" : "25" });
              }}
              {...a11y}
            >
              {(["none", "nodes", "percent"] as const).map((k) => (
                <NativeSelectOption key={k} value={k}>
                  {t(`settings.ha.reserveKind.${k}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        {values.kind !== "none" && (
          <Field
            id="settings-ha-amount"
            label={t(`settings.ha.amount.${values.kind}`)}
            error={shown.amount}
            help={t(`help.settings.haAmount.${values.kind}`)}
          >
            {(a11y) => (
              <Input
                id="settings-ha-amount"
                type="number"
                min={1}
                max={RESERVE_MAX[values.kind as Exclude<ReserveKind, "none">]}
                value={values.amount}
                disabled={disabled}
                className="max-w-40"
                onChange={(e) => change({ amount: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        )}
      </SettingRow>
      <SettingRow
        id="shutdown"
        name={names.policy}
        description={t("settingsUi.ha.shutdownShort")}
        value={t(`settingsUi.ha.policyValue.${values.policy}`)}
        badge={values.policy === "conditional" ? "default" : "changed"}
        canChange={write}
        open={open.policy ?? false}
        onOpenChange={toggle("policy")}
      >
        <Field
          id="settings-shutdown-policy"
          label={names.policy}
          hideLabel
          help={t(`settings.shutdown.hint.${values.policy}`)}
        >
          {(a11y) => (
            <NativeSelect
              id="settings-shutdown-policy"
              value={values.policy}
              disabled={disabled}
              onChange={(e) => change({ policy: e.target.value as ShutdownPolicy })}
              {...a11y}
            >
              {POLICIES.map((p) => (
                <NativeSelectOption key={p} value={p}>
                  {t(`settings.shutdown.policies.${p}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        <p className="text-xs text-muted-foreground">{t("settings.shutdown.note")}</p>
      </SettingRow>
      <SettingRow
        id="haConcurrency"
        name={names.concurrency}
        description={t("settingsUi.ha.concurrencyShort")}
        value={values.concurrency}
        badge={values.concurrency === String(DEFAULT_CONCURRENCY) ? "default" : "changed"}
        canChange={write}
        open={open.concurrency ?? false}
        onOpenChange={toggle("concurrency")}
      >
        <Field
          id="settings-ha-concurrency"
          label={t("settings.ha.concurrency")}
          hideLabel
          error={shown.concurrency}
          help={t("settings.ha.concurrencyHint")}
        >
          {(a11y) => (
            <Input
              id="settings-ha-concurrency"
              type="number"
              min={1}
              max={MAX_CONCURRENCY}
              value={values.concurrency}
              disabled={disabled}
              className="max-w-40"
              onChange={(e) => change({ concurrency: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      </SettingRow>
      <SettingRow
        id="haFlap"
        name={names.flap}
        description={t("settingsUi.ha.flapShort")}
        value={t(values.premigrate ? "settingsUi.ha.flapValueMove" : "settingsUi.ha.flapValue", {
          count: Number(values.flapCount),
          minutes: values.flapMinutes,
        })}
        badge={flapDefault ? "default" : "changed"}
        canChange={write}
        open={open.flap ?? false}
        onOpenChange={toggle("flap")}
      >
        <p className="text-xs text-muted-foreground">{t("settingsUi.ha.flapHint")}</p>
        <Field
          id="settings-ha-flap-minutes"
          label={t("settingsUi.ha.flapMinutes")}
          error={shown.flapMinutes}
        >
          {(a11y) => (
            <Input
              id="settings-ha-flap-minutes"
              type="number"
              min={1}
              max={FLAP_SECS.max / 60}
              value={values.flapMinutes}
              disabled={disabled}
              className="max-w-40"
              onChange={(e) => change({ flapMinutes: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
        <Field
          id="settings-ha-flap-count"
          label={t("settingsUi.ha.flapCount")}
          error={shown.flapCount}
        >
          {(a11y) => (
            <Input
              id="settings-ha-flap-count"
              type="number"
              min={FLAP_COUNT.min}
              max={FLAP_COUNT.max}
              value={values.flapCount}
              disabled={disabled}
              className="max-w-40"
              onChange={(e) => change({ flapCount: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
        <div className="flex items-center gap-2">
          <Checkbox
            id="settings-ha-flap-premigrate"
            checked={values.premigrate}
            disabled={disabled}
            onCheckedChange={(on) => change({ premigrate: on === true })}
          />
          <Label htmlFor="settings-ha-flap-premigrate">{t("settingsUi.ha.flapPremigrate")}</Label>
        </div>
      </SettingRow>
    </SettingsCard>
  );
}
