import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { browserOffset } from "@/backups/jobs";
import { CreateSheet } from "@/components/CreateSheet";
import { ListPending } from "@/components/ListPending";
import { Section } from "@/components/Section";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { MultiPick } from "@/composer/Choices";
import { snapshotBlocked } from "@/snapshots/blocked";
import { SaveError, useSaveSchedule } from "@/snapshots/save";
import { rowOf, type ScheduleRow, scheduleErrors, specOf } from "@/snapshots/schedule";
import { ScheduleFields } from "@/snapshots/ScheduleFields";

/** 새 예약: 매일 02:00(이 브라우저의 시간대), 7개 보존 */
const NEW: ScheduleRow = { every: "daily", keep: "7", memory: false, at: "02:00" };

/**
 * 예약 스냅샷 서랍: VM을 여럿 골라 같은 예약을 함께 둔다. 고른 VM에 이미 예약이 있으면 바꾼다(하나만 골라 열면 그 예약에서 시작한다).
 * 스냅샷을 만들 수 없는 디스크의 VM은 고르지 못하고 그 수와 이름을 알린다.
 */
export function ScheduleForm({
  vms,
  picked,
  returnFocus,
  onClose,
}: {
  /** 예약을 바꿀 수 있는 VM */
  vms: readonly Vm[];
  /** 고른 채로 열 VM id */
  picked: readonly string[];
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const save = useSaveSchedule();
  const [offset] = useState(browserOffset);
  const [ids, setIds] = useState<string[]>([...picked]);
  const [row, setRow] = useState<ScheduleRow>(() => {
    const only = picked.length > 0 ? vms.find((vm) => vm.id === picked[0]) : undefined;
    return only?.spec.snapshot_schedule ? rowOf(only.spec.snapshot_schedule, offset) : NEW;
  });
  const [attempted, setAttempted] = useState(false);
  const errors = attempted ? scheduleErrors(row) : {};

  const blocked = (vm: Vm) => snapshotBlocked(vm, volumes.data, pools.data);
  const sorted = [...vms].sort((a, b) => a.name.localeCompare(b.name));
  // 예약을 고치러 연 VM은 막혔어도 보인다
  const out = sorted.filter((vm) => blocked(vm) !== null && !picked.includes(vm.id));
  const choices = sorted.filter((vm) => !out.includes(vm));

  async function submit() {
    setAttempted(true);
    if (ids.length === 0 || Object.keys(scheduleErrors(row)).length > 0) {
      return false;
    }
    const chosen = vms.filter((vm) => ids.includes(vm.id));
    try {
      await save(chosen, specOf(row, offset));
    } catch (err) {
      // 된 VM은 빼고 못 한 VM만 남긴다(고쳐서 다시 저장)
      if (err instanceof SaveError) {
        setIds(err.failed.map((vm) => vm.id));
      }
      throw err;
    }
    toast.success(t("snapshotPage.schedule.saved", { count: chosen.length }));
  }

  return (
    <CreateSheet
      title={t("snapshotPage.schedule.title")}
      description={t("snapshotPage.schedule.description")}
      submitLabel={t("common.save")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <Section level={3} title={t("snapshotPage.schedule.vms")}>
        {!volumes.isSuccess && <ListPending error={volumes.error} />}
        {!pools.isSuccess && <ListPending error={pools.error} />}
        <MultiPick
          label={t("snapshotPage.schedule.vms")}
          focus={picked.length === 0}
          items={choices.map((vm) => ({
            id: vm.id,
            label: vm.name,
            detail: vm.spec.snapshot_schedule ? t("snapshotPage.schedule.has") : undefined,
          }))}
          value={ids}
          onChange={setIds}
        />
        {attempted && ids.length === 0 && (
          <p role="alert" className="text-xs text-destructive">
            {t("snapshotPage.schedule.pick")}
          </p>
        )}
        {out.length > 0 && (
          <p className="text-xs text-muted-foreground">
            {t("snapshotPage.schedule.excluded", {
              count: out.length,
              names: out.map((vm) => `${vm.name}(${t(blocked(vm)!)})`).join(", "),
            })}
          </p>
        )}
      </Section>
      <Section level={3} title={t("snapshotPage.schedule.when")}>
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          <ScheduleFields
            row={row}
            errors={errors}
            onChange={(patch) => setRow((prev) => ({ ...prev, ...patch }))}
          />
        </div>
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center gap-2">
            <Checkbox
              id="schedule-memory"
              aria-describedby="schedule-memory-hint"
              checked={row.memory}
              onCheckedChange={(on) => setRow((prev) => ({ ...prev, memory: on === true }))}
            />
            <Label htmlFor="schedule-memory">{t("snapshots.includeMemory")}</Label>
          </div>
          <p id="schedule-memory-hint" className="text-xs text-muted-foreground">
            {t("snapshotPage.schedule.memoryHint")}
          </p>
        </div>
      </Section>
    </CreateSheet>
  );
}
