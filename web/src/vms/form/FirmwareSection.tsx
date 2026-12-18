import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { Node } from "@/api/types";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Switch } from "@/components/ui/switch";
import { clusterHas } from "@/storage/san";
import {
  CONFIDENTIAL_VM,
  type ConflictField,
  confidentialConflicts,
  confidentialFields,
  CVM_TECHS,
  type CvmTech,
  readyTechs,
  techLabel,
} from "@/vms/confidential";
import { firmwareUnavailable, type VmFormValues } from "@/vms/form";
import { HARDENED_FIELDS, hardenedFields } from "@/vms/hardened";

type Reason = { key: string; values?: Record<string, string> } | null;

/** 스위치 하나와 설명·막힌 이유·오류 */
function Toggle({
  id,
  label,
  help,
  checked,
  disabled,
  reason,
  error,
  info,
  soft = false,
  onChange,
}: {
  id: string;
  label: string;
  help: string;
  checked: boolean;
  disabled: boolean;
  reason: Reason;
  error?: string;
  /** 도움말 패널 주제(`helpInfo.<info>`) */
  info?: string;
  /** 까닭이 오류가 아니라 안내다(강화 VM이 잠근 칸 — 켠 채로도 회색) */
  soft?: boolean;
  onChange: (checked: boolean) => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center gap-2">
        <Switch
          id={id}
          aria-describedby={`${id}-hint`}
          aria-invalid={error ? true : undefined}
          disabled={disabled}
          checked={checked}
          onCheckedChange={onChange}
        />
        <Label htmlFor={id}>{label}</Label>
        {info && <InfoButton topic={info} label={label} line={help} />}
      </div>
      <p id={`${id}-hint`} className="text-xs text-muted-foreground">
        {help}
      </p>
      {reason && (
        // 켠 채로 쓸 수 없으면 오류처럼 알린다.
        <p
          className={
            checked && !soft ? "text-sm text-destructive" : "text-sm text-muted-foreground"
          }
        >
          {t(reason.key, reason.values)}
        </p>
      )}
      {error && <p className="text-sm text-destructive">{t(error)}</p>}
    </div>
  );
}

/**
 * 기밀 VM 고르기(계획 106 §7): 끔·SEV-SNP·TDX. 모든 노드가 `confidential-vm`을 알 때만 보이고(이미 기밀이면 늘), 그 기술이
 * `ready`인 노드가 있어야 고를 수 있다. 고르면 함께 쓸 수 없는 칸을 맞추고(q35·UEFI·`host` 모델, Secure Boot·TPM·핫플러그
 * 상한·hugepages·NUMA 메모리 묶기 끔) 무엇을 바꿨는지 한 줄로 알린다 — 그 칸들은 끌 때까지 잠긴다. 끄면 강화 VM은 TPM·Secure
 * Boot를 다시 채운다. 실행 중인 VM은 바꿀 수 없고(409 `vm_running`), GPU를 쓰는 VM은 GPU를 먼저 뺀다.
 */
function ConfidentialField({
  values,
  nodes,
  stopped,
  gpus,
  onChange,
}: {
  values: VmFormValues;
  nodes: Node[] | undefined;
  stopped: boolean;
  gpus: boolean;
  onChange: (patch: Partial<VmFormValues>) => void;
}) {
  const { t } = useTranslation();
  // 고를 때 맞춘 칸(그 뒤로 보인다)
  const [fixed, setFixed] = useState<ConflictField[]>([]);
  const on = values.confidential !== "";
  if (!on && !clusterHas(nodes, CONFIDENTIAL_VM)) {
    return null;
  }
  const ready = readyTechs(nodes);
  const lock: Reason = !stopped
    ? { key: "vmForm.confidentialRunning" }
    : gpus && !on
      ? { key: "vmForm.confidentialGpus" }
      : null;
  const choose = (next: CvmTech | "") => {
    if (next === "") {
      setFixed([]);
      // 강화 VM은 기밀이 아니면 TPM·Secure Boot가 있어야 한다(서버 `hardened_requires`)
      onChange(values.hardened ? { ...HARDENED_FIELDS, confidential: "" } : { confidential: "" });
      return;
    }
    if (!on) {
      setFixed(confidentialConflicts(values));
    }
    onChange(confidentialFields(values, next));
  };
  return (
    <div className="flex flex-col gap-1.5">
      <Field
        id="vm-confidential"
        label={t("vmForm.confidential")}
        help={t("vmForm.confidentialHint")}
        info="vmForm.confidential"
      >
        {(a11y) => (
          <NativeSelect
            {...a11y}
            id="vm-confidential"
            className="w-full"
            value={values.confidential}
            disabled={lock !== null}
            onChange={(e) => choose(e.target.value as CvmTech | "")}
          >
            <NativeSelectOption value="">{t("vmForm.confidentialOff")}</NativeSelectOption>
            {CVM_TECHS.map((tech) => {
              const usable = ready.includes(tech) || values.confidential === tech;
              return (
                <NativeSelectOption key={tech} value={tech} disabled={!usable}>
                  {usable
                    ? techLabel(tech)
                    : t("vmForm.confidentialNoNode", { tech: techLabel(tech) })}
                </NativeSelectOption>
              );
            })}
          </NativeSelect>
        )}
      </Field>
      {lock && <p className="text-sm text-muted-foreground">{t(lock.key)}</p>}
      {!on && ready.length === 0 && (
        <p className="text-sm text-muted-foreground">{t("vmForm.confidentialNone")}</p>
      )}
      {on && <p className="text-sm text-muted-foreground">{t("vmForm.confidentialMoves")}</p>}
      {on && fixed.length > 0 && (
        <p role="status" className="text-sm text-muted-foreground">
          {t("vmForm.confidentialFixed", {
            fields: fixed.map((f) => t(`vmForm.confidentialField.${f}`)).join(", "),
          })}
        </p>
      )}
    </div>
  );
}

/**
 * 보안 카드: (고치기에서) 강화 VM 스위치, 기밀 VM(계획 106), TPM 2.0과 Secure Boot. 둘 다 UEFI가 있어야 하고, 고른 노드(자동이면 어느 노드든)가 그 능력을 알려야 켤 수
 * 있다(이미 켠 것은 끌 수 있다). Secure Boot는 멈춘 VM에서만, UEFI 변수가 이미 있는 VM(`firmwareNode`)이면 VM 화면의 펌웨어
 * 초기화와 함께만 바꾼다(PUT은 409 `firmware_reset_required`).
 */
export function SecuritySection({
  values,
  errors,
  onChange,
  nodes,
  stopped,
  firmwareNode,
  live,
  hardened,
  gpus = false,
}: {
  values: VmFormValues;
  errors: Record<string, string>;
  onChange: (patch: Partial<VmFormValues>) => void;
  nodes: Node[] | undefined;
  /** 멈춘 VM이거나 새 VM이다. */
  stopped: boolean;
  /** UEFI 변수가 있는 노드(`status.firmware_node`). 새 VM은 없다. */
  firmwareNode: string | null;
  /** 실행 중이다(TPM은 다음 시작 때 적용). */
  live: boolean;
  /**
   * 강화 VM 스위치(계획 104 — VM 고치기만, 만들기 화면은 제 스위치가 암호화 칸까지 채운다): 암호화 VM인지(아니면 켤 수 없음 —
   * 암호화는 `vm encrypt`로)와 모든 노드가 `hardened-vm`을 아는지
   */
  hardened?: { encrypted: boolean; ready: boolean };
  /** VM이 GPU를 쓴다(고치기 — 기밀 VM은 GPU를 쓰지 못한다) */
  gpus?: boolean;
}) {
  const { t } = useTranslation();
  const bios = values.firmware !== "uefi";
  const capReason = (cap: "tpm" | "secure_boot"): Reason =>
    bios ? { key: "vmForm.needsUefi" } : firmwareUnavailable(nodes, values.node, cap);
  const tpmReason = capReason("tpm");
  // Secure Boot를 바꿀 수 없는 이유가 먼저다(켤 수 없는 이유보다).
  const sbLocked: Reason = !stopped
    ? { key: "vmForm.secureBootRunning" }
    : firmwareNode
      ? { key: "vmForm.secureBootReset" }
      : null;
  const sbReason = sbLocked ?? capReason("secure_boot");
  // 기밀 VM은 TPM·Secure Boot를 켤 수 없고(서버 400 `confidential_conflicts`), 강화 VM은 끌 수 없다(서버 400
  // `hardened_requires` — 먼저 강화를 끈다)
  const cvm = values.confidential !== "";
  const locked: Reason = values.hardened && !cvm ? { key: "vmForm.hardenedLocked" } : null;
  const hardReason: Reason =
    hardened && !values.hardened
      ? !hardened.ready
        ? { key: "vmForm.hardenedFeatureOff" }
        : !hardened.encrypted
          ? { key: "vmForm.hardenedEncrypt" }
          : null
      : null;
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t("vmForm.security")}</CardTitle>
      </CardHeader>
      <CardContent className="flex flex-col gap-4">
        {live && <p className="text-sm text-muted-foreground">{t("vmForm.securityLive")}</p>}
        {hardened && (
          <Toggle
            id="vm-hardened"
            label={t("vmForm.hardened")}
            help={t("vmForm.hardenedHint")}
            checked={values.hardened}
            disabled={hardReason !== null}
            reason={hardReason}
            onChange={(on) => onChange(on ? hardenedFields(values) : { hardened: false })}
          />
        )}
        <ConfidentialField
          values={values}
          nodes={nodes}
          stopped={stopped}
          gpus={gpus}
          onChange={onChange}
        />
        <Toggle
          id="vm-tpm"
          label={t("vmForm.tpm")}
          help={t("vmForm.tpmHint")}
          info="vmForm.tpm"
          checked={values.tpm}
          disabled={cvm || (tpmReason !== null && !values.tpm) || (locked !== null && values.tpm)}
          reason={
            cvm
              ? { key: "vmForm.confidentialLocked" }
              : values.tpm
                ? (locked ?? tpmReason)
                : tpmReason
          }
          soft={values.tpm && locked !== null}
          error={errors.tpm}
          onChange={(tpm) => onChange({ tpm })}
        />
        <Toggle
          id="vm-secure-boot"
          label={t("vmForm.secureBoot")}
          help={t("vmForm.secureBootHint")}
          info="vmForm.secureBoot"
          checked={values.secureBoot}
          disabled={
            cvm ||
            sbLocked !== null ||
            (sbReason !== null && !values.secureBoot) ||
            (locked !== null && values.secureBoot)
          }
          reason={
            cvm && sbLocked === null
              ? { key: "vmForm.confidentialLocked" }
              : (sbReason ?? (values.secureBoot ? locked : null))
          }
          soft={sbReason === null && values.secureBoot && locked !== null}
          error={errors.secureBoot}
          onChange={(secureBoot) => onChange({ secureBoot })}
        />
      </CardContent>
    </Card>
  );
}

/**
 * 게스트 에이전트 카드: QEMU 게스트 에이전트 채널, 스냅샷·백업 때 파일 시스템 얼리기, 끄는 방법. 채널을 붙이거나 떼는 것은
 * 다음 시작 때, 얼리기·끄는 방법은 곧바로 적용된다.
 */
export function GuestAgentSection({
  values,
  onChange,
  live,
}: {
  values: VmFormValues;
  onChange: (patch: Partial<VmFormValues>) => void;
  live: boolean;
}) {
  const { t } = useTranslation();
  return (
    <Card>
      <CardHeader>
        <CardTitle>{t("vmForm.guestAgent")}</CardTitle>
      </CardHeader>
      <CardContent className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <div className="sm:col-span-2">
          <Toggle
            id="vm-guest-agent"
            label={t("vmForm.guestAgentOn")}
            help={t(live ? "vmForm.guestAgentLive" : "vmForm.guestAgentHint")}
            info="vmForm.guestAgent"
            checked={values.guestAgent}
            disabled={false}
            reason={null}
            onChange={(guestAgent) => onChange({ guestAgent })}
          />
        </div>
        {values.guestAgent && (
          <>
            <div className="sm:col-span-2">
              <Toggle
                id="vm-agent-freeze"
                label={t("vmForm.agentFreeze")}
                help={t("vmForm.agentFreezeHint")}
                checked={values.agentFreeze}
                disabled={false}
                reason={null}
                onChange={(agentFreeze) => onChange({ agentFreeze })}
              />
            </div>
            <Field
              id="vm-agent-shutdown"
              label={t("vmForm.agentShutdown")}
              help={t("help.vmForm.agentShutdown")}
            >
              {(a11y) => (
                <NativeSelect
                  {...a11y}
                  id="vm-agent-shutdown"
                  className="w-full"
                  value={values.agentShutdown}
                  onChange={(e) =>
                    onChange({ agentShutdown: e.target.value as VmFormValues["agentShutdown"] })
                  }
                >
                  <NativeSelectOption value="agent">
                    {t("vmForm.agentShutdownAgent")}
                  </NativeSelectOption>
                  <NativeSelectOption value="acpi">
                    {t("vmForm.agentShutdownAcpi")}
                  </NativeSelectOption>
                </NativeSelect>
              )}
            </Field>
            <div className="sm:col-span-2">
              <Toggle
                id="vm-agent-install"
                label={t("vmForm.agentInstall")}
                help={t("vmForm.agentInstallHint")}
                checked={values.agentInstall}
                disabled={false}
                reason={null}
                onChange={(agentInstall) => onChange({ agentInstall })}
              />
            </div>
            <Field
              id="vm-agent-kind"
              label={t("vmForm.agentKind")}
              help={t(`vmForm.agentKindHint.${values.agentKind}`)}
            >
              {(a11y) => (
                <NativeSelect
                  {...a11y}
                  id="vm-agent-kind"
                  className="w-full"
                  value={values.agentKind}
                  onChange={(e) =>
                    onChange({ agentKind: e.target.value as VmFormValues["agentKind"] })
                  }
                >
                  <NativeSelectOption value="auto">{t("vmForm.agentKindAuto")}</NativeSelectOption>
                  <NativeSelectOption value="qemu_ga">
                    {t("vmForm.agentKindQemuGa")}
                  </NativeSelectOption>
                  <NativeSelectOption value="orbivisor">
                    {t("vmForm.agentKindOrbivisor")}
                  </NativeSelectOption>
                </NativeSelect>
              )}
            </Field>
          </>
        )}
      </CardContent>
    </Card>
  );
}
