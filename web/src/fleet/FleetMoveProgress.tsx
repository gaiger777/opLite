// VM 상세 머리의 "다른 클러스터로 옮기는 중"(계획 90-9 — 설계 §8.13): 상대 클러스터, 단계 줄(예약 → 디스크 복사 → 메모리 →
// 확정 → 정리 — 꺼서 옮기기는 메모리 없음), 디스크 복사 바이트, `in_doubt`면 빨간 글과 옮기기 목록(풀기)으로 가는 링크. 받는
// 쪽(`incoming`)은 "A에서 오는 중". VM 상세 머리가 그때만 늦게 받는다.
import { cn } from "cn";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useTaskIndex } from "@/api/taskIndex";
import type { Vm } from "@/api/types";
import { MOVE_STAGES, type MoveMode, stageIndex, stageOf } from "@/fleet/model";
import { useCanOpen } from "@/layout/useCanOpen";
import { describeProgress } from "@/tasks/tasks";

export function FleetMoveStatus({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const canOpen = useCanOpen();
  const vmTasks = useTaskIndex().get(vm.id) ?? [];
  const move = vm.status.fleet_move;
  const incoming = vm.status.incoming;
  if (!move) {
    return incoming ? (
      <span>
        {t("fleet.progress.incoming", {
          cluster: incoming.from.cluster,
          state: t(`fleet.moves.state.${incoming.state}`),
        })}
      </span>
    ) : null;
  }
  const task = vmTasks.find((x) => x.id === move.task);
  const mode: MoveMode =
    task?.spec.op.kind === "vm-fleet-move" || (!task && vm.status.phase !== "migrating")
      ? "cold"
      : "live";
  if (move.state === "in-doubt") {
    return (
      <span className="inline-flex flex-wrap items-center gap-x-2">
        <span className="font-medium text-destructive">
          {t("fleet.progress.inDoubt", { cluster: move.cluster })}
        </span>
        {canOpen("/fleet/moves") ? (
          <Link to="/fleet/moves" className="underline underline-offset-4">
            {t("fleet.progress.resolve")}
          </Link>
        ) : (
          <span>{t("fleet.progress.askAdmin")}</span>
        )}
      </span>
    );
  }
  const stage = stageOf(move.state, task?.status.progress?.stage);
  const at = stageIndex(mode, stage);
  const bytes = task && stage === "copying-disks" ? describeProgress(task, t) : null;
  return (
    <span className="inline-flex flex-col gap-1">
      <span>{t("fleet.progress.moving", { cluster: move.cluster })}</span>
      <span
        role="list"
        aria-label={t("fleet.progress.stages")}
        className="inline-flex flex-wrap items-center gap-x-1 gap-y-0.5 text-xs"
      >
        {MOVE_STAGES[mode].map((s, i) => (
          <span
            key={s}
            role="listitem"
            aria-current={i === at ? "step" : undefined}
            className={cn(
              "inline-flex items-center gap-1",
              i === at && "font-medium text-foreground",
            )}
          >
            {i > 0 && <span aria-hidden>›</span>}
            <span>
              {i < at && <span aria-hidden>✓ </span>}
              {t(`fleet.stage.${s}`)}
            </span>
          </span>
        ))}
      </span>
      {bytes && <span className="text-xs">{bytes}</span>}
    </span>
  );
}
