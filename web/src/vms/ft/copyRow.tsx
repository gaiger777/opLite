// 무중단 이중화의 Secondary 줄(VM 목록, 노드의 VM 탭). VM은 하나지만 Secondary도 자기 노드의 자원을 쓰므로 따로 보인다.
import type { TFunction } from "i18next";

import type { Vm } from "@/api/types";
import { StatusChip } from "@/components/StatusChip";
import { formatMib } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";
import { ftCopyMib } from "@/vms/ft/model";
import { vcpus } from "@/vms/vcpus";

/** 칸(열 id → 내용): 상태·vCPU·메모리 */
export function ftCopyCells(t: TFunction, vm: Vm) {
  const seeding = vm.status.ft?.state.kind === "seeding";
  return {
    phase: (
      <StatusChip tone="neutral" hint={seeding && stateHint("ft.seeding")}>
        {t(seeding ? "vms.ftList.syncing" : "vms.ftList.synced")}
      </StatusChip>
    ),
    cpu: vcpus(vm),
    memory: <span title={t("vms.ftList.memory")}>{formatMib(ftCopyMib(vm))}</span>,
  };
}
