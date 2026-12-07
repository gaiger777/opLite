// 전력 원천 설정 대화상자(계획 93-7, 설계 §4.2 — 하드웨어 탭 "전력 원천", admin): 원천 고르기(자동·BMC·호스트 안 IPMI·hwmon·
// RAPL·모델·읽지 않음), 유휴/최대 W(모델 원천과 VM 몫의 유휴 기준), RAPL 덧셈. 아래에 원천마다 지금 값(`GET /nodes/{key}/power`).
// 저장은 하드웨어 감시 설정(`PUT /nodes/{key}/hardware-settings`)의 `power` 칸만 바꾸고 나머지는 그대로 다시 보낸다(BMC 비밀번호는
// 보내지 않아 서버가 저장된 것을 둔다).
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import type { Node } from "@/api/types";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { StatusChip } from "@/components/StatusChip";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { nodePowerKey, useNodePower } from "@/energy/api";
import { formatWatts, type PowerMeterConfig, type PowerSourceSetting } from "@/energy/model";
import { formOf, settingsKey, specOf } from "@/hardware/BmcDialog";

const SOURCES: PowerSourceSetting[] = [
  "auto",
  "bmc",
  "ipmi_inband",
  "hwmon",
  "rapl",
  "model",
  "none",
];
type NumberField = "idle_w" | "max_w" | "rapl_overhead_w";
const NUMBERS: NumberField[] = ["idle_w", "max_w", "rapl_overhead_w"];

export interface MeterForm {
  source: PowerSourceSetting;
  idle_w: string;
  max_w: string;
  rapl_overhead_w: string;
}

export function meterFormOf(power: PowerMeterConfig | undefined): MeterForm {
  return {
    source: power?.source ?? "auto",
    idle_w: power?.idle_w === undefined ? "" : String(power.idle_w),
    max_w: power?.max_w === undefined ? "" : String(power.max_w),
    rapl_overhead_w: power?.rapl_overhead_w === undefined ? "" : String(power.rapl_overhead_w),
  };
}

/** 보낼 `power` 칸(모두 기본이면 없음 — 옛 바이트 그대로) */
export function meterOf(f: MeterForm): PowerMeterConfig | undefined {
  const out: PowerMeterConfig = {};
  if (f.source !== "auto") out.source = f.source;
  for (const k of NUMBERS) {
    if (f[k].trim() !== "") out[k] = Number(f[k]);
  }
  return Object.keys(out).length > 0 ? out : undefined;
}

/** 입력 오류(칸 → 번역 키): 1~20,000 정수, 유휴 < 최대, 모델은 둘 다 */
export function meterErrors(f: MeterForm): Record<string, string> {
  const e: Record<string, string> = {};
  for (const k of NUMBERS) {
    const v = f[k].trim();
    if (v === "") continue;
    const n = Number(v);
    if (!Number.isInteger(n) || n < 1 || n > 20_000) e[k] = "energy.meter.errors.range";
  }
  if (!e.idle_w && !e.max_w && f.idle_w.trim() && f.max_w.trim()) {
    if (Number(f.idle_w) >= Number(f.max_w)) e.max_w = "energy.meter.errors.order";
  }
  if (f.source === "model") {
    if (!f.idle_w.trim()) e.idle_w = "energy.meter.errors.model";
    if (!f.max_w.trim()) e.max_w = "energy.meter.errors.model";
  }
  return e;
}

export function PowerMeterDialog({
  node,
  onClose,
  returnFocus,
}: {
  node: Node;
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const api = useApi();
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const key = settingsKey(node.id);
  const saved = useQuery({
    queryKey: key,
    queryFn: () =>
      call(api.GET("/nodes/{key}/hardware-settings", { params: { path: { key: node.id } } })),
  });
  const reading = useNodePower(node.id, node.status.online);
  const [edited, setEdited] = useState<{ form: MeterForm; revision: number | undefined } | null>(
    null,
  );
  const [errors, setErrors] = useState<Record<string, string>>({});
  const view = saved.data;
  const form = edited?.form ?? meterFormOf(view?.power);
  const set = (patch: Partial<MeterForm>) =>
    setEdited({ form: { ...form, ...patch }, revision: edited ? edited.revision : view?.revision });

  async function submit(): Promise<boolean> {
    const found = meterErrors(form);
    setErrors(found);
    if (Object.keys(found).length > 0) return false;
    const updated = await call(
      api.PUT("/nodes/{key}/hardware-settings", {
        params: {
          path: { key: node.id },
          header: edited?.revision !== undefined ? { "If-Match": edited.revision } : {},
        },
        body: specOf({ ...formOf(view), power: meterOf(form) }),
      }),
    );
    queryClient.setQueryData(key, updated);
    void queryClient.invalidateQueries({ queryKey: nodePowerKey(node.id) });
    toast.success(t("energy.meter.saved", { name: node.name }));
    return true;
  }

  const id = (f: string) => `meter-${f}`;
  const sources = reading.data?.live?.sources ?? [];
  return (
    <FormDialog
      size="lg"
      title={t("energy.meter.title", { name: node.name })}
      description={t("energy.meter.description")}
      submitLabel={t("common.save")}
      submitDisabled={edited === null}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {saved.isPending || saved.isError ? (
        <ListPending error={saved.error} />
      ) : (
        <>
          <Field
            id={id("source")}
            label={t("energy.meter.source")}
            help={t("energy.meter.sourceHelp")}
            info="energy.source"
          >
            <NativeSelect
              id={id("source")}
              value={form.source}
              onChange={(e) => set({ source: e.target.value as PowerSourceSetting })}
            >
              {SOURCES.map((s) => (
                <NativeSelectOption key={s} value={s}>
                  {t(`energy.meter.sources.${s}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Field>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            {NUMBERS.map((k) => (
              <Field
                key={k}
                id={id(k)}
                label={t(`energy.meter.${k}`)}
                help={t(`energy.meter.${k}Help`)}
                error={errors[k]}
              >
                {(a11y) => (
                  <Input
                    id={id(k)}
                    inputMode="numeric"
                    autoComplete="off"
                    placeholder={k === "idle_w" ? t("energy.meter.learned") : undefined}
                    value={form[k]}
                    onChange={(e) => set({ [k]: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            ))}
          </div>
          <div className="flex flex-col gap-1.5 border-t pt-3">
            <h3 className="text-sm font-medium">{t("energy.meter.now")}</h3>
            {sources.length === 0 ? (
              <p className="text-xs text-muted-foreground">
                {reading.data?.live_missing
                  ? t(`energy.node.missing.${reading.data.live_missing}`, {
                      defaultValue: t("energy.node.missing.unreachable"),
                    })
                  : reading.isPending
                    ? t("common.loading")
                    : t("energy.meter.noSources")}
              </p>
            ) : (
              <ul className="flex flex-col gap-1 text-[13px]">
                {sources.map((s) => (
                  <li key={s.source} className="flex flex-wrap items-center gap-2">
                    <span className="min-w-28">{t(`energy.source.${s.source}`)}</span>
                    {s.watts !== undefined ? (
                      <span className="tabular-nums">{formatWatts(s.watts, i18n.language)}</span>
                    ) : (
                      <span className="text-muted-foreground">{s.error ?? "—"}</span>
                    )}
                    {s.source === reading.data?.live?.source && (
                      <StatusChip tone="success">{t("energy.meter.chosen")}</StatusChip>
                    )}
                  </li>
                ))}
              </ul>
            )}
          </div>
        </>
      )}
    </FormDialog>
  );
}
