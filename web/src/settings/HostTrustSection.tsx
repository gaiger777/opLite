// 설정 › 호스트 신뢰(계획 105 §5): 모드(끔·audit·enforce)와 quote에 넣을 PCR, enforce 경고. 저장은 아래 저장 막대(`PATCH /settings`
// `host_trust{mode, pcrs}`). enforce에 VM이 도는 신뢰되지 않은 노드가 있으면 서버가 400 `untrusted_nodes`(`details.nodes`)로 거절한다 —
// 노드와 까닭을 보이고 "그래도 강제"(`force: true`)를 묻는다. 위트니스 아닌 모든 노드가 기능 `host-trust`를 알 때만 그린다(부르는 쪽).
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ApiError } from "@/api/client";
import { SETTINGS_KEY, useSettings } from "@/api/live";
import type { Node, Settings } from "@/api/types";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Input } from "@/components/ui/input";
import { Checkbox } from "@/components/ui/checkbox";
import { Switch } from "@/components/ui/switch";
import { Label } from "@/components/ui/label";
import {
  DEFAULT_PCRS,
  type HostTrustMode,
  parsePcrs,
  pcrsError,
  TRUST_LIST_KEY,
} from "@/nodes/trust";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { ChoiceCards, SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

const MODES: HostTrustMode[] = ["off", "audit", "enforce"];

/** 400 `untrusted_nodes`의 `details.nodes` */
export function untrustedNodes(err: unknown): { name: string; reason: string }[] | null {
  if (!(err instanceof ApiError) || err.code !== "untrusted_nodes") {
    return null;
  }
  const nodes = (err.details as { nodes?: unknown } | undefined)?.nodes;
  return Array.isArray(nodes)
    ? nodes.filter(
        (n): n is { name: string; reason: string } =>
          typeof n?.name === "string" && typeof n?.reason === "string",
      )
    : [];
}

/** 노드들이 알린 RPM 서명 키(지문 → 이름). 저장된 키는 어느 노드에도 없어도 넣는다(뺄 수 있게). */
function signingKeys(nodes: readonly Node[], saved: readonly string[]): [string, string][] {
  const found = new Map<string, string>(saved.map((k) => [k, ""]));
  for (const k of nodes.flatMap((n) => n.status.exec_watch?.keys ?? [])) {
    found.set(k.fingerprint, k.name);
  }
  return [...found].sort(([a, x], [b, y]) => x.localeCompare(y) || a.localeCompare(b));
}

/** `execNodes`: 실행 파일 감시(계획 170)를 켤 수 있으면 노드 목록, 옛 노드가 있으면 null(칸을 숨긴다) */
export function HostTrustSection({
  write,
  order,
  execNodes,
}: {
  write: boolean;
  order: number;
  execNodes: readonly Node[] | null;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const busy = useSettingsBusy();
  const saved = settings.data?.spec.host_trust;
  const savedMode: HostTrustMode = saved?.mode ?? "off";
  const savedPcrs = (saved?.pcrs ?? DEFAULT_PCRS).join(", ");
  const [mode, setMode] = useState<HostTrustMode | null>(null);
  const [pcrsText, setPcrsText] = useState<string | null>(null);
  const [pcrsOpen, setPcrsOpen] = useState(false);
  const [checked, setChecked] = useState(false);
  // TPM 제조사 확인(계획 168)
  const savedCa = saved?.tpm_ca_pem ?? "";
  const savedRequire = saved?.require_tpm_cert ?? false;
  const [caText, setCaText] = useState<string | null>(null);
  const [caOpen, setCaOpen] = useState(false);
  const [require, setRequire] = useState<boolean | null>(null);
  const ca = (caText ?? savedCa).trim();
  const requireCert = require ?? savedRequire;
  // 실행 파일 감시(계획 170): 믿는 서명 키. 비면 꺼짐
  const savedKeys = saved?.exec_watch_keys ?? [];
  const [keysDraft, setKeysDraft] = useState<string[] | null>(null);
  const [keysOpen, setKeysOpen] = useState(false);
  const keys = keysDraft ?? savedKeys;
  const keysDirty = [...keys].sort().join() !== [...savedKeys].sort().join();
  const [error, setError] = useState<string | null>(null);
  const [untrusted, setUntrusted] = useState<{ name: string; reason: string }[] | null>(null);
  // 신뢰된 호스트를 요구하는 VM이 있어 끄기가 거절됐다(계획 205): 그 VM의 수
  const [required, setRequired] = useState<number | null>(null);
  const m = mode ?? savedMode;
  const text = pcrsText ?? savedPcrs;
  const pcrs = parsePcrs(text);
  const invalid = pcrsError(pcrs);
  const title = t("settingsUi.hostTrust.title");
  const h = (key: string, values?: Record<string, unknown>) =>
    t(`settingsUi.hostTrust.${key}`, values);
  const dirty =
    m !== savedMode ||
    (pcrs ?? []).join(", ") !== savedPcrs ||
    ca !== savedCa ||
    requireCert !== savedRequire ||
    keysDirty;

  const reset = () => {
    setMode(null);
    setPcrsText(null);
    setCaText(null);
    setRequire(null);
    setKeysDraft(null);
    setChecked(false);
  };
  const send = async (revision: number, force: boolean) => {
    await patchSettings(queryClient, revision, {
      host_trust: {
        mode: m,
        pcrs: pcrs ?? [],
        ...(ca !== savedCa && { tpm_ca_pem: ca }),
        ...(requireCert !== savedRequire && { require_tpm_cert: requireCert }),
        ...(keysDirty && { exec_watch_keys: keys }),
        ...(force && { force: true }),
      },
    });
    void queryClient.invalidateQueries({ queryKey: TRUST_LIST_KEY });
  };

  useSaveUnit({
    id: "host-trust",
    order,
    title,
    changes: dirty ? [h("change")] : [],
    validate() {
      setChecked(true);
      if (invalid) setPcrsOpen(true);
      return invalid === null;
    },
    async save(latest) {
      setError(null);
      try {
        await send(latest.revision, false);
        reset();
      } catch (err) {
        const nodes = untrustedNodes(err);
        if (nodes) {
          // 신뢰되지 않은 노드에 VM이 돈다: 노드를 보이고 그래도 강제할지 묻는다
          setUntrusted(nodes);
        } else if (err instanceof ApiError && err.code === "trust_required") {
          setRequired(Number((err.details as { vms?: unknown } | undefined)?.vms ?? 0));
        } else {
          setError(settingsError(t, err));
        }
        throw err;
      }
    },
    discard() {
      reset();
      setError(null);
    },
  });

  if (!settings.data) {
    return null;
  }
  const off = !write || busy;
  const revision = settings.data.revision;
  const shownError = checked || pcrsText !== null ? invalid : null;
  const force = async () => {
    const latest = queryClient.getQueryData<Settings>(SETTINGS_KEY);
    await send(latest?.revision ?? revision, true);
    reset();
    setError(null);
  };
  return (
    <SettingsCard
      id="host-trust"
      title={title}
      sub={h("sub")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="host-trust-mode"
        name={h("mode")}
        description={h("modeShort")}
        value={h(`modes.${m}`)}
        badge={m === "off" ? "default" : "changed"}
      >
        <ChoiceCards
          name="host-trust-mode"
          labelledBy="setting-host-trust-mode-name"
          value={m}
          disabled={off}
          choices={MODES.map((value) => ({
            value,
            label: h(`modes.${value}`),
            description: h(`modeHint.${value}`),
          }))}
          onChange={(next) => setMode(next === savedMode ? null : next)}
        />
        {m === "enforce" && (
          <p role="note" className="text-[12.5px] text-warning-fg">
            {h("enforceWarning")}
          </p>
        )}
      </SettingRow>
      <SettingRow
        id="host-trust-pcrs"
        name={h("pcrs")}
        description={h("pcrsShort")}
        value={(pcrs ?? []).join(", ") || "—"}
        badge={text.replace(/\s/g, "") === DEFAULT_PCRS.join(",") ? "default" : "changed"}
        canChange={write}
        open={pcrsOpen || shownError !== null}
        onOpenChange={setPcrsOpen}
      >
        <div className="flex flex-col gap-1">
          <Label htmlFor="host-trust-pcrs" className="text-xs font-normal text-muted-foreground">
            {h("pcrsLabel")}
          </Label>
          <Input
            id="host-trust-pcrs"
            autoComplete="off"
            spellCheck={false}
            inputMode="numeric"
            placeholder="0, 1, 2, 3, 4, 5, 6, 7"
            value={text}
            disabled={off}
            aria-invalid={shownError !== null}
            aria-describedby="host-trust-pcrs-help"
            onChange={(e) => setPcrsText(e.target.value === savedPcrs ? null : e.target.value)}
          />
          <p id="host-trust-pcrs-help" className="text-xs text-muted-foreground">
            {h("pcrsHelp")}
          </p>
          {shownError && (
            <p role="alert" className="text-xs text-destructive">
              {t(shownError)}
            </p>
          )}
        </div>
      </SettingRow>
      <SettingRow
        id="host-trust-ca"
        name={h("ca")}
        description={h("caShort")}
        value={h(ca ? "caSet" : "caNone")}
        badge={ca ? "changed" : "default"}
        canChange={write}
        open={caOpen}
        onOpenChange={setCaOpen}
      >
        <div className="flex flex-col gap-1">
          <Label htmlFor="host-trust-ca" className="text-xs font-normal text-muted-foreground">
            {h("caLabel")}
          </Label>
          <textarea
            id="host-trust-ca"
            rows={5}
            spellCheck={false}
            autoComplete="off"
            value={caText ?? savedCa}
            disabled={off}
            aria-describedby="host-trust-ca-help"
            onChange={(e) => setCaText(e.target.value)}
            className="w-full min-w-0 rounded-lg border border-input bg-transparent px-2.5 py-1 font-mono text-xs break-all outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30"
          />
          <p id="host-trust-ca-help" className="text-xs text-muted-foreground">
            {h("caHelp")}
          </p>
        </div>
      </SettingRow>
      <SettingRow
        id="host-trust-require-cert"
        name={h("requireCert")}
        description={h("requireCertShort")}
        badge={requireCert ? "changed" : "default"}
        control={
          <Switch
            checked={requireCert}
            disabled={off || (!ca && !requireCert)}
            aria-labelledby="setting-host-trust-require-cert-name"
            onCheckedChange={(v) => setRequire(v)}
          />
        }
      />
      {execNodes && (
        <SettingRow
          id="host-trust-exec"
          name={h("exec")}
          description={h("execShort")}
          value={keys.length > 0 ? h("execOn", { count: keys.length }) : h("execOff")}
          badge={keys.length > 0 ? "changed" : "default"}
          canChange={write}
          open={keysOpen}
          onOpenChange={setKeysOpen}
        >
          <div className="flex flex-col gap-2 text-[13px]">
            <p className="text-xs text-muted-foreground">{h("execHelp")}</p>
            {signingKeys(execNodes, savedKeys).map(([key, name]) => (
              <div key={key} className="flex items-start gap-2">
                <Checkbox
                  id={`exec-key-${key}`}
                  checked={keys.includes(key)}
                  disabled={off}
                  onCheckedChange={(v) =>
                    setKeysDraft(v === true ? [...keys, key] : keys.filter((k) => k !== key))
                  }
                />
                <Label
                  htmlFor={`exec-key-${key}`}
                  className="flex min-w-0 flex-col items-start gap-0 font-normal"
                >
                  <span className="break-words">{name || h("execKeyGone")}</span>
                  <span className="font-mono text-xs break-all text-muted-foreground">{key}</span>
                </Label>
              </div>
            ))}
            {signingKeys(execNodes, savedKeys).length === 0 && <p>{h("execNoKeys")}</p>}
            {savedKeys.length === 0 && keys.length > 0 && (
              <p role="note" className="break-keep text-warning-fg">
                {h("execOnNote")}
              </p>
            )}
            {savedKeys.length > 0 && keys.length === 0 && (
              <p role="note" className="break-keep text-warning-fg">
                {h("execOffNote")}
              </p>
            )}
          </div>
        </SettingRow>
      )}
      <ConfirmDialog
        open={required !== null}
        onOpenChange={(open) => !open && setRequired(null)}
        title={h("offTitle")}
        description={h("offDescription", { count: required ?? 0 })}
        confirmLabel={h("offConfirm")}
        onConfirm={force}
      />
      <ConfirmDialog
        open={untrusted !== null}
        onOpenChange={(open) => !open && setUntrusted(null)}
        title={h("forceTitle")}
        description={h("forceDescription")}
        confirmLabel={h("force")}
        impact={(untrusted ?? []).map((n) => `${n.name}: ${n.reason}`)}
        onConfirm={force}
      />
    </SettingsCard>
  );
}
