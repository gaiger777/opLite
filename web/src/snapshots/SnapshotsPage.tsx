// 보호 › 스냅샷: 모든 VM의 스냅샷을 한 표에서 보고 되돌리고 지우며(`/snapshots`), 예약은 둘째 보기(`?tab=schedules`)에서 여러 VM에
// 함께 둔다. 예약은 VM의 설정(`spec.snapshot_schedule`)이다 — VM 상세의 스냅샷 탭·VM 수정과 같은 것을 보인다.
import { CalendarClock, Camera } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { objectTarget, type Privilege } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { Button } from "@/components/ui/button";
import { usePageViews } from "@/layout/pageViews";
import { NewSnapshot } from "@/snapshots/NewSnapshot";
import { ScheduleForm } from "@/snapshots/ScheduleForm";
import { ScheduleTable } from "@/snapshots/ScheduleTable";
import { SnapshotTable } from "@/snapshots/SnapshotTable";

const TABS = ["snapshots", "schedules"] as const;

export function SnapshotsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const vms = useList("vm");
  const [params] = useSearchParams();
  const tab = TABS.find((id) => id === params.get("tab")) ?? "snapshots";
  usePageViews(
    TABS.map((id) => ({ id, label: t(`snapshotPage.tab.${id}`) })),
    tab,
  );
  const opener = useOpener();
  /** 예약 서랍에 고른 채로 열 VM id(닫혔으면 null) */
  const [scheduling, setScheduling] = useState<string[] | null>(null);
  const may = (privilege: Privilege) => (vm: Vm) =>
    !vm.spec.template && perms.has(privilege, objectTarget("vm", vm));
  const snapable = (vms.data ?? []).filter(may("vm.snapshot"));
  const schedulable = (vms.data ?? []).filter(may("vm.config"));
  const schedule = (ids: string[], el: HTMLElement) => opener.from(el, () => setScheduling(ids));
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="snapshots-title"
        nav="/snapshots"
        intro={t("snapshotPage.intro")}
        actions={
          <>
            {perms.anywhere("vm.config") && (
              <Button
                variant="outline"
                disabled={!vms.isSuccess}
                onClick={(e) => schedule([], e.currentTarget)}
              >
                <CalendarClock />
                {t("snapshotPage.schedule.add")}
              </Button>
            )}
            {perms.anywhere("vm.snapshot") && (
              <NewSnapshot vms={snapable} disabled={!vms.isSuccess}>
                <Camera />
                {t("snapshots.create")}
              </NewSnapshot>
            )}
          </>
        }
      />
      {tab === "snapshots" ? (
        <SnapshotTable />
      ) : (
        <ScheduleTable editable={new Set(schedulable.map((vm) => vm.id))} onEdit={schedule} />
      )}
      {scheduling && (
        <ScheduleForm
          vms={schedulable}
          picked={scheduling}
          returnFocus={opener.ref}
          onClose={() => setScheduling(null)}
        />
      )}
    </div>
  );
}
