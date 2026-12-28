// VM 목록의 HA 칸(계획 135): 켜짐(보호 중)·보호 준비 중·꺼짐과 켤 수 없는 까닭, 권한이 있으면 그 자리에서 켜고 끈다.
import { TriangleAlert } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import type { Vm } from "@/api/types";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { StatusChip } from "@/components/StatusChip";
import { Switch } from "@/components/ui/switch";
import { errorMessage } from "@/i18n/errors";
import { haProtection } from "@/vms/haList";

/** `POST /vms/{key}/ha` */
export function useSetHa() {
  const api = useApi();
  return (vm: Vm, enabled: boolean) =>
    call(api.POST("/vms/{key}/ha", { params: { path: { key: vm.id } }, body: { enabled } }));
}

export function HaCell({
  vm,
  block,
  caution = null,
  canToggle,
}: {
  vm: Vm;
  /** 켤 수 없는 까닭(이미 번역한 글), 켤 수 있으면 null */
  block: string | null;
  /** 켤 수는 있지만 알릴 것(복제 없는 로컬 디스크 — 이미 번역한 글) */
  caution?: string | null;
  /** 이 VM의 `vm.config`가 있고 클러스터가 목록 켜기를 안다 */
  canToggle: boolean;
}) {
  const { t } = useTranslation();
  const setHa = useSetHa();
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const state = haProtection(vm);
  const on = state !== "off";

  async function turnOn() {
    setBusy(true);
    try {
      await setHa(vm, true);
    } catch (err) {
      toast.error(t("vms.haList.failed", { name: vm.name, error: errorMessage(t, err) }));
    } finally {
      setBusy(false);
    }
  }

  const label =
    state === "protected" ? (
      <StatusChip tone="success" title={t("vms.haList.protectedTitle")}>
        {t("vms.haList.protected")}
      </StatusChip>
    ) : state === "pending" ? (
      <StatusChip tone="warning" busy title={t("vms.haList.pendingTitle")}>
        {t("vms.haList.pending")}
      </StatusChip>
    ) : block ? (
      // 켤 수 없음: 까닭은 title과 sr-only(아래)
      <span className="text-xs whitespace-nowrap text-muted-foreground" title={block}>
        {t("vms.haList.unavailable")}
      </span>
    ) : (
      <span className="text-muted-foreground">
        <span aria-hidden>—</span>
        <span className="sr-only">{t("vms.haOff")}</span>
      </span>
    );

  // 경고 아이콘은 HA를 켠 VM에만 보인다. 꺼진 VM은 켜기 전에 알 수 있게 스위치의 title로만 알린다.
  const warn = caution && on && (
    <span className="inline-flex text-warning-fg" title={caution}>
      <TriangleAlert aria-hidden className="size-3.5" />
      <span className="sr-only">{caution}</span>
    </span>
  );
  if (!canToggle) {
    return (
      <span className="inline-flex items-center gap-2">
        {label}
        {warn}
        {!on && block && <span className="sr-only">{block}</span>}
      </span>
    );
  }
  // 켤 수 없으면 스위치를 막고 까닭을 title·sr-only로 보인다(끄기는 언제든 된다).
  const blocked = !on && block !== null;
  return (
    <span
      className="inline-flex items-center gap-2"
      title={(blocked ? block : !on && caution) || undefined}
    >
      <Switch
        checked={on}
        disabled={busy || blocked}
        aria-label={t(on ? "vms.haList.turnOff" : "vms.haList.turnOn", { name: vm.name })}
        aria-describedby={blocked ? `ha-block-${vm.id}` : undefined}
        onCheckedChange={(next) => (next ? void turnOn() : setConfirm(true))}
      />
      {label}
      {warn}
      {blocked && (
        <span id={`ha-block-${vm.id}`} className="sr-only">
          {block}
        </span>
      )}
      <ConfirmDialog
        open={confirm}
        onOpenChange={setConfirm}
        title={t("vms.haList.offTitle", { name: vm.name })}
        description={t("vms.haList.offDescription")}
        confirmLabel={t("vms.haList.offConfirm")}
        onConfirm={async () => {
          await setHa(vm, false);
        }}
      />
    </span>
  );
}
