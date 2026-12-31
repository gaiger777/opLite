// 버킷 삭제 확인(계획 195). 비어 있지 않으면 객체까지 삭제할지 고르게 한다. 객체 잠금이 켜진 버킷은 비어 있을 때만 삭제할 수 있다.
import { useQueryClient } from "@tanstack/react-query";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { type Bucket, BUCKETS_KEY } from "@/buckets/buckets";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { formatBytes } from "@/lib/format";
import { trackTask } from "@/tasks/tasks";

export function DeleteBucketDialog({
  bucket,
  returnFocus,
  onClose,
  onStarted,
}: {
  bucket: Bucket | null;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
  onStarted?(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [purge, setPurge] = useState(false);
  const close = () => {
    setPurge(false);
    onClose();
  };
  const objects = bucket?.status.objects ?? 0;
  const keys = bucket?.spec.keys?.length ?? 0;
  const locked = bucket?.spec.lock_days !== undefined;
  // 생성하지 못한 버킷은 이미 있던 객체를 지우지 않는다(서버도 `purge`를 따르지 않는다).
  const made = !!bucket?.status.ready || !!bucket?.status.deleting;
  return (
    <ConfirmDialog
      open={bucket !== null}
      onOpenChange={(o) => !o && close()}
      returnFocus={returnFocus}
      title={t("buckets.deleteTitle", { name: bucket?.name })}
      description={t(
        !made ? "buckets.deleteUnready" : locked ? "buckets.deleteLocked" : "buckets.deleteHint",
      )}
      confirmLabel={t("common.delete")}
      typeToConfirm={bucket?.name}
      impact={[
        ...(objects > 0
          ? [
              t("buckets.deleteObjects", {
                count: objects,
                size: formatBytes(bucket?.status.used_bytes ?? 0),
              }),
            ]
          : []),
        ...(keys > 0 ? [t("buckets.deleteKeys", { count: keys })] : []),
      ]}
      onConfirm={async () => {
        const b = bucket!;
        const task = await call(
          api.DELETE("/buckets/{key}", {
            params: {
              path: { key: b.id },
              query: { purge },
            },
          }),
        );
        trackTask(task, t("tasks.op.bucket-delete", { target: b.name }));
        await queryClient.invalidateQueries({ queryKey: BUCKETS_KEY });
        onStarted?.();
      }}
    >
      {made && !locked && (
        <label className="flex items-start gap-2 text-sm">
          <input
            type="checkbox"
            className="mt-0.5"
            checked={purge}
            onChange={(e) => setPurge(e.target.checked)}
          />
          <span className="flex flex-col">
            {t("buckets.purge")}
            <span className="text-xs text-muted-foreground">{t("buckets.purgeHint")}</span>
          </span>
        </label>
      )}
    </ConfirmDialog>
  );
}
