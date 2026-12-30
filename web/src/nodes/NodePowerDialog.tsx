// 전원 관리 대화상자(계획 93-7, 설계 §8.1·§11 — 하드웨어 탭 "전원 관리", admin): 깨우기 방법 1~3(WoL — 노드가 알린 포트를
// 고르면 MAC·포트가 채워짐, BMC, 명령 — 루트 `cluster.admin`만), DPM 넣기/빼기, 대기 전력. 저장한 설정으로 깨우기 시험(노드를
// 비워 끈 뒤 깨움)과 그 진행·결과. 저장은 `PUT /nodes/{key}/power-settings`(통째), 지우기는 `DELETE`.
import { useQueryClient } from "@tanstack/react-query";
import { Plus, X } from "lucide-react";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import type { Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { CreateSheet } from "@/components/CreateSheet";
import { ListPending } from "@/components/ListPending";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { DPM_KEY, powerSettingsKey, useNodePower, usePowerSettings } from "@/energy/api";
import { energyError } from "@/energy/errors";
import {
  isMac,
  moving,
  type NodePowerSpec,
  type NodePowerView,
  PHASE_TONE,
  type WakeMethod,
  type WolPort,
} from "@/energy/model";
import { stateHint } from "@/stateHints/stateHint";

type Kind = WakeMethod["kind"];
const MAX_METHODS = 3;
const TEST_WAIT_SECS = 60;

export interface MethodForm {
  kind: Kind;
  mac: string;
  iface: string;
  on: string;
  status: string;
}
export interface PowerForm {
  wake: MethodForm[];
  dpm: "auto" | "exclude";
  standby_w: string;
}

const blank = (kind: Kind): MethodForm => ({ kind, mac: "", iface: "", on: "", status: "" });

export function powerFormOf(view: NodePowerView | null | undefined): PowerForm {
  return {
    wake: (view?.spec.wake ?? []).map((m) => ({
      ...blank(m.kind),
      ...(m.kind === "wol" && { mac: m.mac, iface: m.iface ?? "" }),
      ...(m.kind === "command" && { on: m.on, status: m.status }),
    })),
    dpm: view?.spec.dpm ?? "auto",
    standby_w: view?.spec.standby_w === undefined ? "" : String(view.spec.standby_w),
  };
}

export function powerSpecOf(f: PowerForm): NodePowerSpec {
  return {
    wake: f.wake.map((m): WakeMethod => {
      if (m.kind === "wol") {
        return { kind: "wol", mac: m.mac.trim(), ...(m.iface.trim() && { iface: m.iface.trim() }) };
      }
      if (m.kind === "command")
        return { kind: "command", on: m.on.trim(), status: m.status.trim() };
      if (m.kind === "pdu") return { kind: "pdu" };
      return { kind: "bmc" };
    }),
    dpm: f.dpm,
    ...(f.standby_w.trim() !== "" && { standby_w: Number(f.standby_w) }),
  };
}

/** 입력 오류(칸 이름 → 번역 키) */
export function powerErrors(f: PowerForm): Record<string, string> {
  const e: Record<string, string> = {};
  if (f.wake.length === 0) e.wake = "energy.dialog.errors.noMethod";
  const kinds = f.wake.map((m) => m.kind);
  f.wake.forEach((m, i) => {
    if (kinds.indexOf(m.kind) !== i && m.kind !== "wol")
      e[`kind-${i}`] = "energy.dialog.errors.dup";
    if (m.kind === "wol" && !isMac(m.mac)) e[`mac-${i}`] = "energy.dialog.errors.mac";
    if (m.kind === "command") {
      if (!m.on.trim()) e[`on-${i}`] = "nodes.fence.errors.required";
      if (!m.status.trim()) e[`status-${i}`] = "nodes.fence.errors.required";
    }
  });
  const macs = f.wake.filter((m) => m.kind === "wol").map((m) => m.mac.trim().toLowerCase());
  f.wake.forEach((m, i) => {
    if (
      m.kind === "wol" &&
      macs.indexOf(m.mac.trim().toLowerCase()) !== macs.lastIndexOf(m.mac.trim().toLowerCase())
    ) {
      e[`mac-${i}`] = "energy.dialog.errors.dup";
    }
  });
  const w = f.standby_w.trim();
  if (w !== "") {
    const n = Number(w);
    if (!Number.isFinite(n) || n < 0 || n > 200) e.standby_w = "energy.dialog.errors.standbyW";
  }
  return e;
}

export function NodePowerDialog({
  node,
  onClose,
  returnFocus,
}: {
  node: Node;
  onClose(): void;
  returnFocus?: RefObject<HTMLElement | null>;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const root = usePermissions().has("cluster.admin");
  // 시험 중이면 3초마다 단계를 다시 읽는다
  const [testing, setTesting] = useState<number | null>(null);
  const saved = usePowerSettings(node.id, true, testing !== null);
  const reading = useNodePower(node.id, node.status.online);
  const [edited, setEdited] = useState<{ form: PowerForm; revision: number | undefined } | null>(
    null,
  );
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmTest, setConfirmTest] = useState(false);
  const view = saved.data;
  const form = edited?.form ?? powerFormOf(view);
  const set = (patch: Partial<PowerForm>) =>
    setEdited({ form: { ...form, ...patch }, revision: edited ? edited.revision : view?.revision });
  const setMethod = (i: number, patch: Partial<MethodForm>) =>
    set({ wake: form.wake.map((m, j) => (j === i ? { ...m, ...patch } : m)) });
  // 노드가 알린 WoL 포트(지금 값이 있으면 그것, 없으면 노드 상태의 요약)
  const ports: WolPort[] = reading.data?.live?.wol ?? node.status.power?.wol ?? [];
  // PDU 콘센트 끄고 켜기(계획 123)와 명령은 관리자만
  const kinds: Kind[] = root ? ["wol", "bmc", "pdu", "command"] : ["wol", "bmc"];

  async function submit(): Promise<boolean> {
    const found = powerErrors(form);
    setErrors(found);
    if (Object.keys(found).length > 0) return false;
    const updated = await call(
      api.PUT("/nodes/{key}/power-settings", {
        params: {
          path: { key: node.id },
          header: edited?.revision !== undefined ? { "If-Match": edited.revision } : {},
        },
        body: powerSpecOf(form),
      }),
    );
    queryClient.setQueryData(powerSettingsKey(node.id), updated);
    void queryClient.invalidateQueries({ queryKey: DPM_KEY });
    toast.success(t("energy.dialog.saved", { name: node.name }));
    return true;
  }

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setActionError(null);
    try {
      await action();
    } catch (err) {
      setActionError(energyError(t, err));
    } finally {
      setBusy(false);
    }
  }

  const remove = () =>
    run(async () => {
      await call(
        api.DELETE("/nodes/{key}/power-settings", {
          params: { path: { key: node.id }, header: { "If-Match": view!.revision } },
        }),
      );
      queryClient.setQueryData(powerSettingsKey(node.id), null);
      void queryClient.invalidateQueries({ queryKey: DPM_KEY });
      toast.success(t("energy.dialog.removed", { name: node.name }));
      onClose();
    });

  const test = () =>
    run(async () => {
      setConfirmTest(false);
      await call(
        api.POST("/nodes/{key}/power-test", {
          params: { path: { key: node.id }, query: { wake_after_secs: TEST_WAIT_SECS } },
        }),
      );
      setTesting(Date.now() / 1000);
      void queryClient.invalidateQueries({ queryKey: powerSettingsKey(node.id) });
    });

  const id = (f: string) => `power-${f}`;
  return (
    <CreateSheet
      size="lg"
      title={t("energy.dialog.title", { name: node.name })}
      description={t("energy.dialog.description")}
      submitLabel={t("common.save")}
      submitDisabled={edited === null || busy}
      dirty={edited !== null}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {saved.isPending || saved.isError ? (
        <ListPending error={saved.error} />
      ) : (
        <>
          {actionError && (
            <p role="alert" className="text-sm text-destructive">
              {actionError}
            </p>
          )}
          <fieldset className="flex flex-col gap-3">
            <legend className="mb-1 text-sm font-medium">{t("energy.dialog.wake")}</legend>
            <p className="text-xs text-muted-foreground">{t("energy.dialog.wakeHelp")}</p>
            {errors.wake && (
              <p role="alert" className="text-sm text-destructive">
                {t(errors.wake)}
              </p>
            )}
            <ol className="flex flex-col gap-3">
              {form.wake.map((m, i) => (
                <li
                  key={i}
                  data-wake-method={m.kind}
                  className="flex flex-col gap-3 rounded-md border px-3 py-2.5"
                >
                  <div className="flex items-end gap-2">
                    <div className="min-w-0 flex-1">
                      <Field
                        id={id(`kind-${i}`)}
                        label={t("energy.dialog.method", { n: i + 1 })}
                        error={errors[`kind-${i}`]}
                      >
                        <NativeSelect
                          id={id(`kind-${i}`)}
                          value={m.kind}
                          onChange={(e) => setMethod(i, blank(e.target.value as Kind))}
                        >
                          {/* 권한이 없어도 저장된 명령 방법은 이름으로 보인다 */}
                          {[...new Set([...kinds, m.kind])].map((k) => (
                            <NativeSelectOption key={k} value={k}>
                              {t(`energy.wake.${k}`)}
                            </NativeSelectOption>
                          ))}
                        </NativeSelect>
                      </Field>
                    </div>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t("energy.dialog.removeMethod", { n: i + 1 })}
                      onClick={() => set({ wake: form.wake.filter((_, j) => j !== i) })}
                    >
                      <X />
                    </Button>
                  </div>
                  {m.kind === "wol" && (
                    <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                      {ports.length > 0 && (
                        <div className="sm:col-span-2">
                          <Field
                            id={id(`port-${i}`)}
                            label={t("energy.dialog.port")}
                            help={t("energy.dialog.portHelp")}
                          >
                            <NativeSelect
                              id={id(`port-${i}`)}
                              value={ports.find((p) => p.mac === m.mac)?.iface ?? ""}
                              onChange={(e) => {
                                const p = ports.find((x) => x.iface === e.target.value);
                                if (p) setMethod(i, { mac: p.mac, iface: p.iface });
                              }}
                            >
                              <NativeSelectOption value="">
                                {t("energy.dialog.portPick")}
                              </NativeSelectOption>
                              {ports.map((p) => (
                                <NativeSelectOption key={p.iface} value={p.iface}>
                                  {`${p.iface} — ${p.mac}${
                                    p.supported ? "" : ` (${t("energy.dialog.portNoWol")})`
                                  }`}
                                </NativeSelectOption>
                              ))}
                            </NativeSelect>
                          </Field>
                        </div>
                      )}
                      <Field
                        id={id(`mac-${i}`)}
                        label={t("energy.dialog.mac")}
                        error={errors[`mac-${i}`]}
                      >
                        {(a11y) => (
                          <Input
                            id={id(`mac-${i}`)}
                            autoComplete="off"
                            spellCheck={false}
                            placeholder="3c:ec:ef:12:34:56"
                            value={m.mac}
                            onChange={(e) => setMethod(i, { mac: e.target.value })}
                            {...a11y}
                          />
                        )}
                      </Field>
                      <Field id={id(`iface-${i}`)} label={t("energy.dialog.iface")}>
                        {(a11y) => (
                          <Input
                            id={id(`iface-${i}`)}
                            autoComplete="off"
                            spellCheck={false}
                            value={m.iface}
                            onChange={(e) => setMethod(i, { iface: e.target.value })}
                            {...a11y}
                          />
                        )}
                      </Field>
                    </div>
                  )}
                  {m.kind === "bmc" && (
                    <p className="text-xs text-muted-foreground">{t("energy.dialog.bmcHelp")}</p>
                  )}
                  {m.kind === "pdu" && (
                    <p className="text-xs text-muted-foreground">{t("energy.dialog.pduHelp")}</p>
                  )}
                  {m.kind === "command" && root && (
                    <div className="grid grid-cols-1 gap-3">
                      {(["on", "status"] as const).map((f) => (
                        <Field
                          key={f}
                          id={id(`${f}-${i}`)}
                          label={t(`energy.dialog.${f}`)}
                          help={t(`energy.dialog.${f}Help`)}
                          error={errors[`${f}-${i}`]}
                        >
                          {(a11y) => (
                            <Input
                              id={id(`${f}-${i}`)}
                              autoComplete="off"
                              spellCheck={false}
                              className="font-mono"
                              value={m[f]}
                              onChange={(e) => setMethod(i, { [f]: e.target.value })}
                              {...a11y}
                            />
                          )}
                        </Field>
                      ))}
                    </div>
                  )}
                </li>
              ))}
            </ol>
            {form.wake.length < MAX_METHODS && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="self-start"
                onClick={() =>
                  set({ wake: [...form.wake, blank(form.wake.length === 0 ? "wol" : "bmc")] })
                }
              >
                <Plus />
                {t("energy.dialog.addMethod")}
              </Button>
            )}
          </fieldset>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Field id={id("dpm")} label={t("energy.dialog.dpm")} help={t("energy.dialog.dpmHelp")}>
              <NativeSelect
                id={id("dpm")}
                value={form.dpm}
                onChange={(e) => set({ dpm: e.target.value as PowerForm["dpm"] })}
              >
                {(["auto", "exclude"] as const).map((d) => (
                  <NativeSelectOption key={d} value={d}>
                    {t(`energy.membership.${d}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
            <Field
              id={id("standby_w")}
              label={t("energy.dialog.standbyW")}
              help={t("energy.dialog.standbyWHelp")}
              error={errors.standby_w}
            >
              {(a11y) => (
                <Input
                  id={id("standby_w")}
                  inputMode="decimal"
                  autoComplete="off"
                  placeholder="0"
                  value={form.standby_w}
                  onChange={(e) => set({ standby_w: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          </div>
          {view && (
            <TestArea
              view={view}
              started={testing}
              busy={busy}
              canTest={edited === null && node.status.online}
              confirming={confirmTest}
              onAsk={() => setConfirmTest(true)}
              onCancel={() => setConfirmTest(false)}
              onTest={() => void test()}
              onRemove={() => void remove()}
            />
          )}
        </>
      )}
    </CreateSheet>
  );
}

/** 저장된 설정의 단계·깨우기 시험(진행·결과)·지우기 */
function TestArea({
  view,
  started,
  busy,
  canTest,
  confirming,
  onAsk,
  onCancel,
  onTest,
  onRemove,
}: {
  view: NodePowerView;
  started: number | null;
  busy: boolean;
  canTest: boolean;
  confirming: boolean;
  onAsk(): void;
  onCancel(): void;
  onTest(): void;
  onRemove(): void;
}) {
  const { t } = useTranslation();
  const s = view.status;
  const verified = s.wake_verified;
  const passed = started !== null && verified && verified.at >= started;
  const failed = started !== null && s.phase === "wake_failed";
  const running = started !== null && !passed && !failed;
  return (
    <div className="flex flex-col gap-2 border-t pt-4">
      <p className="flex flex-wrap items-center gap-2 text-sm">
        <span className="text-muted-foreground">{t("energy.dialog.phase")}</span>
        <StatusChip
          tone={PHASE_TONE[s.phase]}
          busy={moving(s.phase)}
          hint={s.phase !== "active" && stateHint(`energy.${s.phase}`)}
        >
          {t(`energy.phase.${s.phase}`)}
        </StatusChip>
        <span className="text-muted-foreground">
          {verified
            ? t("energy.dialog.verified", {
                method: t(`energy.wake.${verified.method}`),
                secs: verified.secs,
              })
            : t("energy.dialog.unverified")}
        </span>
      </p>
      {confirming ? (
        <div
          role="alert"
          className="flex flex-col gap-2 rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-sm"
        >
          <p>{t("energy.dialog.testWarn", { secs: TEST_WAIT_SECS })}</p>
          <div className="flex gap-2">
            <Button type="button" size="sm" disabled={busy} onClick={onTest}>
              {t("energy.dialog.testStart")}
            </Button>
            <Button type="button" size="sm" variant="ghost" onClick={onCancel}>
              {t("common.cancel")}
            </Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={busy || !canTest || running || s.phase !== "active"}
            onClick={onAsk}
          >
            {t("energy.dialog.test")}
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="text-destructive"
            disabled={busy || s.phase !== "active"}
            onClick={onRemove}
          >
            {t("energy.dialog.remove")}
          </Button>
        </div>
      )}
      {started !== null && (
        <p
          role="status"
          data-test-result={passed ? "passed" : failed ? "failed" : "running"}
          className="text-sm"
        >
          {passed
            ? t("energy.dialog.testPassed", {
                method: t(`energy.wake.${verified!.method}`),
                secs: verified!.secs,
              })
            : failed
              ? t("energy.dialog.testFailed", { error: s.last_error ?? "" })
              : t("energy.dialog.testRunning", { phase: t(`energy.phase.${s.phase}`) })}
        </p>
      )}
    </div>
  );
}
