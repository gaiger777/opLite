import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { CLUSTER_KEY, useCluster } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { formatStamp } from "@/lib/format";

/**
 * 복구 보류 띠(계획 143-3): 상태 백업에서 되살린 클러스터는 관리자가 확인하기 전까지 HA·자동 시작·배치·예약 작업을 하지
 * 않는다. 본문 위에 늘 보이고, 관리자에게는 확인 단추를 둔다. 확인 대화상자는 복구한 백업과(새 하드웨어로 맡은 노드가 있으면)
 * 그 노드의 펜싱·PDU 설정을 확인하라는 줄, 백업 뒤 옮겨 다른 노드에서 도는 VM 수(확인하면 그 노드에 배정)를 보인다.
 */
export function RestoreHoldBanner() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const client = useApi();
  const queries = useQueryClient();
  const [open, setOpen] = useState(false);
  const cluster = useCluster(perms.has("cluster.read"));
  const hold = cluster.data?.restore_hold;
  if (!hold) {
    return null;
  }
  const lines = [
    t("restoreHold.file", {
      file: hold.file,
      time: formatStamp(new Date(hold.created_at * 1000)),
    }),
  ];
  if (hold.as_node) {
    lines.push(t("restoreHold.asNode", { node: hold.as_node }));
  }
  // 백업 뒤 옮겨 다른 노드에서 도는 VM(노드가 적음): 확인하면 그 노드에 배정된다.
  const moved = Object.keys(hold.running_on ?? {}).length;
  if (moved > 0) {
    lines.push(t("restoreHold.runningOn", { count: moved }));
  }
  return (
    <div
      data-restore-hold
      className="flex items-center justify-between gap-3 rounded-md bg-warning-soft px-3 py-2 text-sm text-warning-fg"
    >
      <span className="break-keep">{t("restoreHold.banner")}</span>
      {perms.has("cluster.admin") && (
        <button
          type="button"
          onClick={() => setOpen(true)}
          className="shrink-0 rounded px-2 py-1 font-medium whitespace-nowrap hover:bg-warning-fg/10"
        >
          {t("restoreHold.confirm")}
        </button>
      )}
      <ConfirmDialog
        open={open}
        onOpenChange={setOpen}
        title={t("restoreHold.title")}
        description={t("restoreHold.description")}
        confirmLabel={t("restoreHold.confirm")}
        impact={lines}
        onConfirm={async () => {
          await call(client.POST("/cluster/restore-confirm"));
          await queries.invalidateQueries({ queryKey: CLUSTER_KEY });
        }}
      />
    </div>
  );
}
