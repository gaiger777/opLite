import { Lock, LockOpen, ShieldAlert, ShieldCheck } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { Backup } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import {
  DismissDialog,
  LockDialog,
  nowSecs,
  SuspicionSignals,
  suspicionText,
  useLockText,
} from "@/backups/BackupGuard";
import { activeLock } from "@/backups/locks";
import { backupTarget } from "@/backupStores/stores";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { formatTime } from "@/lib/format";

/** 이름과 값 한 줄(`dl` 안) */
function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[8rem_1fr] gap-2 text-sm">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0 break-words">{children}</dd>
    </div>
  );
}

/**
 * 백업 상세 서랍(계획 78 §6): 요약, 잠금 칸(언제까지·왜, 늘리기 — 루트 `backup.lock`), 의심 칸(바뀐 비율·압축률 막대와
 * 평소 값, 까닭, 오탐으로 표시 — 같은 권한, 표시한 뒤에는 누가·언제). 백업 표의 이름을 누르면 열린다.
 */
export function BackupSheet({ backup, onClose }: { backup: Backup; onClose(): void }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const lockText = useLockText();
  const [locking, setLocking] = useState(false);
  const [dismissing, setDismissing] = useState(false);
  const canLock = perms.has("backup.lock");
  const now = nowSecs();
  const lock = activeLock(backup, now);
  const ended = !lock && backup.status.lock ? backup.status.lock : undefined;
  const ready = backup.status.phase === "ready";
  const suspicion = backup.status.suspicion;
  const target = backupTarget(backup);
  const time = (s: number) => formatTime(new Date(s * 1000), i18n.language);

  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent className="w-full overflow-y-auto sm:max-w-xl">
        <SheetTitle className="px-4 pt-4 text-lg">
          {t("backups.sheet.title", { name: backup.name })}
        </SheetTitle>
        <SheetDescription className="px-4 text-sm text-muted-foreground">
          {t("backups.sheet.description")}
        </SheetDescription>
        <div className="flex flex-col gap-6 px-4 pb-4">
          <dl className="flex flex-col gap-2">
            <Row label={t("backups.vm")}>{backup.spec.vm_name}</Row>
            <Row label={t("backups.target")}>
              {target.name}{" "}
              <span className="text-xs text-muted-foreground">
                {t(target.kind === "store" ? "backups.storeTarget" : "backups.sheet.poolTarget")}
              </span>
            </Row>
            <Row label={t("common.state")}>{t(`backups.phase.${backup.status.phase}`)}</Row>
            <Row label={t("backups.created")}>
              {backup.status.created_at != null ? time(backup.status.created_at) : "—"}
            </Row>
          </dl>

          <section className="flex flex-col gap-2" aria-labelledby="backup-lock">
            <h3 id="backup-lock" className="flex items-center gap-1.5 font-medium">
              {lock ? (
                <Lock aria-hidden className="size-4 text-info-fg" />
              ) : (
                <LockOpen aria-hidden className="size-4 text-muted-foreground" />
              )}
              {t("backups.lock.section")}
            </h3>
            {lock ? (
              <>
                <p className="text-sm">{lockText(backup, lock)}</p>
                <p className="text-xs text-muted-foreground">{t("backups.lock.meaning")}</p>
              </>
            ) : (
              <p className="text-sm text-muted-foreground">
                {ended
                  ? t("backups.lock.ended", { at: time(ended.until) })
                  : t("backups.lock.none")}
              </p>
            )}
            {canLock && ready && (
              <div>
                <Button variant="outline" size="sm" onClick={() => setLocking(true)}>
                  <Lock />
                  {t(lock ? "backups.lock.extend" : "backups.lock.lock")}
                </Button>
              </div>
            )}
            {canLock && !ready && (
              <p className="text-xs text-muted-foreground">{t("backups.lock.notReady")}</p>
            )}
          </section>

          {suspicion && (
            <section className="flex flex-col gap-3" aria-labelledby="backup-suspicion">
              <h3 id="backup-suspicion" className="flex items-center gap-2 font-medium">
                {t("backups.suspicion.section")}
                {suspicion.dismissed_at === undefined ? (
                  <StatusChip tone="danger" icon={ShieldAlert}>
                    {t("backups.suspicion.badge")}
                  </StatusChip>
                ) : (
                  <StatusChip tone="neutral" icon={ShieldCheck}>
                    {t("backups.suspicion.dismissedBadge")}
                  </StatusChip>
                )}
              </h3>
              <p className="text-sm">{suspicionText(t, suspicion)}</p>
              <SuspicionSignals suspicion={suspicion} />
              <p className="text-xs text-muted-foreground">
                {t("backups.suspicion.what", { at: time(suspicion.at) })}
              </p>
              {suspicion.dismissed_at !== undefined ? (
                <p className="text-sm text-muted-foreground">
                  {t("backups.suspicion.dismissedBy", {
                    user: suspicion.dismissed_by ?? "—",
                    at: time(suspicion.dismissed_at),
                  })}
                </p>
              ) : (
                canLock && (
                  <div>
                    <Button variant="outline" size="sm" onClick={() => setDismissing(true)}>
                      <ShieldCheck />
                      {t("backups.suspicion.dismiss")}
                    </Button>
                  </div>
                )
              )}
            </section>
          )}
        </div>
        {locking && <LockDialog backup={backup} open onOpenChange={setLocking} />}
        {dismissing && <DismissDialog backup={backup} open onOpenChange={setDismissing} />}
      </SheetContent>
    </Sheet>
  );
}
