import { SearchCheck } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { useVmCan } from "@/auth/usePermissions";
import { newestFirst } from "@/backups/backups";
import { BackupNowButton } from "@/backups/BackupNowButton";
import { BackupTable } from "@/backups/BackupTable";
import { RecoveryPointsDialog } from "@/backups/recovery/RecoveryPointsDialog";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { Button } from "@/components/ui/button";
import { isBusy } from "@/vms/actions";

/** VM 상세의 백업 탭: 이 VM의 백업 목록과 지금 백업하기, 이 VM의 복구 지점 찾기(계획 108) */
export function VmBackups({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const can = useVmCan(vm);
  const backups = useList("backup");
  const pools = useList("storage-pool");
  const mine = newestFirst((backups.data ?? []).filter((b) => b.spec.vm === vm.id));
  // 서버는 시작·정지 중인 VM을 백업하지 않는다(vm_busy). 라이브 복원 중에도 받지 않는다(vm_restoring, 계획 68).
  const restoring = !!vm.status.live_restore;
  const busy = isBusy(vm) || restoring;
  const [finding, setFinding] = useState(false);
  const finder = useRef<HTMLButtonElement>(null);

  return (
    <section className="flex flex-col gap-4 pt-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="vm-backups" className="font-medium">
          {t("vms.tab.backups")}
        </h2>
        <div className="flex flex-wrap items-center gap-2 text-sm">
          {mine.length > 0 && (
            <Button ref={finder} variant="outline" size="sm" onClick={() => setFinding(true)}>
              <SearchCheck />
              {t("recoveryChecks.find")}
            </Button>
          )}
          {can("backup.create") && (
            <>
              {/* 풀 목록을 읽어야 백업 풀을 고른다. */}
              {!pools.isSuccess && <ListPending error={pools.error} />}
              {/* 백업이 없으면 [지금 백업] 단추는 빈 화면 가운데 하나만 둔다 */}
              {!backups.isPending && !(backups.isSuccess && mine.length === 0) && (
                <BackupNowButton
                  vm={vm}
                  size="sm"
                  disabled={busy || !pools.isSuccess || !backups.isSuccess}
                />
              )}
            </>
          )}
        </div>
      </div>
      {finding && (
        <RecoveryPointsDialog vm={vm} returnFocus={finder} onClose={() => setFinding(false)} />
      )}
      {can("backup.create") && busy && (
        <p className="text-sm text-muted-foreground">
          {t(restoring ? "liveRestore.blockedBackup" : "backups.busy")}
        </p>
      )}
      <BackupTable
        backups={mine}
        query={backups}
        labelledBy="vm-backups"
        emptyState={
          <EmptyState
            title={t("backups.empty")}
            description={t("help.backups.vmEmpty")}
            diagram="backupChain"
            help="backups.page"
            action={
              can("backup.create") && (
                <BackupNowButton
                  vm={vm}
                  disabled={busy || !pools.isSuccess || !backups.isSuccess}
                />
              )
            }
          />
        }
      />
    </section>
  );
}
