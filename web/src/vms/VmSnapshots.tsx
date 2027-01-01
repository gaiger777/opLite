import { Camera } from "lucide-react";
import { lazy, type RefObject, Suspense, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Snapshot, Vm } from "@/api/types";
import { useVmCan } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ConsistencyBadge } from "@/components/ConsistencyBadge";
import { ListPending } from "@/components/ListPending";
import { useRows } from "@/components/Pager";
import { ReasonButton, ReasonList } from "@/components/Reason";
import { TableMessage } from "@/components/TableMessage";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { codeMessage } from "@/i18n/errors";
import { formatBytes, formatTime } from "@/lib/format";
import { trackTask } from "@/tasks/tasks";
import { isBusy } from "@/vms/actions";
import { snapshotSupport, snapshotTree, volumeDisk, zfsNotLatest } from "@/vms/snapshots";

const SnapshotCard = lazy(() => import("@/backups/create/load").then((m) => m.loadSnapshotCard()));

/** VM 상세의 스냅샷 탭: 나무 목록과 만들기·되돌리기·삭제 */
export function VmSnapshots({ vm }: { vm: Vm }) {
  const api = useApi();
  const { t, i18n } = useTranslation();
  const can = useVmCan(vm);
  const snapshots = useList("snapshot");
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  // 닫히는 동안에도 대상과 동작을 남겨 두어 대화상자의 글이 바뀌지 않게 한다.
  const [confirm, setConfirm] = useState<{
    action: "revert" | "delete";
    snapshot: Snapshot;
  } | null>(null);
  const [confirmOpen, setConfirmOpen] = useState(false);
  // 트리거 없이 연 대화상자는 닫힐 때 포커스를 돌려줄 곳을 모르므로 연 버튼을 기억한다.
  const opener = useRef<HTMLElement | null>(null);
  const reasonBase = useId();
  // 만들기·되돌리기·지우기는 그 VM의 스냅샷 권한이다.
  const operate = can("vm.snapshot");
  const mine = (snapshots.data ?? []).filter((s) => s.spec.vm === vm.id);
  const rows = snapshotTree(mine);
  const names = new Map(mine.map((s) => [s.id, s.spec.name]));
  const paged = useRows("vm-snapshots", rows);
  // 나무는 오래된 것부터라 방금 만든 것이 마지막 페이지에 있다. "현재" 스냅샷이 있는 페이지를 보인다.
  const current = rows.findIndex(({ snapshot }) => snapshot.id === vm.status.snapshot);
  useEffect(() => {
    if (current >= 0) paged.show(current);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [current]);
  // 서버는 시작·정지 중인 VM의 스냅샷 작업을 받지 않는다(vm_busy).
  const busy = isBusy(vm);
  // 스냅샷이 없는 풀(공유 LVM)이나 풀 종류가 담지 못하는 형식의 디스크가 있거나 방식이 섞이면 만들 수
  // 없다(snapshot_unsupported).
  // 볼륨·풀 목록을 다 읽어야 안다.
  const listed = volumes.isSuccess && pools.isSuccess;
  const support = listed
    ? snapshotSupport(
        (vm.spec.disks ?? []).flatMap((d) => {
          const volume = volumes.data.find((v) => v.name === d.volume);
          return volume ? [volumeDisk(volume, pools.data)] : [];
        }),
      )
    : undefined;
  const block = support?.kind === "ok" && support.block;
  const columns = operate ? 5 : 4;
  // 복제하는 VM은 스냅샷을 만들 수 없다(복제본은 스냅샷을 담지 않는다 — 서버의 409 `snapshot_unsupported`).
  const replicated = (vm.spec.replication ?? []).length > 0;
  const createReasons = `${reasonBase}-create`;
  const schedule = vm.spec.snapshot_schedule;

  function ask(e: React.MouseEvent<HTMLElement>, action: "revert" | "delete", snapshot: Snapshot) {
    opener.current = e.currentTarget;
    setConfirm({ action, snapshot });
    setConfirmOpen(true);
  }

  return (
    <section className="flex flex-col gap-4 pt-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="vm-snapshots" className="font-medium">
          {t("vms.tab.snapshots")}
        </h2>
        {operate &&
          (replicated ? (
            <div className="flex flex-col items-end gap-1">
              <ReasonButton
                variant="outline"
                size="sm"
                reason="snapshots.replicated"
                reasons={createReasons}
              >
                <Camera />
                {t("snapshots.create")}
              </ReasonButton>
              <ReasonList
                base={createReasons}
                reasons={["snapshots.replicated"]}
                className="max-w-sm text-right"
              />
            </div>
          ) : support?.kind === "pool" ? (
            <p className="text-sm text-muted-foreground">
              {t("snapshots.sharedLvm", { volume: support.disk.volume })}
            </p>
          ) : support?.kind === "format" ? (
            <p className="text-sm text-muted-foreground">
              {t("snapshots.unsupported", {
                volume: support.disk.volume,
                format: support.disk.format,
              })}
            </p>
          ) : support?.kind === "mixed" ? (
            <p className="text-sm text-muted-foreground">{t("snapshots.mixed")}</p>
          ) : (
            <div className="flex flex-wrap items-center gap-2 text-sm">
              {/* 볼륨·풀 목록을 읽어야 디스크의 스냅샷 방식을 알아 만들 수 있다. */}
              {!volumes.isSuccess && <ListPending error={volumes.error} />}
              {!pools.isSuccess && <ListPending error={pools.error} />}
              <SnapshotButton vm={vm} disabled={busy || !snapshots.isSuccess || !listed} />
            </div>
          ))}
      </div>
      {operate && busy && <p className="text-sm text-muted-foreground">{t("snapshots.busy")}</p>}
      <div className="flex flex-col gap-1 text-sm">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <p>
            {/* 블록 디스크의 VM은 예약이 메모리를 원해도 메모리 없이 찍는다. 공유 LVM 디스크의 VM은
                스냅샷이 없으므로 메모리를 말하지 않는다. */}
            {schedule
              ? t(
                  schedule.memory && !block && support?.kind !== "pool"
                    ? "snapshots.scheduleMemory"
                    : "snapshots.schedule",
                  {
                    every: t(`snapshots.every.${schedule.every}`),
                    keep: schedule.keep,
                  },
                )
              : t("snapshots.noSchedule")}
          </p>
          {/* 예약은 VM 설정이라 VM 편집에서 바꾼다. */}
          {can("vm.config") && (
            <Link
              to={`/vms/${encodeURIComponent(vm.name)}/edit?section=schedule`}
              className="underline-offset-4 hover:underline"
            >
              {t("snapshots.scheduleEdit")}
            </Link>
          )}
        </div>
        {/* 예약을 꺼도 마지막 실패는 남는다. code를 예약 전용 문구, 오류 번역 순으로 찾고, 번역이
            없으면 서버가 쓴 이유를 줄바꿈·긴 낱말까지 그대로 보인다. */}
        {vm.status.schedule_error && (
          <p className="text-destructive">
            <span className="font-medium">{t("snapshots.scheduleFailed")}</span>{" "}
            <span className="whitespace-pre-wrap break-words">
              {codeMessage(
                t,
                vm.status.schedule_error.code,
                vm.status.schedule_error.message,
                "snapshots.scheduleError",
              )}
            </span>
          </p>
        )}
      </div>
      <Table aria-labelledby="vm-snapshots">
        <TableHeader>
          <TableRow>
            <TableHead>{t("common.name")}</TableHead>
            <TableHead>{t("snapshots.created")}</TableHead>
            <TableHead>{t("snapshots.memory")}</TableHead>
            <TableHead>{t("snapshots.description")}</TableHead>
            {operate && (
              <TableHead>
                <span className="sr-only">{t("vms.actions")}</span>
              </TableHead>
            )}
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.length === 0 && (
            <TableMessage colSpan={columns} query={snapshots} empty={t("snapshots.empty")} />
          )}
          {paged.rows.map(({ snapshot, depth }) => {
            const ready = snapshot.status.phase === "ready";
            const { name } = snapshot.spec;
            const parent = depth > 0 ? names.get(snapshot.spec.parent ?? "") : undefined;
            // ZFS 디스크는 가장 최근 스냅샷으로만 되돌린다(서버가 409).
            const revertReason =
              listed && zfsNotLatest(snapshot, mine, volumes.data, pools.data)
                ? "snapshots.zfsLatest"
                : null;
            const reasons = `${reasonBase}-${snapshot.id}`;
            return (
              <TableRow key={snapshot.id}>
                {/* 깊이만큼 들여 써 나무를 보인다. */}
                <TableCell
                  className="font-medium"
                  style={{ paddingLeft: `${0.5 + depth * 1.5}rem` }}
                >
                  {name}
                  {/* 들여쓰기는 보이기만 하므로 스크린 리더에는 부모를 말로 알린다. */}
                  {parent !== undefined && (
                    <span className="sr-only"> {t("snapshots.after", { parent })}</span>
                  )}
                  {/* 공백이 없으면 접근 이름이 "이름현재"로 붙는다. */}
                  {snapshot.spec.scheduled && (
                    <>
                      {" "}
                      <Badge variant="outline" className="ml-1">
                        {t("snapshots.scheduled")}
                      </Badge>
                    </>
                  )}
                  {vm.status.snapshot === snapshot.id && (
                    <>
                      {" "}
                      <Badge className="ml-1">{t("snapshots.current")}</Badge>
                    </>
                  )}
                </TableCell>
                <TableCell>
                  {!ready ? (
                    <Badge variant="secondary">{t("snapshots.pending")}</Badge>
                  ) : snapshot.status.created_at !== null ? (
                    <>
                      {formatTime(new Date(snapshot.status.created_at * 1000), i18n.language)}
                      <ConsistencyBadge value={snapshot.status.consistency} />
                    </>
                  ) : (
                    "—"
                  )}
                </TableCell>
                <TableCell>
                  {!snapshot.spec.memory
                    ? t("snapshots.memoryNo")
                    : snapshot.status.vmstate_bytes !== null
                      ? t("snapshots.memorySize", {
                          size: formatBytes(snapshot.status.vmstate_bytes),
                        })
                      : t("snapshots.memoryYes")}
                </TableCell>
                <TableCell className="whitespace-normal break-words">
                  {snapshot.spec.description || "—"}
                </TableCell>
                {operate && (
                  <TableCell className="text-right whitespace-nowrap">
                    {revertReason ? (
                      <ReasonButton
                        variant="outline"
                        size="sm"
                        aria-label={t("snapshots.revertNamed", { name })}
                        reason={revertReason}
                        reasons={reasons}
                      >
                        {t("snapshots.revert")}
                      </ReasonButton>
                    ) : (
                      <Button
                        variant="outline"
                        size="sm"
                        aria-label={t("snapshots.revertNamed", { name })}
                        disabled={busy || !ready}
                        onClick={(e) => ask(e, "revert", snapshot)}
                      >
                        {t("snapshots.revert")}
                      </Button>
                    )}
                    <Button
                      variant="ghost"
                      size="sm"
                      className="ml-2"
                      aria-label={t("snapshots.deleteNamed", { name })}
                      disabled={busy || !ready}
                      onClick={(e) => ask(e, "delete", snapshot)}
                    >
                      {t("common.delete")}
                    </Button>
                    {/* 셀은 줄을 바꾸지 않으므로 이유는 좁게 줄을 바꿔 표를 넓히지 않는다. */}
                    <ReasonList
                      base={reasons}
                      reasons={[revertReason]}
                      className="ml-auto max-w-xs whitespace-normal"
                    />
                  </TableCell>
                )}
              </TableRow>
            );
          })}
        </TableBody>
      </Table>
      {paged.pager}
      <ConfirmDialog
        open={confirmOpen && confirm?.action === "revert"}
        onOpenChange={setConfirmOpen}
        returnFocus={opener}
        title={t("snapshots.revertTitle", { vm: vm.name, name: confirm?.snapshot.spec.name })}
        description={t(
          confirm?.snapshot.spec.memory
            ? "snapshots.revertDescriptionMemory"
            : "snapshots.revertDescription",
          { vm: vm.name },
        )}
        confirmLabel={t("snapshots.revert")}
        onConfirm={async () => {
          const { snapshot } = confirm!;
          const task = await call(
            api.POST("/vms/{key}/snapshots/{name}/revert", {
              params: { path: { key: vm.id, name: snapshot.id } },
            }),
          );
          trackTask(task, t("snapshots.op.revert", { vm: vm.name, name: snapshot.spec.name }));
        }}
      />
      <ConfirmDialog
        open={confirmOpen && confirm?.action === "delete"}
        onOpenChange={setConfirmOpen}
        returnFocus={opener}
        title={t("snapshots.deleteTitle", { name: confirm?.snapshot.spec.name })}
        description={t("snapshots.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const { snapshot } = confirm!;
          const task = await call(
            api.DELETE("/vms/{key}/snapshots/{name}", {
              params: { path: { key: vm.id, name: snapshot.id } },
            }),
          );
          trackTask(task, t("snapshots.op.delete", { vm: vm.name, name: snapshot.spec.name }));
        }}
      />
    </section>
  );
}

/** 스냅샷 단추: 누르면 단추에 붙은 팝오버에 빠른 카드(만들기 개편 CX-6 — 카드 조각과 문구는 처음 열 때) */
function SnapshotButton({ vm, disabled }: { vm: Vm; disabled: boolean }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button variant="outline" size="sm" disabled={disabled}>
          <Camera />
          {t("snapshots.create")}
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        aria-label={t("snapshots.createTitle", { name: vm.name })}
        className="w-[min(26rem,calc(100vw-2rem))] p-3"
      >
        <Suspense fallback={null}>
          <SnapshotCard vm={vm} onClose={() => setOpen(false)} />
        </Suspense>
      </PopoverContent>
    </Popover>
  );
}

/**
 * 스냅샷 탭 밖(VM 메뉴·팔레트)에서 여는 스냅샷 만들기: 같은 빠른 카드를 대화상자에. 이미 쓴 이름과 디스크의 스냅샷 방식은 카드가
 * 목록에서 셈한다. 만들 수 없는 디스크·복제 VM이면 서버가 거절하고 카드가 그 까닭을 보인다.
 */
export function VmSnapshotDialog({
  vm,
  returnFocus,
  onClose,
}: {
  vm: Vm;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent
        aria-describedby={undefined}
        onCloseAutoFocus={(e) => {
          if (returnFocus?.current) {
            e.preventDefault();
            returnFocus.current.focus();
          }
        }}
      >
        <DialogTitle className="sr-only">
          {t("snapshots.createTitle", { name: vm.name })}
        </DialogTitle>
        <Suspense fallback={null}>
          <SnapshotCard vm={vm} onClose={onClose} />
        </Suspense>
      </DialogContent>
    </Dialog>
  );
}
