import { SearchCheck } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { newestFirst } from "@/backups/backups";
import { BackupNowButton } from "@/backups/BackupNowButton";
import { BackupTable } from "@/backups/BackupTable";
import { RansomwareHelpMenu } from "@/backups/RansomwareHelp";
import { RecoveryChecksTab } from "@/backups/recovery/RecoveryChecksTab";
import { RecoveryPointsDialog } from "@/backups/recovery/RecoveryPointsDialog";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";

const TABS = ["backups", "checks"] as const;
/** 백업 표가 주소에 두는 키(`useTableState`) — 탭을 바꾸면 지운다 */
const TABLE_KEYS = ["q", "sort", "guard"];

/**
 * 모든 백업. VM을 지운 백업도 보인다. 주 동작은 "지금 백업"(VM을 고르고 지금 백업 — 계획 85-7, 전에는 VM 상세의 백업 탭에서만),
 * "랜섬웨어 대비"는 머리의 ⋯ 메뉴. 계획 108: 머리의 "복구 지점 찾기"와 탭 "복구 시험"(`?tab=checks`, 루트 `system.read`).
 */
export function BackupsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const backups = useList("backup");
  const vms = useList("vm");
  const pools = useList("storage-pool");
  const can = perms.anywhere("backup.create");
  // 풀·VM 목록을 읽어야 백업할 곳과 VM을 고른다.
  const ready = vms.isSuccess && pools.isSuccess && backups.isSuccess;
  const [params, setParams] = useSearchParams();
  const tabs = TABS.filter((id) => id !== "checks" || perms.reads("recovery-check"));
  const tab = tabs.find((id) => id === params.get("tab")) ?? "backups";
  const [finding, setFinding] = useState(false);
  const finder = useRef<HTMLButtonElement>(null);
  const backupNow = can && (
    <BackupNowButton
      variant="default"
      disabled={!ready}
      choices={[...(vms.data ?? [])].sort((a, b) => a.name.localeCompare(b.name))}
    />
  );
  const table = (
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
            <Button
              ref={finder}
              variant="outline"
              disabled={!backups.isSuccess}
              onClick={() => setFinding(true)}
            >
              <SearchCheck />
              {t("recoveryChecks.find")}
            </Button>
            {backupNow}
          </>
        }
      />
      {finding && <RecoveryPointsDialog returnFocus={finder} onClose={() => setFinding(false)} />}
      {tabs.length > 1 ? (
        <Tabs
          value={tab}
          onValueChange={(value) =>
            setParams(
              (p) => {
                p.set("tab", value);
                for (const key of TABLE_KEYS) {
                  p.delete(key);
                }
                return p;
              },
              { replace: true },
            )
          }
        >
          {/* 주소가 바뀌는 화면 탭 — 다른 화면의 밑줄 탭과 같은 모양 */}
          <TabsList variant="line" className="mb-1">
            {tabs.map((id) => (
              <TabsTrigger key={id} value={id}>
                {t(`recoveryChecks.tab.${id}`)}
              </TabsTrigger>
            ))}
          </TabsList>
          <TabsContent value="backups">{tab === "backups" && table}</TabsContent>
          <TabsContent value="checks">{tab === "checks" && <RecoveryChecksTab />}</TabsContent>
        </Tabs>
      ) : (
        table
      )}
    </div>
  );
}
