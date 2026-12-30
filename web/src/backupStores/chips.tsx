import { useTranslation } from "react-i18next";

import { type BackupStore, gcPurpose } from "@/backupStores/stores";
import { HintText } from "@/components/Hint";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Stamp } from "@/components/Stamp";
import { formatBytes } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";

const PHASE_TONE: Record<BackupStore["status"]["phase"], StatusTone> = {
  initializing: "info",
  ready: "success",
  failed: "danger",
};

/** 저장소 상태 칩과 그 아래 오류 */
export function StorePhase({ store }: { store: BackupStore }) {
  const { t } = useTranslation();
  const { phase, error } = store.status;
  return (
    <span className="flex flex-col items-start gap-0.5">
      <StatusChip
        tone={PHASE_TONE[phase]}
        busy={phase === "initializing"}
        hint={phase !== "ready" && stateHint(`store.${phase}`)}
      >
        {t(`backupStores.phase.${phase}`)}
      </StatusChip>
      {error && (
        <span className="max-w-xs text-xs whitespace-normal break-words text-destructive">
          {error}
        </span>
      )}
    </span>
  );
}

/** 마지막 검증: 확인됨·깨짐(청크 수)·안 함 */
export function LastVerify({ store }: { store: BackupStore }) {
  const { t } = useTranslation();
  const last = store.status.last_verify;
  if (!last) {
    return (
      <HintText
        hint={stateHint(store.spec.verify ? "store.verifyScheduled" : "store.verifyUnscheduled")}
      >
        {t("backupStores.never")}
      </HintText>
    );
  }
  const failed = last.bad > 0 || !!last.error;
  return (
    <span className="flex flex-col items-start gap-0.5">
      <StatusChip
        tone={failed ? "danger" : "success"}
        hint={failed && stateHint("store.verifyFailed")}
      >
        {failed ? t("backupStores.verifyFailed", { count: last.bad }) : t("backupStores.verifyOk")}
      </StatusChip>
      <span className="text-xs text-muted-foreground">{stamp(last.finished_at)}</span>
    </span>
  );
}

/** 마지막 GC·검증 시각: 제품의 한 시각 칸(`Stamp` — 이 브라우저의 시간대, 해까지, 풍선에 긴 날짜) */
function stamp(seconds: number) {
  return <Stamp time={new Date(seconds * 1000)} />;
}

/** 마지막 GC(진행 중이면 단계). 시점 되돌리기도 같은 잠금을 빌려 쓰므로 그때는 "되돌리는 중"이다. */
export function LastGc({ store }: { store: BackupStore }) {
  const { t } = useTranslation();
  const running = store.status.gc;
  if (running) {
    return (
      <StatusChip tone="info" busy>
        {gcPurpose(running) === "recover"
          ? t("backupStores.recovering")
          : t("backupStores.gcRunning", { phase: t(`backupStores.gcPhase.${running.phase}`) })}
      </StatusChip>
    );
  }
  const last = store.status.last_gc;
  if (!last) {
    return <HintText hint={stateHint("store.gcNever")}>{t("backupStores.never")}</HintText>;
  }
  return (
    <span className="flex flex-col items-start gap-0.5">
      <span>{stamp(last.finished_at)}</span>
      {last.error ? (
        <span className="max-w-xs text-xs whitespace-normal break-words text-destructive">
          {last.error}
        </span>
      ) : (
        <span className="text-xs text-muted-foreground">
          {t("backupStores.gcRemoved", {
            count: last.removed_chunks,
            size: formatBytes(last.removed_bytes),
          })}
        </span>
      )}
    </span>
  );
}
