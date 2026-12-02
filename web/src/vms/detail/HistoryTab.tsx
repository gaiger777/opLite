import { useMemo } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { Pager, usePage } from "@/components/Pager";
import { Button } from "@/components/ui/button";
import { useConfigMenu } from "@/declarative/ConfigMenu";
import { newestFirst, TASK_PAGE_SIZE, TaskTable } from "@/tasks/TasksPage";

/**
 * VM 상세 "기록" 탭(틀 T5): 이 VM의 작업(새것부터)과, 설정이 언제 어떻게 바뀌었는지 보는 "변경 기록" 서랍(케밥의 것과 같다).
 */
export function HistoryTab({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const tasks = useList("task");
  const config = useConfigMenu({ kind: "vm", id: vm.id, name: vm.name });
  const mine = useMemo(
    () => newestFirst((tasks.data ?? []).filter((task) => task.spec.target === vm.id)),
    [tasks.data, vm.id],
  );
  const pager = usePage(mine, TASK_PAGE_SIZE);
  return (
    <div className="flex flex-col gap-2 pt-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="vm-tasks" className="text-[15px] font-semibold">
          {t("vms.history.tasks")}
        </h2>
        <Button variant="outline" size="sm" onClick={() => config.open("history")}>
          {t("vms.history.config")}
        </Button>
      </div>
      <TaskTable tasks={pager.pageItems} labelledBy="vm-tasks" />
      <Pager {...pager} pageSize={TASK_PAGE_SIZE} total={mine.length} />
      {config.host}
    </div>
  );
}
