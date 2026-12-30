// 설정 › 일반 › 스마트 PDU(계획 123 §9): 등록한 PDU(읽힘·콘센트 수·제어·레거시 경고·매핑한 노드)와 더하기·고치기·시험·지우기.
// 관리자만 그린다(PDU는 자격 증명을 든 종류 — 읽기도 cluster.admin). 저장 막대를 쓰지 않고 대화상자마다 바로 보낸다
// (`POST·PUT·DELETE /pdus`, 시험 `POST /pdus/{key}/test`, Redfish 지문 `POST /pdus/probe`). 비밀번호는 다시 보이지 않는다.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { CreateSheet } from "@/components/CreateSheet";
import { FormDialog } from "@/components/FormDialog";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { SettingsCard } from "@/settings/parts";
import {
  AUTHS,
  isLegacy,
  isV3,
  PDUS_KEY,
  type PduForm,
  pduErrors,
  pduFormOf,
  pduSpecOf,
  type PduTestResult,
  type PduView,
  VENDORS,
} from "@/settings/pdu";
import { stateHint } from "@/stateHints/stateHint";

export function PduSection() {
  const api = useApi();
  const { t } = useTranslation();
  const p = (key: string, values?: Record<string, unknown>) => t(`settingsUi.pdu.${key}`, values);
  const list = useQuery({ queryKey: PDUS_KEY, queryFn: () => call(api.GET("/pdus")) });
  const [editing, setEditing] = useState<PduView | "new" | null>(null);
  const [testing, setTesting] = useState<{ name: string; result: PduTestResult } | null>(null);
  const [testError, setTestError] = useState<string | null>(null);
  const [removing, setRemoving] = useState<PduView | null>(null);
  const queryClient = useQueryClient();
  const items = list.data?.items ?? [];

  async function test(pdu: PduView) {
    setTestError(null);
    try {
      const result = await call(
        api.POST("/pdus/{key}/test", { params: { path: { key: pdu.name } } }),
      );
      setTesting({ name: pdu.name, result });
    } catch (err) {
      setTestError(`${pdu.name}: ${err instanceof Error ? err.message : String(err)}`);
    }
    void queryClient.invalidateQueries({ queryKey: PDUS_KEY });
  }

  return (
    <SettingsCard
      id="pdus"
      title={p("title")}
      sub={p("sub")}
      actions={
        <Button type="button" size="sm" variant="outline" onClick={() => setEditing("new")}>
          {p("add")}
        </Button>
      }
      alert={
        testError && (
          <p role="alert" className="text-sm text-destructive">
            {testError}
          </p>
        )
      }
    >
      {items.length === 0 ? (
        <p className="px-4 py-3 text-sm text-muted-foreground sm:px-[18px]">
          {list.isPending ? t("common.loading") : p("empty")}
        </p>
      ) : (
        items.map((pdu) => {
          const reachable = pdu.status.reachable;
          const mapped = Object.entries(pdu.spec.mapped);
          return (
            <div
              key={pdu.id}
              className="flex flex-wrap items-center gap-x-3 gap-y-1.5 px-4 py-3 sm:px-[18px]"
            >
              <div className="flex min-w-0 flex-1 flex-col gap-0.5">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-medium">{pdu.name}</span>
                  <StatusChip
                    tone={
                      reachable === true ? "success" : reachable === false ? "danger" : "neutral"
                    }
                    hint={
                      reachable !== true &&
                      stateHint(reachable === false ? "settings.pduFailed" : "settings.pduWaiting")
                    }
                  >
                    {p(reachable === true ? "read" : reachable === false ? "failed" : "waiting")}
                  </StatusChip>
                  {isLegacy(pdu) && (
                    <StatusChip tone="warning" hint={stateHint("settings.pduLegacy")}>
                      {p("legacy")}
                    </StatusChip>
                  )}
                  {pdu.spec.control && <StatusChip tone="info">{p("controlOn")}</StatusChip>}
                </div>
                <span className="text-xs text-muted-foreground">
                  {[
                    `${pdu.spec.protocol === "snmp" ? `SNMP ${pdu.spec.snmp_version}` : "Redfish"} · ${pdu.spec.address}`,
                    pdu.status.vendor && p(`vendors.${pdu.status.vendor}`),
                    pdu.status.model,
                    pdu.status.outlets > 0 && p("outlets", { count: pdu.status.outlets }),
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
                {pdu.status.error && (
                  <span className="text-xs text-destructive">{pdu.status.error}</span>
                )}
                {mapped.length > 0 && (
                  <span className="text-xs text-muted-foreground">
                    {p("mapped", {
                      nodes: mapped.map(([n, o]) => `${n} ← ${o.join("+")}`).join(" · "),
                    })}
                  </span>
                )}
              </div>
              <div className="flex gap-1.5">
                <Button type="button" size="sm" variant="ghost" onClick={() => void test(pdu)}>
                  {p("test")}
                </Button>
                <Button type="button" size="sm" variant="ghost" onClick={() => setEditing(pdu)}>
                  {p("edit")}
                </Button>
                <Button type="button" size="sm" variant="ghost" onClick={() => setRemoving(pdu)}>
                  {t("common.delete")}
                </Button>
              </div>
            </div>
          );
        })
      )}
      {editing && (
        <PduDialog
          stored={editing === "new" ? undefined : editing}
          onClose={() => setEditing(null)}
        />
      )}
      {testing && <TestDialog {...testing} onClose={() => setTesting(null)} />}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        title={p("removeTitle", { name: removing?.name })}
        description={p("removeDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          if (!removing) return;
          await call(api.DELETE("/pdus/{key}", { params: { path: { key: removing.name } } }));
          await queryClient.invalidateQueries({ queryKey: PDUS_KEY });
          setRemoving(null);
        }}
      />
    </SettingsCard>
  );
}

function TestDialog({
  name,
  result,
  onClose,
}: {
  name: string;
  result: PduTestResult;
  onClose(): void;
}) {
  const { t, i18n } = useTranslation();
  const p = (key: string, values?: Record<string, unknown>) => t(`settingsUi.pdu.${key}`, values);
  const num = (v: number, digits: number) =>
    v.toLocaleString(i18n.language, { maximumFractionDigits: digits });
  return (
    <FormDialog
      size="xl"
      title={p("testTitle", { name })}
      description={p("testDescription", {
        node: result.tested_from,
        vendor: p(`vendors.${result.vendor}`),
      })}
      submitLabel={p("close")}
      onClose={onClose}
      onSubmit={async () => true}
    >
      {result.control_ok !== undefined && (
        <p className={result.control_ok ? "text-sm" : "text-sm text-destructive"}>
          {p(result.control_ok ? "controlOk" : "controlFailed")}
        </p>
      )}
      <table className="w-full text-[13px]">
        <thead>
          <tr className="text-left text-xs text-muted-foreground">
            <th className="py-1 font-normal">{p("outlet")}</th>
            <th className="py-1 font-normal">{p("outletName")}</th>
            <th className="py-1 text-right font-normal">{p("watts")}</th>
            <th className="py-1 text-right font-normal">{p("energy")}</th>
            <th className="py-1 pl-4 font-normal">{p("state")}</th>
          </tr>
        </thead>
        <tbody>
          {result.outlets.map((o) => (
            <tr key={o.id} className="border-t">
              <td className="py-1 font-mono">{o.id}</td>
              <td className="py-1">{o.name ?? ""}</td>
              <td className="py-1 text-right tabular-nums">
                {o.watts === undefined ? "—" : `${num(o.watts, 1)} W`}
              </td>
              <td className="py-1 text-right tabular-nums">
                {o.energy_wh === undefined ? "—" : `${num(o.energy_wh / 1000, 1)} kWh`}
              </td>
              <td className="py-1 pl-4">{o.on === undefined ? "—" : p(o.on ? "on" : "off")}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </FormDialog>
  );
}

function PduDialog({ stored, onClose }: { stored?: PduView; onClose(): void }) {
  const api = useApi();
  const { t } = useTranslation();
  const p = (key: string, values?: Record<string, unknown>) => t(`settingsUi.pdu.${key}`, values);
  const queryClient = useQueryClient();
  const [form, setForm] = useState<PduForm>(() => pduFormOf(stored));
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [probing, setProbing] = useState(false);
  const set = (patch: Partial<PduForm>) => setForm((f) => ({ ...f, ...patch }));
  const id = (f: string) => `pdu-${f}`;
  const v3 = isV3(form);
  const v2c = form.protocol === "snmp" && form.snmp_version === "v2c";

  async function submit(): Promise<boolean> {
    const found = pduErrors(form, stored);
    setErrors(found);
    if (Object.keys(found).length > 0) return false;
    const spec = pduSpecOf(form);
    if (stored) {
      await call(
        api.PUT("/pdus/{key}", {
          params: { path: { key: stored.name }, header: { "If-Match": stored.revision } },
          body: { labels: stored.labels, spec },
        }),
      );
    } else {
      await call(api.POST("/pdus", { body: { name: form.name.trim(), spec } }));
    }
    await queryClient.invalidateQueries({ queryKey: PDUS_KEY });
    return true;
  }

  async function probe() {
    setProbing(true);
    try {
      const r = await call(api.POST("/pdus/probe", { body: { address: form.address.trim() } }));
      set({ fingerprint: r.fingerprint });
    } catch (err) {
      setErrors((e) => ({ ...e, fingerprint: err instanceof Error ? err.message : String(err) }));
    } finally {
      setProbing(false);
    }
  }

  const text = (
    field: keyof PduForm,
    label: string,
    opts: { help?: string; secret?: boolean; mono?: boolean } = {},
  ) => (
    <Field id={id(field)} label={label} help={opts.help} error={errors[field]}>
      {(a11y) => (
        <Input
          id={id(field)}
          type={opts.secret ? "password" : "text"}
          autoComplete={opts.secret ? "new-password" : "off"}
          spellCheck={false}
          className={opts.mono ? "font-mono" : undefined}
          placeholder={opts.secret && stored ? p("keepPassword") : undefined}
          value={form[field] as string}
          onChange={(e) => set({ [field]: e.target.value } as Partial<PduForm>)}
          {...a11y}
        />
      )}
    </Field>
  );

  return (
    <CreateSheet
      title={stored ? p("editTitle", { name: stored.name }) : p("addTitle")}
      description={p("dialogDescription")}
      submitLabel={t("common.save")}
      onClose={onClose}
      onSubmit={submit}
    >
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        {!stored && text("name", p("name"))}
        {text("address", p("address"), { help: p("addressHelp") })}
        <Field id={id("protocol")} label={p("protocol")}>
          <NativeSelect
            id={id("protocol")}
            value={form.protocol}
            onChange={(e) => set({ protocol: e.target.value as PduForm["protocol"] })}
          >
            <NativeSelectOption value="snmp">SNMP</NativeSelectOption>
            <NativeSelectOption value="redfish">Redfish (HTTPS)</NativeSelectOption>
          </NativeSelect>
        </Field>
        {text("poll_secs", p("poll"), { help: p("pollHelp") })}
      </div>
      {form.protocol === "snmp" ? (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          <Field id={id("vendor")} label={p("vendor")}>
            <NativeSelect
              id={id("vendor")}
              value={form.vendor}
              onChange={(e) => set({ vendor: e.target.value as PduForm["vendor"] })}
            >
              {VENDORS.map((v) => (
                <NativeSelectOption key={v} value={v}>
                  {p(`vendors.${v}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Field>
          <Field id={id("snmp_version")} label={p("version")}>
            <NativeSelect
              id={id("snmp_version")}
              value={form.snmp_version}
              onChange={(e) => set({ snmp_version: e.target.value as PduForm["snmp_version"] })}
            >
              <NativeSelectOption value="v3">{p("v3")}</NativeSelectOption>
              <NativeSelectOption value="v2c">{p("v2c")}</NativeSelectOption>
            </NativeSelect>
          </Field>
          {v3 && (
            <Field id={id("auth")} label={p("auth")}>
              <NativeSelect
                id={id("auth")}
                value={form.auth}
                onChange={(e) => set({ auth: e.target.value as PduForm["auth"] })}
              >
                {AUTHS.map((a) => (
                  <NativeSelectOption key={a} value={a}>
                    {a === "sha1" ? p("sha1") : a.toUpperCase().replace("SHA", "SHA-")}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
          )}
        </div>
      ) : (
        <div className="flex items-end gap-2">
          <div className="min-w-0 flex-1">
            {text("fingerprint", p("fingerprint"), { help: p("fingerprintHelp"), mono: true })}
          </div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={probing || form.address.trim() === ""}
            onClick={() => void probe()}
          >
            {p("probe")}
          </Button>
        </div>
      )}
      {(v2c || (v3 && form.auth === "sha1")) && (
        <div className="flex flex-col gap-1 rounded-md bg-warning/10 p-2.5">
          <div className="flex items-center gap-2">
            <Checkbox
              id={id("allow_legacy")}
              checked={form.allow_legacy}
              onCheckedChange={(c) => set({ allow_legacy: c === true })}
            />
            <Label htmlFor={id("allow_legacy")} className="text-sm">
              {p("allowLegacy")}
            </Label>
          </div>
          <p className="text-xs text-muted-foreground">{p("legacyWarning")}</p>
          {errors.allow_legacy && (
            <p role="alert" className="text-xs text-destructive">
              {t(errors.allow_legacy)}
            </p>
          )}
        </div>
      )}
      <fieldset className="flex flex-col gap-2 border-t pt-3">
        <legend className="text-sm font-medium">{p("readAccount")}</legend>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          {!v2c && text("user", p("user"), { help: p("userHelp") })}
          {text("password", v2c ? p("community") : p("password"), { secret: true })}
          {v3 && text("priv_password", p("privPassword"), { secret: true })}
        </div>
      </fieldset>
      <fieldset className="flex flex-col gap-2 border-t pt-3">
        <div className="flex items-center gap-2">
          <Checkbox
            id={id("control")}
            checked={form.control}
            onCheckedChange={(c) => set({ control: c === true })}
          />
          <Label htmlFor={id("control")} className="text-sm font-medium">
            {p("control")}
          </Label>
        </div>
        <p className="text-xs text-muted-foreground">{p("controlHelp")}</p>
        {form.control && (
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            {!v2c && text("control_user", p("user"))}
            {text("control_password", v2c ? p("community") : p("password"), { secret: true })}
            {v3 && text("control_priv_password", p("privPassword"), { secret: true })}
          </div>
        )}
      </fieldset>
    </CreateSheet>
  );
}
