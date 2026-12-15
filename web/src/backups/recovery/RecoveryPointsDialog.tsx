import { type RefObject, useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import type { Backup, Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { RestoreDialog } from "@/backups/BackupTable";
import { isSuspicious, lastCleanBackup } from "@/backups/locks";
import { CheckDialog } from "@/backups/recovery/CheckDialog";
import {
  beforeSecs,
  candidates,
  type Cutoff,
  cutoffIndex,
  type RecoveryPoint,
  useRecoveryPoints,
  VERDICT_TONE,
} from "@/backups/recovery/points";
import { focusBack } from "@/components/focusBack";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { StatusChip } from "@/components/StatusChip";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { formatTime } from "@/lib/format";

type Action =
  { kind: "restore"; backup: Backup } | { kind: "check"; backups: Backup[]; keep: boolean };

/**
 * 깨끗한 복구 지점 찾기(계획 108 §7): VM 고르기(VM 상세에서 열면 그 VM으로 고정 — 지운 VM도 백업에 남은 이름으로 고른다),
 * "공격 시각 이전만", 지점 목록(새것부터 — 판정 배지·신뢰도·까닭, 자르기 자리에 "여기부터 위는 의심 뒤" 띠, 권하는 지점에 "권함"),
 * 줄마다 "복원"(기존 복원 대화상자)·"격리 복원"·"부팅 검증", 머리에 "후보 차례로 검증(N)". 동작을 고르면 이 대화상자 대신 그
 * 대화상자를 연다.
 */
export function RecoveryPointsDialog({
  vm,
  returnFocus,
  onClose,
}: {
  /** 고정할 VM(VM 상세의 백업 탭) */
  vm?: Vm;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const backups = useList("backup");
  const vms = useList("vm");
  const [chosen, setChosen] = useState(vm?.id ?? "");
  const [before, setBefore] = useState("");
  const [action, setAction] = useState<Action | null>(null);
  const points = useRecoveryPoints(chosen || undefined, beforeSecs(before));
  const id = useId();
  const all = backups.data ?? [];
  const byId = new Map(all.map((b) => [b.id, b]));
  // 복원은 원래 VM의 backup.restore와 새 VM의 vm.create, 시험은 backup.restore(+ 풀 storage.allocate — 서버가 본다)
  const canCheck = perms.anywhere("backup.restore");
  const canRestore = canCheck && perms.anywhere("vm.create");
  const time = (secs: number) => formatTime(new Date(secs * 1000), i18n.language);

  if (action?.kind === "restore") {
    const b = action.backup;
    return (
      <RestoreDialog
        backup={b}
        clean={isSuspicious(b) ? lastCleanBackup(b, all) : undefined}
        onSwitch={(clean) => setAction({ kind: "restore", backup: clean })}
        returnFocus={returnFocus}
        onClose={onClose}
      />
    );
  }
  if (action?.kind === "check") {
    return (
      <CheckDialog
        backups={action.backups}
        keep={action.keep}
        returnFocus={returnFocus}
        onClose={onClose}
      />
    );
  }

  // 고를 VM: 백업이 있는 VM(지금 이름, 지웠으면 백업에 남은 이름)
  const names = new Map((vms.data ?? []).map((v) => [v.id, v.name]));
  const choices = [
    ...new Map(all.map((b) => [b.spec.vm, names.get(b.spec.vm) ?? b.spec.vm_name])).entries(),
  ].sort((a, b) => a[1].localeCompare(b[1]));
  const list = points.data?.points ?? [];
  const band = cutoffIndex(list, points.data?.cutoff);
  const picks = candidates(list)
    .map((p) => byId.get(p.backup))
    .filter((b): b is Backup => b !== undefined);

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent size="xl" onCloseAutoFocus={(e) => focusBack(e, returnFocus)}>
        <DialogHeader>
          <DialogTitle>{t("recoveryChecks.points.title")}</DialogTitle>
          <DialogDescription>{t("recoveryChecks.points.description")}</DialogDescription>
        </DialogHeader>
        <div className="grid min-w-0 grid-cols-1 gap-4 sm:grid-cols-2">
          {vm ? (
            <p className="text-sm">
              <span className="text-muted-foreground">{t("recoveryChecks.points.vm")}: </span>
              {vm.name}
            </p>
          ) : (
            <Field id={`${id}-vm`} label={t("recoveryChecks.points.vm")}>
              {(a11y) => (
                <NativeSelect
                  id={`${id}-vm`}
                  className="w-full"
                  value={chosen}
                  onChange={(e) => setChosen(e.target.value)}
                  {...a11y}
                >
                  <NativeSelectOption value="">
                    {t("recoveryChecks.points.chooseVm")}
                  </NativeSelectOption>
                  {choices.map(([vmId, name]) => (
                    <NativeSelectOption key={vmId} value={vmId}>
                      {name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          )}
          <Field
            id={`${id}-before`}
            label={t("recoveryChecks.points.before")}
            help={t("recoveryChecks.points.beforeHint")}
          >
            {(a11y) => (
              <Input
                id={`${id}-before`}
                type="datetime-local"
                value={before}
                onChange={(e) => setBefore(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
        </div>
        {chosen && (
          <div className="flex min-h-0 flex-col gap-2">
            {canCheck && picks.length > 0 && (
              <div>
                <Button
                  size="sm"
                  onClick={() => setAction({ kind: "check", backups: picks, keep: false })}
                >
                  {t("recoveryChecks.points.checkCandidates", { count: picks.length })}
                </Button>
              </div>
            )}
            {!points.data ? (
              <ListPending error={points.error} />
            ) : list.length === 0 ? (
              <p className="text-sm text-muted-foreground">{t("recoveryChecks.points.empty")}</p>
            ) : (
              <>
                {!points.data.recommended && (
                  <p className="text-sm text-warning-fg">
                    {t("recoveryChecks.points.noRecommended")}
                  </p>
                )}
                <div className="max-h-[50vh] overflow-auto">
                  <table className="w-full text-sm" aria-label={t("recoveryChecks.points.list")}>
                    <thead className="text-left text-muted-foreground">
                      <tr>
                        <th className="py-1 pr-2 font-medium">
                          {t("recoveryChecks.points.backup")}
                        </th>
                        <th className="py-1 pr-2 font-medium">{t("backups.created")}</th>
                        <th className="py-1 pr-2 font-medium">
                          {t("recoveryChecks.points.verdictColumn")}
                        </th>
                        <th className="py-1 pr-2 font-medium">
                          {t("recoveryChecks.points.confidenceColumn")}
                        </th>
                        <th className="py-1 pr-2 font-medium">
                          {t("recoveryChecks.points.reason")}
                        </th>
                        <th className="py-1 font-medium">
                          <span className="sr-only">{t("vms.actions")}</span>
                        </th>
                      </tr>
                    </thead>
                    <tbody>
                      {list.map((point, i) => (
                        <PointRows
                          key={point.backup}
                          point={point}
                          band={i === band ? points.data.cutoff : undefined}
                          recommended={point.backup === points.data.recommended}
                          backup={byId.get(point.backup)}
                          time={time}
                          canRestore={canRestore}
                          canCheck={canCheck}
                          onAction={setAction}
                        />
                      ))}
                      {band === list.length && (
                        <CutoffRow cutoff={points.data.cutoff!} time={time} />
                      )}
                    </tbody>
                  </table>
                </div>
              </>
            )}
          </div>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t("common.done")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** "여기부터 위는 의심 뒤" 띠(자르기 시각보다 먼저 만든 첫 지점 앞) */
function CutoffRow({ cutoff, time }: { cutoff: Cutoff; time(secs: number): string }) {
  const { t } = useTranslation();
  const reason =
    cutoff.reason.kind === "suspicion"
      ? t("recoveryChecks.points.cutoffSuspicion", {
          name: cutoff.reason.name,
          at: time(cutoff.at),
        })
      : t("recoveryChecks.points.cutoffBefore", { at: time(cutoff.at) });
  return (
    <tr data-cutoff="">
      <td
        colSpan={6}
        className="border-y border-warning/60 bg-warning-soft px-2 py-1 text-xs font-medium text-warning-fg"
      >
        {t("recoveryChecks.points.cutoff", { reason })}
      </td>
    </tr>
  );
}

/** 지점 한 줄(그 앞에 띠가 오면 띠도) */
function PointRows({
  point,
  band,
  recommended,
  backup,
  time,
  canRestore,
  canCheck,
  onAction,
}: {
  point: RecoveryPoint;
  band?: Cutoff;
  recommended: boolean;
  /** 이 화면이 아는 백업(목록을 아직 받지 않았으면 없음 — 동작을 막는다) */
  backup?: Backup;
  time(secs: number): string;
  canRestore: boolean;
  canCheck: boolean;
  onAction(action: Action): void;
}) {
  const { t } = useTranslation();
  return (
    <>
      {band && <CutoffRow cutoff={band} time={time} />}
      <tr className="border-b align-top last:border-b-0">
        <td className="py-1.5 pr-2 font-medium">
          {point.name}
          {recommended && (
            <Badge className="ml-2" data-recommended="">
              {t("recoveryChecks.points.recommended")}
            </Badge>
          )}
          {point.target !== "" && (
            <span className="block text-xs font-normal text-muted-foreground">{point.target}</span>
          )}
        </td>
        <td className="py-1.5 pr-2 whitespace-nowrap">{time(point.created_at)}</td>
        <td className="py-1.5 pr-2">
          <StatusChip tone={VERDICT_TONE[point.verdict]}>
            {t(`recoveryChecks.verdict.${point.verdict}`)}
          </StatusChip>
        </td>
        <td className="py-1.5 pr-2">{t(`recoveryChecks.confidence.${point.confidence}`)}</td>
        <td className="max-w-64 py-1.5 pr-2 text-xs break-words text-muted-foreground">
          {point.reason}
        </td>
        <td className="py-1.5">
          <div className="flex flex-wrap justify-end gap-1">
            {canRestore && (
              <Button
                variant="outline"
                size="sm"
                aria-label={t("backups.restoreNamed", { name: point.name })}
                disabled={!backup}
                onClick={() => backup && onAction({ kind: "restore", backup })}
              >
                {t("backups.restore")}
              </Button>
            )}
            {canCheck && (
              <>
                <Button
                  variant="outline"
                  size="sm"
                  aria-label={t("recoveryChecks.points.isolatedNamed", { name: point.name })}
                  disabled={!backup}
                  onClick={() =>
                    backup && onAction({ kind: "check", backups: [backup], keep: true })
                  }
                >
                  {t("recoveryChecks.points.isolated")}
                </Button>
                <Button
                  variant="outline"
                  size="sm"
                  aria-label={t("recoveryChecks.points.bootCheckNamed", { name: point.name })}
                  disabled={!backup}
                  onClick={() =>
                    backup && onAction({ kind: "check", backups: [backup], keep: false })
                  }
                >
                  {t("recoveryChecks.points.bootCheck")}
                </Button>
              </>
            )}
          </div>
        </td>
      </tr>
    </>
  );
}
