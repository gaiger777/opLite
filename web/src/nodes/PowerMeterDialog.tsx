// 전력 원천 설정 대화상자(계획 93-7, 설계 §4.2 — 하드웨어 탭 "전력 원천", admin): 원천 고르기(자동·BMC·호스트 안 IPMI·hwmon·
// RAPL·모델·읽지 않음, 계획 123 스마트 PDU), 유휴/최대 W(모델 원천과 VM 몫의 유휴 기준), RAPL 덧셈, PDU 콘센트(이중 전원이면 둘 —
// 매핑 확인이 어긋나면 경고). 아래에 원천마다 지금 값(`GET /nodes/{key}/power`).
// 저장은 하드웨어 감시 설정(`PUT /nodes/{key}/hardware-settings`)의 `power` 칸만 바꾸고 나머지는 그대로 다시 보낸다(BMC 비밀번호는
// 보내지 않아 서버가 저장된 것을 둔다).
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { type RefObject, useState } from "react";
import { Plus, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import type { Node } from "@/api/types";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { nodePowerKey, useNodePower } from "@/energy/api";
import { formatWatts, type PowerMeterConfig, type PowerSourceSetting } from "@/energy/model";
import { formOf, settingsKey, specOf } from "@/hardware/BmcDialog";
import { PDUS_KEY } from "@/settings/pdu";

const SOURCES: PowerSourceSetting[] = [
  "auto",
  "pdu",
  "bmc",
  "ipmi_inband",
  "hwmon",
  "rapl",
  "model",
  "none",
];
type NumberField = "idle_w" | "max_w" | "rapl_overhead_w";
const NUMBERS: NumberField[] = ["idle_w", "max_w", "rapl_overhead_w"];

export interface OutletForm {
  pdu: string;
  outlet: string;
}

export interface MeterForm {
  source: PowerSourceSetting;
  idle_w: string;
  max_w: string;
  rapl_overhead_w: string;
  /** 스마트 PDU 콘센트(계획 123 — 이중 전원이면 둘) */
  outlets: OutletForm[];
}

const MAX_OUTLETS = 8;

export function meterFormOf(power: PowerMeterConfig | undefined): MeterForm {
  return {
    source: power?.source ?? "auto",
    idle_w: power?.idle_w === undefined ? "" : String(power.idle_w),
    max_w: power?.max_w === undefined ? "" : String(power.max_w),
    rapl_overhead_w: power?.rapl_overhead_w === undefined ? "" : String(power.rapl_overhead_w),
    outlets: (power?.outlets ?? []).map((o) => ({ pdu: o.pdu, outlet: o.outlet })),
  };
}

/** 보낼 `power` 칸(모두 기본이면 없음 — 옛 바이트 그대로) */
export function meterOf(f: MeterForm): PowerMeterConfig | undefined {
  const out: PowerMeterConfig = {};
  if (f.source !== "auto") out.source = f.source;
  for (const k of NUMBERS) {
    if (f[k].trim() !== "") out[k] = Number(f[k]);
  }
  const outlets = f.outlets
    .map((o) => ({ pdu: o.pdu.trim(), outlet: o.outlet.trim() }))
    .filter((o) => o.pdu !== "" || o.outlet !== "");
  if (outlets.length > 0) out.outlets = outlets;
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
  const seen = new Set<string>();
  f.outlets.forEach((o, i) => {
    const key = `${o.pdu.trim()}/${o.outlet.trim()}`;
    if (o.pdu.trim() === "") e[`pdu-${i}`] = "energy.meter.errors.pdu";
    if (!/^[A-Za-z0-9._-]{1,32}$/.test(o.outlet.trim()))
      e[`outlet-${i}`] = "energy.meter.errors.outlet";
    else if (seen.has(key)) e[`outlet-${i}`] = "energy.meter.errors.twice";
    seen.add(key);
  });
  if (f.source === "pdu" && f.outlets.length === 0) e.source = "energy.meter.errors.noOutlets";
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
  // 등록한 PDU(관리자만 읽는다 — 못 읽으면 이름을 손으로 넣는다)
  const pdus = useQuery({
    queryKey: PDUS_KEY,
    queryFn: () => call(api.GET("/pdus")),
    retry: false,
  });
  const pduNames = (pdus.data?.items ?? []).map((p) => p.name);
  const mismatch = node.status.power?.pdu_check;
  const [edited, setEdited] = useState<{ form: MeterForm; revision: number | undefined } | null>(
    null,
  );
  const [errors, setErrors] = useState<Record<string, string>>({});
  const view = saved.data;
  const form = edited?.form ?? meterFormOf(view?.power);
  const set = (patch: Partial<MeterForm>) =>
    setEdited({ form: { ...form, ...patch }, revision: edited ? edited.revision : view?.revision });
  const setOutlet = (i: number, patch: Partial<OutletForm>) =>
    set({ outlets: form.outlets.map((o, j) => (j === i ? { ...o, ...patch } : o)) });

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
            error={errors.source}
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
          <fieldset className="flex flex-col gap-2 border-t pt-3">
            <legend className="text-sm font-medium">{t("energy.meter.outlets")}</legend>
            <p className="text-xs text-muted-foreground">{t("energy.meter.outletsHelp")}</p>
            {mismatch && (
              <p role="status" className="rounded-md bg-warning/10 p-2 text-xs">
                {mismatch.other
                  ? t("energy.meter.mismatch", {
                      pdu: mismatch.pdu_w,
                      other: t(`energy.source.${mismatch.other}`),
                      w: mismatch.other_w,
                    })
                  : t("energy.meter.mismatchEmpty", { pdu: mismatch.pdu_w })}
              </p>
            )}
            {form.outlets.map((o, i) => (
              <div key={i} className="flex items-end gap-2">
                <div className="min-w-0 flex-1">
                  <Field
                    id={id(`pdu-${i}`)}
                    label={t("energy.meter.pdu", { n: i + 1 })}
                    error={errors[`pdu-${i}`]}
                  >
                    {pduNames.length > 0 ? (
                      <NativeSelect
                        id={id(`pdu-${i}`)}
                        value={o.pdu}
                        onChange={(e) => setOutlet(i, { pdu: e.target.value })}
                      >
                        <NativeSelectOption value="">—</NativeSelectOption>
                        {[...new Set([...pduNames, o.pdu].filter(Boolean))].map((n) => (
                          <NativeSelectOption key={n} value={n}>
                            {n}
                          </NativeSelectOption>
                        ))}
                      </NativeSelect>
                    ) : (
                      (a11y) => (
                        <Input
                          id={id(`pdu-${i}`)}
                          autoComplete="off"
                          value={o.pdu}
                          onChange={(e) => setOutlet(i, { pdu: e.target.value })}
                          {...a11y}
                        />
                      )
                    )}
                  </Field>
                </div>
                <div className="w-32">
                  <Field
                    id={id(`outlet-${i}`)}
                    label={t("energy.meter.outlet")}
                    error={errors[`outlet-${i}`]}
                  >
                    {(a11y) => (
                      <Input
                        id={id(`outlet-${i}`)}
                        autoComplete="off"
                        spellCheck={false}
                        value={o.outlet}
                        onChange={(e) => setOutlet(i, { outlet: e.target.value })}
                        {...a11y}
                      />
                    )}
                  </Field>
                </div>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t("energy.meter.removeOutlet", { n: i + 1 })}
                  onClick={() => set({ outlets: form.outlets.filter((_, j) => j !== i) })}
                >
                  <X />
                </Button>
              </div>
            ))}
            {form.outlets.length < MAX_OUTLETS && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="self-start"
                onClick={() =>
                  set({ outlets: [...form.outlets, { pdu: pduNames[0] ?? "", outlet: "" }] })
                }
              >
                <Plus />
                {t("energy.meter.addOutlet")}
              </Button>
            )}
          </fieldset>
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
