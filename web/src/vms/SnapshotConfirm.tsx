import type { RefObject } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import type { Snapshot, Vm } from "@/api/types";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { trackTask } from "@/tasks/tasks";

/** 스냅샷 복원·삭제의 확인(VM의 스냅샷 탭과 스냅샷 메뉴가 함께 쓴다) */
export function SnapshotConfirm({
  vm,
  snapshot,
  action,
  open,
  onOpenChange,
  returnFocus,
}: {
  vm: Vm;
  snapshot: Snapshot;
  action: "revert" | "delete";
  open: boolean;
  onOpenChange(open: boolean): void;
  returnFocus: RefObject<HTMLElement | null>;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const { name } = snapshot.spec;
  const params = { path: { key: vm.id, name: snapshot.id } };
  const revert = action === "revert";
  return (
    <ConfirmDialog
      open={open}
      onOpenChange={onOpenChange}
      returnFocus={returnFocus}
      title={
        revert
          ? t("snapshots.revertTitle", { vm: vm.name, name })
          : t("snapshots.deleteTitle", { name })
      }
      description={
        revert
          ? t(
              snapshot.spec.memory
                ? "snapshots.revertDescriptionMemory"
                : "snapshots.revertDescription",
              { vm: vm.name },
            )
          : t("snapshots.deleteDescription")
      }
      confirmLabel={t(revert ? "snapshots.revert" : "common.delete")}
      onConfirm={async () => {
        const task = await call(
          revert
            ? api.POST("/vms/{key}/snapshots/{name}/revert", { params })
            : api.DELETE("/vms/{key}/snapshots/{name}", { params }),
        );
        trackTask(task, t(`snapshots.op.${action}`, { vm: vm.name, name }));
      }}
    />
  );
}
