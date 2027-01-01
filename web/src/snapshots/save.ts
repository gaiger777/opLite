import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import type { Vm } from "@/api/types";
import { errorMessage } from "@/i18n/errors";
import type { SnapshotSchedule } from "@/snapshots/schedule";
import { BULK_LIMIT, runLimited } from "@/vms/bulk";

/** 몇 VM에는 저장하지 못했다. `failed`는 그 VM들이다. */
export class SaveError extends Error {
  failed: Vm[];
  constructor(message: string, failed: Vm[]) {
    super(message);
    this.failed = failed;
  }
}

/** 여러 VM의 예약을 `schedule`로 바꾼다(null이면 없앤다). 못 한 VM이 있으면 그 이름과 까닭으로 던진다. */
export function useSaveSchedule() {
  const api = useApi();
  const { t } = useTranslation();
  return async (vms: readonly Vm[], schedule: SnapshotSchedule | null) => {
    const results = await runLimited(vms, BULK_LIMIT, (vm) =>
      call(
        api.PUT("/vms/{key}", {
          params: { path: { key: vm.id }, header: { "If-Match": vm.revision } },
          body: { labels: vm.labels, spec: { ...vm.spec, snapshot_schedule: schedule } },
        }),
      ),
    );
    const failed = vms.flatMap((vm, i) => {
      const result = results[i]!;
      return result.status === "rejected" ? [{ vm, reason: errorMessage(t, result.reason) }] : [];
    });
    if (failed.length > 0) {
      throw new SaveError(
        t("snapshotPage.schedule.saveFailed", {
          ok: vms.length - failed.length,
          failed: failed.map(({ vm, reason }) => `${vm.name}: ${reason}`).join("; "),
        }),
        failed.map(({ vm }) => vm),
      );
    }
  };
}
