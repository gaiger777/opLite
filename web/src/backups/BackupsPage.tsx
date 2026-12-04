import { Archive } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { newestFirst } from "@/backups/backups";
import { BackupTable } from "@/backups/BackupTable";
import { RansomwareHelpMenu } from "@/backups/RansomwareHelp";
import { CreateBackupDialog } from "@/backups/VmBackups";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { Button } from "@/components/ui/button";

/**
 * 모든 백업. VM을 지운 백업도 보인다. 주 동작은 "지금 백업"(VM을 고르고 지금 백업 — 계획 85-7, 전에는 VM 상세의 백업 탭에서만),
 * "랜섬웨어 대비"는 머리의 ⋯ 메뉴.
 */
export function BackupsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const backups = useList("backup");
  const vms = useList("vm");
  const pools = useList("storage-pool");
  const [creating, setCreating] = useState(false);
  const opener = useOpener();
  const can = perms.anywhere("backup.create");
  // 풀·VM 목록을 읽어야 백업할 곳과 VM을 고른다.
  const ready = vms.isSuccess && pools.isSuccess && backups.isSuccess;
  const backupNow = can && (
    <Button
      disabled={!ready}
      onClick={(e) => opener.from(e.currentTarget, () => setCreating(true))}
    >
      <Archive />
      {t("backups.create")}
    </Button>
  );
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="backups-title"
        nav="/backups"
        help="backups"
        intro={t("help.backups.intro")}
        actions={
          <>
            <RansomwareHelpMenu />
            {backupNow}
          </>
        }
      />
      <BackupTable
        backups={newestFirst(backups.data ?? [])}
        query={backups}
        labelledBy="backups-title"
        showVm
        url
        emptyState={
          <EmptyState
            title={t("backups.empty")}
            description={t("help.backups.empty")}
            diagram="backupChain"
            help="backups.page"
          />
        }
      />
      {creating && (
        <CreateBackupDialog
          choices={[...(vms.data ?? [])].sort((a, b) => a.name.localeCompare(b.name))}
          taken={(backups.data ?? []).map((b) => b.name)}
          returnFocus={opener.ref}
          onClose={() => setCreating(false)}
        />
      )}
    </div>
  );
}
