import { useTranslation } from "react-i18next";

import { type Bucket, type BucketState, bucketState } from "@/buckets/buckets";
import { StatusChip } from "@/components/StatusChip";
import { stateHint } from "@/stateHints/stateHint";

const TONE = {
  ready: "success",
  creating: "info",
  deleting: "info",
  createFailed: "danger",
  deleteFailed: "danger",
  applyFailed: "danger",
} as const satisfies Record<BucketState, string>;

/** 버킷의 상태 칩. 실패했으면 까닭을 곁에 보인다. */
export function BucketStateChip({ bucket }: { bucket: Bucket }) {
  const { t } = useTranslation();
  const state = bucketState(bucket);
  const failed = state === "createFailed" || state === "deleteFailed" || state === "applyFailed";
  return (
    <div className="flex max-w-72 flex-col items-start gap-1 whitespace-normal">
      <StatusChip tone={TONE[state]} hint={failed && stateHint(`bucket.${state}`)}>
        {t(`buckets.state.${state}`)}
      </StatusChip>
      {failed && <span className="text-xs text-muted-foreground">{bucket.status.error}</span>}
    </div>
  );
}
