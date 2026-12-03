import { useQueryClient } from "@tanstack/react-query";
import { X } from "lucide-react";
import { useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList, useSettings } from "@/api/live";
import type { Settings, SettingsPatch } from "@/api/types";
import { Field } from "@/components/Field";
import { Stamp } from "@/components/Stamp";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import {
  CPU_PCT,
  MEMORY_PCT,
  memoryRisk,
  type OvercommitSettings,
  parseRatio,
  ratioText,
  supportsOvercommit,
  useNudge,
  useOvercommitPreview,
} from "@/overcommit/model";
import { useCapacity } from "@/physical/api";
import { useSaveBarSlot, useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { ClusterPreview } from "@/settings/OvercommitPreview";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

export interface OcValues {
  on: boolean;
  /** 배수 글(입력 칸 그대로 — "4.0") */
  cpu: string;
  memory: string;
  /** 메모리 위험을 이번에 확인함 */
  ack: boolean;
}

/** 저장된 설정의 폼 값. 한도가 없으면 꺼짐이고 칸은 추천값이다(켜면 그 값으로). */
export function ocValues(spec: Settings["spec"]): OcValues {
  const oc = spec.overcommit;
  return {
    on: !!oc,
    cpu: ratioText(oc?.cpu_pct ?? CPU_PCT.default),
    memory: ratioText(oc?.memory_pct ?? MEMORY_PCT.default),
    ack: false,
  };
}

type Row = "limit" | "cpu" | "memory";

/** 바뀐 줄: 켜고 끔은 "할당 한도" 하나, 켜진 채면 값이 바뀐 배율 */
function changedRows(v: OcValues, current: OcValues): Row[] {
  if (v.on !== current.on) return ["limit"];
  if (!v.on) return [];
  const differs = (a: string, b: string, range: typeof CPU_PCT) =>
    (parseRatio(a, range) ?? a) !== (parseRatio(b, range) ?? b);
  return [
    ...(differs(v.cpu, current.cpu, CPU_PCT) ? (["cpu"] as const) : []),
    ...(differs(v.memory, current.memory, MEMORY_PCT) ? (["memory"] as const) : []),
  ];
}

/** 입력 오류(번역 키) */
export function ocErrors(
  v: OcValues,
  oc: OvercommitSettings | undefined,
  known?: readonly string[],
): Partial<Record<"cpu" | "memory" | "ack", string>> {
  if (!v.on) return {};
  const cpu = parseRatio(v.cpu, CPU_PCT);
  const memory = parseRatio(v.memory, MEMORY_PCT);
  return {
    ...(cpu === null && { cpu: "settingsUi.overcommit.errors.cpu" }),
    ...(memory === null && { memory: "settingsUi.overcommit.errors.memory" }),
    ...(memory !== null &&
      memoryRisk(memory, oc?.nodes, oc?.memory_ack, known).needsAck &&
      !v.ack && { ack: "settingsUi.overcommit.errors.ack" }),
  };
}

/**
 * 폼 값의 설정 바꾸기(`PATCH /settings`): 끄면 `overcommit: null`(옛 동작), 켜면 두 값, 켜진 채면 바뀐 값만(노드 덮어쓰기는
 * 보내지 않는다 — 서버가 합친다). 메모리 위험을 더 확인해야 하면 `acknowledge_memory_risk`.
 */
export function ocPatch(
  v: OcValues,
  current: OcValues,
  oc: OvercommitSettings | undefined,
  known?: readonly string[],
): SettingsPatch {
  if (!v.on) return current.on ? { overcommit: null } : {};
  const cpu = parseRatio(v.cpu, CPU_PCT)!;
  const memory = parseRatio(v.memory, MEMORY_PCT)!;
  const ack = memoryRisk(memory, oc?.nodes, oc?.memory_ack, known).needsAck;
  return {
    overcommit: {
      ...((!current.on || cpu !== oc?.cpu_pct) && { cpu_pct: cpu }),
      ...((!current.on || memory !== oc?.memory_pct) && { memory_pct: memory }),
    },
    ...(ack && { acknowledge_memory_risk: true }),
  };
}

/**
 * 오버커밋(할당 배율) 카드(계획 86-4 — 설계 §7.2): 한도 켜고 끄기, CPU·메모리 배율(쉬운 설명·VMware·OpenStack 관례 한 줄),
 * 메모리 ×1.0 초과의 위험 확인(누가·언제), 노드별 덮어쓰기 목록(노드 상세에서 바꿈). 저장 전 미리 보기(`POST
 * /overcommit/preview`)는 저장 막대 안에 그린다. 한도가 없는 업그레이드한 클러스터에는 닫을 수 있는 권유. 모든 노드가 기능
 * `overcommit`을 알 때만 보인다(옛 서버면 숨김).
 */
export function OvercommitSection({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const nodes = useList("node");
  const capacity = useCapacity();
  const nudge = useNudge(capacity.data?.overcommit_suggested);
  const busy = useSettingsBusy();
  const slot = useSaveBarSlot();
  const [edited, setEdited] = useState<Partial<OcValues> | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [shown, setShown] = useState<ReturnType<typeof ocErrors>>({});
  const [open, setOpen] = useState<Partial<Record<"cpu" | "memory", boolean>>>({});
  const oc = settings.data?.spec.overcommit;
  const known = nodes.data?.map((n) => n.id);
  const current = settings.data ? ocValues(settings.data.spec) : null;
  const values = current && { ...current, ...edited };
  const rows = values && current ? changedRows(values, current) : [];
  const names: Record<Row, string> = {
    limit: t("settingsUi.overcommit.limit"),
    cpu: t("settingsUi.overcommit.cpu"),
    memory: t("settingsUi.overcommit.memory"),
  };
  const title = t("settingsUi.overcommit.title");
  const cpuPct = values ? parseRatio(values.cpu, CPU_PCT) : null;
  const memoryPct = values ? parseRatio(values.memory, MEMORY_PCT) : null;
  // 미리 보기: 켜진 채 값이 맞을 때만(바뀐 것이 있어 저장 막대가 보일 때)
  const preview = useOvercommitPreview(
    values?.on && rows.length > 0 && cpuPct !== null && memoryPct !== null
      ? { cpu_pct: cpuPct, memory_pct: memoryPct }
      : null,
  );

  useSaveUnit({
    id: "overcommit",
    order,
    title,
    changes: rows.map((row) => names[row]),
    validate() {
      const errors = values ? ocErrors(values, oc, known) : {};
      setShown(errors);
      if (errors.cpu || errors.memory || errors.ack) {
        setOpen((o) => ({
          ...o,
          ...(errors.cpu && { cpu: true }),
          ...(errors.memory && { memory: true }),
        }));
        return false;
      }
      return true;
    },
    async save(latest) {
      if (!values || !current) return;
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, ocPatch(values, current, oc, known));
        setEdited(null);
        setOpen({});
        setShown({});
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

  if (!values || !current || !supportsOvercommit(nodes.data)) {
    return null;
  }
  // 메모리 배율이 바뀌면 앞서 한 위험 확인은 그 값의 것이 아니다(리뷰 M4): 확인을 다시 받는다.
  const change = (patch: Partial<OcValues>) =>
    setEdited((e) => ({
      ...e,
      ...patch,
      ...(patch.memory !== undefined && patch.memory !== values.memory && { ack: false }),
    }));
  const toggle = (row: "cpu" | "memory") => (next: boolean) =>
    setOpen((o) => ({ ...o, [row]: next }));
  const disabled = !write || busy;
  const risk = memoryPct !== null ? memoryRisk(memoryPct, oc?.nodes, oc?.memory_ack, known) : null;
  const ackRatio = risk ? ratioText(risk.max) : "";
  const overrides = Object.entries(oc?.nodes ?? {})
    .map(([id, o]) => ({ id, o, node: nodes.data?.find((n) => n.id === id) }))
    .filter((x) => x.node !== undefined)
    .sort((a, b) => a.node!.name.localeCompare(b.node!.name));
  const ratioValue = (text: string, range: typeof CPU_PCT) => {
    const pct = parseRatio(text, range);
    return pct === null ? text : t("settingsUi.overcommit.value", { ratio: ratioText(pct) });
  };
  const fill = () => {
    change({
      on: true,
      cpu: ratioText(CPU_PCT.default),
      memory: ratioText(MEMORY_PCT.default),
    });
  };

  return (
    <SettingsCard
      id="overcommit"
      title={title}
      sub={t("settingsUi.overcommit.sub")}
      alert={
        (error || (nudge.shown && write && !values.on)) && (
          <div className="flex flex-col gap-2">
            {error && (
              <p role="alert" className="text-sm text-destructive">
                {error}
              </p>
            )}
            {nudge.shown && write && !values.on && (
              <div
                data-overcommit-nudge
                className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-dashed px-3 py-2.5 text-[12.5px]"
              >
                <p className="min-w-0 flex-1 basis-64">{t("settingsUi.overcommit.nudge")}</p>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={disabled}
                  onClick={fill}
                >
                  {t("settingsUi.overcommit.nudgeFill")}
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t("settingsUi.overcommit.nudgeDismiss")}
                  title={t("settingsUi.overcommit.nudgeDismiss")}
                  onClick={nudge.dismiss}
                >
                  <X />
                </Button>
              </div>
            )}
          </div>
        )
      }
    >
      <SettingRow
        id="overcommit"
        name={names.limit}
        description={t("settingsUi.overcommit.limitShort")}
        value={t(values.on ? "settingsUi.overcommit.on" : "settingsUi.overcommit.off")}
        control={
          <Switch
            aria-labelledby="setting-overcommit-name"
            checked={values.on}
            disabled={disabled}
            onCheckedChange={(on) => change({ on })}
          />
        }
      >
        {current.on && !values.on ? (
          <p data-overcommit-off className="text-[12.5px] text-muted-foreground">
            {t("settingsUi.overcommit.offNote")}
          </p>
        ) : undefined}
      </SettingRow>
      {values.on && (
        <>
          <SettingRow
            id="ocCpu"
            name={names.cpu}
            description={t("settingsUi.overcommit.cpuShort")}
            value={ratioValue(values.cpu, CPU_PCT)}
            badge={cpuPct === CPU_PCT.default ? "default" : undefined}
            canChange={write}
            open={open.cpu ?? false}
            onOpenChange={toggle("cpu")}
          >
            <Field
              id="settings-oc-cpu"
              label={names.cpu}
              hideLabel
              error={shown.cpu}
              help={t("settingsUi.overcommit.cpuHelp")}
            >
              {(a11y) => (
                <RatioInput
                  id="settings-oc-cpu"
                  range={CPU_PCT}
                  value={values.cpu}
                  disabled={disabled}
                  onChange={(cpu) => change({ cpu })}
                  {...a11y}
                />
              )}
            </Field>
          </SettingRow>
          <SettingRow
            id="ocMemory"
            name={names.memory}
            description={t("settingsUi.overcommit.memoryShort")}
            value={ratioValue(values.memory, MEMORY_PCT)}
            badge={memoryPct === MEMORY_PCT.default ? "default" : undefined}
            canChange={write}
            open={open.memory ?? false}
            onOpenChange={toggle("memory")}
          >
            <Field
              id="settings-oc-memory"
              label={names.memory}
              hideLabel
              error={shown.memory}
              help={t("settingsUi.overcommit.memoryHelp")}
            >
              {(a11y) => (
                <RatioInput
                  id="settings-oc-memory"
                  range={MEMORY_PCT}
                  value={values.memory}
                  disabled={disabled}
                  onChange={(memory) => change({ memory })}
                  {...a11y}
                />
              )}
            </Field>
          </SettingRow>
          {risk && risk.max > 100 && (
            <SettingRow
              id="ocRisk"
              name={t("settingsUi.overcommit.risk")}
              description={t("settingsUi.overcommit.riskShort")}
            >
              <div
                data-overcommit-risk
                className="flex flex-col gap-2 rounded-md bg-warning-soft px-3 py-2.5 text-[12.5px] text-warning-fg"
              >
                <p>{t("settingsUi.overcommit.riskText")}</p>
                {risk.needsAck ? (
                  <div className="flex items-center gap-2">
                    <Checkbox
                      id="settings-oc-ack"
                      checked={values.ack}
                      disabled={disabled}
                      aria-invalid={shown.ack ? true : undefined}
                      aria-describedby={shown.ack ? "settings-oc-ack-error" : undefined}
                      onCheckedChange={(on) => change({ ack: on === true })}
                    />
                    <Label htmlFor="settings-oc-ack" className="text-[12.5px] font-medium">
                      {t("settingsUi.overcommit.ackLabel", { ratio: ackRatio })}
                    </Label>
                  </div>
                ) : (
                  oc?.memory_ack && (
                    <p data-overcommit-acked className="flex flex-wrap gap-x-2">
                      <span>
                        {t("settingsUi.overcommit.acked", {
                          by: oc.memory_ack.by,
                          ratio: ratioText(oc.memory_ack.max_pct),
                        })}
                      </span>
                      <Stamp time={new Date(oc.memory_ack.at * 1000)} />
                    </p>
                  )
                )}
              </div>
              {shown.ack && (
                <p id="settings-oc-ack-error" role="alert" className="text-xs text-destructive">
                  {t(shown.ack)}
                </p>
              )}
            </SettingRow>
          )}
          {overrides.length > 0 && (
            <SettingRow
              id="ocNodes"
              name={t("settingsUi.overcommit.nodes")}
              description={t("settingsUi.overcommit.nodesShort")}
            >
              <ul className="flex flex-col gap-1 text-[13px]">
                {overrides.map(({ id, o, node }) => (
                  <li key={id} className="flex flex-wrap gap-x-2">
                    <Link
                      to={`/nodes/${encodeURIComponent(node!.name)}`}
                      className="font-medium underline-offset-4 hover:underline"
                    >
                      {node!.name}
                    </Link>
                    <span className="text-muted-foreground tabular-nums">
                      {t("settingsUi.overcommit.nodeValue", {
                        cpu:
                          o.cpu_pct != null
                            ? `×${ratioText(o.cpu_pct)}`
                            : t("settingsUi.overcommit.clusterValue"),
                        memory:
                          o.memory_pct != null
                            ? `×${ratioText(o.memory_pct)}`
                            : t("settingsUi.overcommit.clusterValue"),
                      })}
                    </span>
                  </li>
                ))}
              </ul>
            </SettingRow>
          )}
        </>
      )}
      {slot &&
        rows.length > 0 &&
        createPortal(
          values.on ? (
            <ClusterPreview
              preview={preview.data}
              waiting={preview.waiting}
              error={preview.error}
            />
          ) : (
            <p>{t("settingsUi.overcommit.offNote")}</p>
          ),
          slot,
        )}
    </SettingsCard>
  );
}

/** 배수 입력 칸("4.0") */
export function RatioInput({
  id,
  range,
  value,
  disabled,
  placeholder,
  onChange,
  ...a11y
}: {
  id: string;
  range: typeof CPU_PCT;
  value: string;
  disabled?: boolean;
  placeholder?: string;
  onChange(value: string): void;
  "aria-invalid"?: true;
  "aria-describedby"?: string;
}) {
  return (
    <div className="flex items-center gap-1.5">
      <span aria-hidden className="text-sm text-muted-foreground">
        ×
      </span>
      <Input
        id={id}
        type="number"
        inputMode="decimal"
        min={range.min / 100}
        max={range.max / 100}
        step={range.step / 100}
        value={value}
        placeholder={placeholder}
        disabled={disabled}
        className="max-w-40"
        onChange={(e) => onChange(e.target.value)}
        {...a11y}
      />
    </div>
  );
}
