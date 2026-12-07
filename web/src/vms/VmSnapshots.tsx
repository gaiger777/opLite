import { Camera } from "lucide-react";
import { lazy, type RefObject, Suspense, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { ApiError, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Snapshot, Vm } from "@/api/types";
import { useVmCan } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { ReasonButton, ReasonList } from "@/components/Reason";
import { TableMessage } from "@/components/TableMessage";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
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
import { memoryMatchesBoot } from "@/vms/hotplug";
import {
  descriptionError,
  snapshotNameError,
  snapshotSupport,
  snapshotTree,
  volumeDisk,
  zfsNotLatest,
} from "@/vms/snapshots";

/** VM 상세의 스냅샷 탭: 나무 목록과 만들기·되돌리기·삭제 */
export function VmSnapshots({ vm }: { vm: Vm }) {
  const api = useApi();
  const { t, i18n } = useTranslation();
  const can = useVmCan(vm);
  const snapshots = useList("snapshot");
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const [creating, setCreating] = useState(false);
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
              <Button
                variant="outline"
                size="sm"
                disabled={busy || !snapshots.isSuccess || !listed}
                onClick={(e) => {
                  opener.current = e.currentTarget;
                  setCreating(true);
                }}
              >
                <Camera />
                {t("snapshots.create")}
              </Button>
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
          {rows.map(({ snapshot, depth }) => {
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
                    formatTime(new Date(snapshot.status.created_at * 1000), i18n.language)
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
      {creating && (
        <CreateSnapshotDialog
          vm={vm}
          taken={mine.map((s) => s.spec.name)}
          block={block}
          returnFocus={opener}
          onClose={() => setCreating(false)}
        />
      )}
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

/**
 * 스냅샷 탭 밖(팔레트)에서 여는 스냅샷 만들기. 이미 쓴 이름과 디스크의 스냅샷 방식은 목록에서 셈한다. 만들 수 없는
 * 디스크·복제 VM이면 서버가 거절하고 대화상자가 그 까닭을 보인다.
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
  const snapshots = useList("snapshot");
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const support =
    volumes.data && pools.data
      ? snapshotSupport(
          (vm.spec.disks ?? []).flatMap((d) => {
            const volume = volumes.data.find((v) => v.name === d.volume);
            return volume ? [volumeDisk(volume, pools.data)] : [];
          }),
        )
      : undefined;
  return (
    <CreateSnapshotDialog
      vm={vm}
      taken={(snapshots.data ?? []).filter((s) => s.spec.vm === vm.id).map((s) => s.spec.name)}
      block={support?.kind === "ok" && support.block}
      returnFocus={returnFocus}
      onClose={onClose}
    />
  );
}

/** 스냅샷 만들기의 거절 가운데 번역 대신 서버의 설명을 보이는 code */
const SERVER_REASONS = ["snapshot_unsupported", "vm_busy"];

// 공유 LVM qcow2 디스크의 VG 예약 줄(계획 91): VM 상세는 첫 화면에 미리 받으므로 부품·문구는 대화상자를 열 때 받는다.
const SnapshotReserve = lazy(() =>
  import("@/storage/SanVmParts").then((m) => ({ default: m.SnapshotReserve })),
);

function CreateSnapshotDialog({
  vm,
  taken,
  block,
  returnFocus,
  onClose,
}: {
  vm: Vm;
  taken: string[];
  /** 디스크가 블록 스냅샷(LVM-thin, ZFS, RBD)을 쓴다(메모리를 담지 못한다). */
  block: boolean;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const api = useApi();
  const { t, i18n } = useTranslation();
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [memory, setMemory] = useState(true);
  const [errors, setErrors] = useState<Record<string, string>>({});
  // 서버는 실행 중이고 디스크가 있는 VM만 메모리를 담는다. 그 밖에는 묻지 않고 디스크만 담는다.
  // 블록 스냅샷은 메모리를 담지 못한다(서버가 409). 실행 중에 하드웨어를 바꿨거나 다음 재시작 때 적용할 변경이 있는
  // VM도 디스크만 담는다(되돌리기가 켤 때 모양으로 켠다).
  const running = vm.status.phase === "running";
  const asBooted = memoryMatchesBoot(vm);
  const canMemory = running && (vm.spec.disks ?? []).length > 0 && !block && asBooted;

  async function submit() {
    const found: Record<string, string> = {};
    const nameError = snapshotNameError(name, taken);
    if (nameError) {
      found.name = nameError;
    }
    const tooLong = descriptionError(description);
    if (tooLong) {
      found.description = tooLong;
    }
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    let task;
    try {
      task = await call(
        api.POST("/vms/{key}/snapshots", {
          params: { path: { key: vm.id } },
          body: { name, description, memory: canMemory && memory },
        }),
      );
    } catch (err) {
      // 메모리·바쁨 거절은 서버가 까닭을 말한다(목록의 VM이 늦어 핫플러그 중인 것을 모를 수 있다 — 일반 번역은 디스크
      // 형식·다른 작업 이야기다).
      if (err instanceof ApiError && SERVER_REASONS.includes(err.code)) {
        throw new Error(err.message, { cause: err });
      }
      // VG에 스냅샷 자리가 없다(507 — 계획 91): 업로드 문구가 아니라 서버의 셈(필요·남음)을 보인다
      if (err instanceof ApiError && err.code === "insufficient_storage") {
        const known = i18n.exists("san.snapshot.noRoom");
        throw new Error(known ? t("san.snapshot.noRoom", { message: err.message }) : err.message, {
          cause: err,
        });
      }
      throw err;
    }
    trackTask(task, t("snapshots.op.create", { vm: vm.name, name }));
  }

  return (
    <FormDialog
      title={t("snapshots.createTitle", { name: vm.name })}
      description={t("snapshots.createDescription")}
      submitLabel={t("snapshots.create")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field
        id="snapshot-name"
        label={t("common.name")}
        error={errors.name}
        help={t("help.snapshots.name")}
      >
        {(a11y) => (
          <Input
            id="snapshot-name"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="snapshot-description"
        label={t("snapshots.description")}
        error={errors.description}
        help={t("help.snapshots.description")}
      >
        {(a11y) => (
          <Input
            id="snapshot-description"
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      {canMemory && (
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center gap-2">
            <Checkbox
              id="snapshot-memory"
              checked={memory}
              onCheckedChange={(v) => setMemory(v === true)}
            />
            <Label htmlFor="snapshot-memory">{t("snapshots.includeMemory")}</Label>
          </div>
          <p className="text-xs text-muted-foreground">{t("snapshots.includeMemoryHint")}</p>
        </div>
      )}
      {block && <p className="text-xs text-muted-foreground">{t("snapshots.blockHint")}</p>}
      <Suspense fallback={null}>
        <SnapshotReserve vm={vm} memory={canMemory && memory} />
      </Suspense>
      {running && !asBooted && (
        <p className="text-xs text-muted-foreground">{t("snapshots.hotplugHint")}</p>
      )}
    </FormDialog>
  );
}
