import { useRef } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import type { Vm } from "@/api/types";
import { useVmCan } from "@/auth/usePermissions";
import { Button } from "@/components/ui/button";
import { cpuPending } from "@/cpu/cpu";
import { HOTPLUG_ERROR_CODES, serverErrorMessage } from "@/i18n/errors";
import { trackTask } from "@/tasks/tasks";
import { useVmActionHost } from "@/vms/actionHost";
import { failedChanges, pendingFieldLabel, pendingReasonKey } from "@/vms/hotplug";

/**
 * 다음 재시작 때 적용할 하드웨어 변경(핫플러그 Task가 실행 중에 적용하지 못한 것). 실패한 것이 있으면 다시 적용해
 * 볼 수 있다(`actions/hotplug` — 게스트가 드라이버를 올린 뒤 등).
 */
export function PendingChanges({ vm }: { vm: Vm }) {
  const api = useApi();
  const { t } = useTranslation();
  const can = useVmCan(vm);
  const host = useVmActionHost();
  // 확인 대화상자를 닫으면 이 단추로 돌아온다(리뷰 1 웹 #11).
  const powerCycle = useRef<HTMLButtonElement>(null);
  const pending = vm.status.hardware?.pending ?? [];
  if (pending.length === 0) {
    return null;
  }
  const retry = failedChanges(vm).length > 0 && can("vm.config") && vm.status.phase === "running";
  // 보류 `cpu`·`numa`는 Orbivisor의 다시 시작(전원 껐다 켜기)으로만 적용된다(게스트 안 재부팅은 아님, 계획 63·64).
  const cpu = cpuPending(vm);

  async function applyAgain() {
    try {
      const task = await call(
        api.POST("/vms/{key}/actions/{action}", {
          params: { path: { key: vm.id, action: "hotplug" } },
        }),
      );
      trackTask(task, t("tasks.op.vm-hotplug", { target: vm.name }));
    } catch (err) {
      toast.error(
        t("vms.actionFailed", {
          name: vm.name,
          error: serverErrorMessage(t, err, HOTPLUG_ERROR_CODES),
        }),
      );
    }
  }

  return (
    <section className="flex flex-col gap-2">
      <h2 id="vm-pending" className="font-medium">
        {t("vms.pendingTitle")}
      </h2>
      <p className="text-sm text-muted-foreground">{t("vms.pendingNote")}</p>
      <ul aria-labelledby="vm-pending" className="flex flex-col gap-1 text-sm">
        {pending.map((change) => (
          <li key={change.field}>
            <span className="font-medium">{pendingFieldLabel(change.field, t)}</span>
            {": "}
            {t("vms.pendingValue", { running: change.running, wanted: change.wanted })}
            {" — "}
            {t(pendingReasonKey(change.reason))}
            {change.detail && (
              <span className="block text-xs text-muted-foreground">{change.detail}</span>
            )}
          </li>
        ))}
      </ul>
      {cpu && (
        <div className="flex flex-wrap items-center gap-2 rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-sm">
          <span>{t("cpu.pending.required")}</span>
          {can("vm.power") && (
            <Button
              ref={powerCycle}
              variant="outline"
              size="sm"
              onClick={() => host.open({ vm, which: "reboot", returnFocus: powerCycle })}
            >
              {t("cpu.pending.now")}
            </Button>
          )}
        </div>
      )}
      {retry && (
        <div>
          <Button variant="outline" size="sm" onClick={() => void applyAgain()}>
            {t("vms.applyAgain")}
          </Button>
        </div>
      )}
    </section>
  );
}
