import { History, Lock, LockOpen, Power, ShieldAlert, ShieldCheck } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import type { Backup } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import {
  DismissDialog,
  LockDialog,
  nowSecs,
  SuspicionSignals,
  suspicionText,
  useLockText,
  useZoned,
} from "@/backups/BackupGuard";
import { activeLock, autoSuspect, lastCleanBackup } from "@/backups/locks";
import { BootBadge } from "@/backups/recovery/BootBadge";
import { CheckDialog } from "@/backups/recovery/CheckDialog";
import { checkHref } from "@/backups/recovery/points";
import { backupTarget } from "@/backupStores/stores";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";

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
 * 평소 값, 까닭, 다음 할 일 — 게스트 확인·격리·마지막 깨끗한 백업으로 복원, 오탐으로 표시 — 같은 권한, 표시한 뒤에는
 * 누가·언제). 백업 표의 이름·⋯ 메뉴 "자세히"·`?open=<id>`로 열린다. `backups`는 같은 표의 백업 전부(깨끗한 백업·자동
 * 잠금을 찾는다), `onRestore`는 복원 권한이 있을 때만 준다. 계획 108: "부팅 검증" 칸(마지막 결과와 그 시험, 이 백업 하나로
 * 부팅 검증 — `backup.restore`).
 */
export function BackupSheet({
  backup,
  backups,
  onRestore,
  onClose,
}: {
  backup: Backup;
  backups: readonly Backup[];
  onRestore?(backup: Backup): void;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const lockText = useLockText();
  const [locking, setLocking] = useState(false);
  const [dismissing, setDismissing] = useState(false);
  const [checking, setChecking] = useState(false);
  const canCheck = perms.anywhere("backup.restore");
  const boot = backup.status.boot_check;
  const canLock = perms.has("backup.lock");
  const now = nowSecs();
  const lock = activeLock(backup, now);
  const ended = !lock && backup.status.lock ? backup.status.lock : undefined;
  const ready = backup.status.phase === "ready";
  const suspicion = backup.status.suspicion;
  const target = backupTarget(backup);
  // 서랍의 시각은 모두 이 브라우저의 시간대와 그 이름으로(리뷰 1 웹 작음 1)
  const time = useZoned();
  const suspect = suspicion !== undefined && suspicion.dismissed_at === undefined;
  const clean = suspect ? lastCleanBackup(backup, backups) : undefined;
  // 서버가 이 의심 백업 때문에 실제로 자동 잠근 백업(지금 잠금이 `auto`인 것만 — 잠그지 못했거나 더 긴 정책 잠금이면 없다)
  const autoLocked = suspect
    ? backups.find((b) => {
        const l = activeLock(b, now);
        return l?.source === "auto" && autoSuspect(l.reason) === backup.name;
      })
    : undefined;

  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="lg" className="overflow-y-auto">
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

          <section className="flex flex-col gap-2" aria-labelledby="backup-boot">
            <h3 id="backup-boot" className="flex items-center gap-2 font-medium">
              {t("recoveryChecks.bootSection.title")}
              {boot && <BootBadge backup={backup} />}
            </h3>
            {boot ? (
              <>
                <p className="text-sm">
                  {t("recoveryChecks.bootSection.last", { at: time(boot.at), detail: boot.detail })}
                </p>
                {boot.os && (
                  <p className="text-sm text-muted-foreground">
                    {t("recoveryChecks.bootSection.os", { os: boot.os })}
                  </p>
                )}
                <Link to={checkHref(boot.check)} className="text-sm underline underline-offset-4">
                  {t("recoveryChecks.bootSection.openCheck")}
                </Link>
              </>
            ) : (
              <p className="text-sm text-muted-foreground">
                {t("recoveryChecks.bootSection.never")}
              </p>
            )}
            {canCheck && ready && (
              <div>
                <Button variant="outline" size="sm" onClick={() => setChecking(true)}>
                  <Power />
                  {t("recoveryChecks.bootSection.button")}
                </Button>
              </div>
            )}
          </section>

          {!suspicion && ready && (
            <section className="flex flex-col gap-2" aria-labelledby="backup-suspicion">
              <h3 id="backup-suspicion" className="font-medium">
                {t("backups.suspicion.section")}
              </h3>
              <p className="text-sm text-muted-foreground">
                {t(backup.spec.store ? "backups.suspicion.none" : "backups.suspicion.nonePool")}
              </p>
            </section>
          )}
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
              {suspect && (
                <p className="text-sm">
                  {autoLocked
                    ? t("backups.suspicion.autoLocked", {
                        name: autoLocked.name,
                        date: time(autoLocked.status.lock!.until),
                      })
                    : t("backups.suspicion.notAutoLocked")}
                </p>
              )}
              {suspect && (
                <div className="flex flex-col gap-2 rounded-md border px-3 py-2">
                  <p className="text-sm font-medium" id="backup-next">
                    {t("backups.suspicion.next.title")}
                  </p>
                  <ol
                    aria-labelledby="backup-next"
                    className="flex list-decimal flex-col gap-1.5 pl-5 text-sm"
                  >
                    <li>{t("backups.suspicion.next.check")}</li>
                    <li>{t("backups.suspicion.next.isolate")}</li>
                    <li>
                      {/* li를 flex로 두면 번호가 사라진다 — 안쪽 상자로 */}
                      <div className="flex flex-col items-start gap-1.5">
                        {clean
                          ? t("backups.suspicion.next.restore", { name: clean.name })
                          : t("backups.suspicion.next.noClean")}
                        {clean && onRestore && (
                          <Button variant="outline" size="sm" onClick={() => onRestore(clean)}>
                            <History />
                            {t("backups.suspicion.next.restoreButton", { name: clean.name })}
                          </Button>
                        )}
                      </div>
                    </li>
                    <li>{t("backups.suspicion.next.dismiss")}</li>
                  </ol>
                </div>
              )}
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
        {checking && <CheckDialog backups={[backup]} onClose={() => setChecking(false)} />}
      </SheetContent>
    </Sheet>
  );
}
