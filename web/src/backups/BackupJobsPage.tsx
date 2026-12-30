import { useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { listKey, useList } from "@/api/live";
import type { BackupJob } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import {
  browserOffset,
  formatUtc,
  keepParts,
  observesDst,
  offsetName,
  shiftSchedule,
} from "@/backups/jobs";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { RowSwitch } from "@/components/RowSwitch";
import { Stamp } from "@/components/Stamp";
import { ChipSlot, StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";
import { type CreateParams, useCreateParam } from "@/lib/createParam";
import { formatFromNow } from "@/lib/format";
import { undoToast } from "@/lib/undo";
import { useNow } from "@/lib/useNow";
import { stateHint } from "@/stateHints/stateHint";

// 만들기·고치기 작성기(만들기 개편 CX-6 — 작성기 조각과 문구는 처음 열 때)
const JobCreate = lazy(() => import("@/backups/create/load").then((m) => m.loadJobCreate()));

/** 줄의 어림 높이(대상·마지막 실행이 두 줄)와 표 밖 */
const FIT = { rowHeight: 52 };

/**
 * 백업 일정(계획 85-7 — 틀 T1): 목록(켬/끔 스위치 · 대상 · 일정 · 다음 실행 · 마지막 실행, 주 동작 "지금 실행" + ⋯)과
 * 만들기·바꾸기 서랍. 서버의 일정은 UTC이고 화면은 모두 이 브라우저의 시간대다(입력도 — 저장할 때 UTC로 옮긴다).
 */
export function BackupJobsPage() {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const jobs = useList("backup-job");
  const pools = useList("storage-pool");
  // 만들기는 `job`이 null(프리셋·비슷하게·초안은 `start`), 바꾸기는 그 작업
  const [editing, setEditing] = useState<{ job: BackupJob | null; start?: CreateParams }>();
  const [deleting, setDeleting] = useState<BackupJob | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  // 켬/끔을 보내는 중인 일정들(줄마다 따로)
  const [switching, setSwitching] = useState<ReadonlySet<string>>(() => new Set());
  const busy = (id: string, on: boolean) =>
    setSwitching((prev) => {
      const next = new Set(prev);
      if (on) {
        next.add(id);
      } else {
        next.delete(id);
      }
      return next;
    });
  const opener = useOpener();
  const write = perms.can("write", "backup-job");
  useCreateParam(
    (start) => setEditing({ job: null, start }),
    write,
    pools.isSuccess && jobs.isSuccess,
  );
  const list = [...(jobs.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));
  const state = useTableState("backup-jobs");
  const now = useNow(60_000);
  const offset = browserOffset();
  const zone = offsetName(offset);
  const dst = observesDst();
  const refresh = () => queryClient.invalidateQueries({ queryKey: listKey("backup-job") });

  async function run(job: BackupJob) {
    try {
      await call(api.POST("/backup-jobs/{key}/run", { params: { path: { key: job.id } } }));
      toast.success(t("backupJobs.runRequested", { name: job.name }));
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  }

  // 켬/끔은 그 필드만 보낸다(바꾸기 서랍의 PATCH와 같은 꼴). 되돌리기는 거꾸로 한 번 더.
  async function setEnabled(job: BackupJob, enabled: boolean, undo = false) {
    busy(job.id, true);
    try {
      await call(
        api.PATCH("/backup-jobs/{key}", {
          params: { path: { key: job.id } },
          body: { enabled },
        }),
      );
      await refresh();
      if (undo) {
        toast.success(t("common.undone"));
      } else {
        undoToast(
          t,
          t(enabled ? "backupJobs.switchedOn" : "backupJobs.switchedOff", { name: job.name }),
          () => setEnabled(job, !enabled, true),
        );
      }
    } catch (err) {
      await refresh();
      toast.error(errorMessage(t, err));
    } finally {
      busy(job.id, false);
    }
  }

  const scheduleText = (job: BackupJob) => {
    const local = shiftSchedule(job.spec.schedule.at, job.spec.schedule.days ?? [], offset);
    const days =
      local.days.length === 0
        ? t("backupJobs.everyDay")
        : local.days.map((d) => t(`backupJobs.day.${d}`)).join(", ");
    return `${days} ${local.at}`;
  };
  const anyReplicate = list.some((job) => job.spec.replicate);
  const stateLabels = [
    t("backupJobs.state.running"),
    t("backupJobs.state.enabled"),
    t("backupJobs.state.disabled"),
  ];

  const columns: Column<BackupJob>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (job) => job.name,
      className: "font-medium",
      cell: (job) =>
        write ? (
          <button
            type="button"
            className="rounded-sm underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
            aria-label={t("backupJobs.editNamed", { name: job.name })}
            onClick={(e) => opener.from(e.currentTarget, () => setEditing({ job }))}
          >
            {job.name}
          </button>
        ) : (
          job.name
        ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (job) => (job.status.run ? 0 : job.spec.enabled ? 1 : 2),
      // 스위치와 "실행 중"이 한 자리를 나눠 쓴다(도는 동안 스위치는 막히고 까닭을 말한다) — 열 폭이 흔들리지 않게
      cell: (job) => {
        const running = job.status.run;
        const waiting = running
          ? t("backupJobs.waiting", { count: running.queue?.length ?? 0 })
          : null;
        return write ? (
          <RowSwitch
            checked={job.spec.enabled}
            label={t("backupJobs.switchNamed", { name: job.name })}
            on={t("backupJobs.state.enabled")}
            off={t("backupJobs.state.disabled")}
            status={running ? t("backupJobs.state.running") : undefined}
            reserve={[t("backupJobs.state.running")]}
            reason={waiting && t("backupJobs.switchRunning", { waiting })}
            busy={switching.has(job.id)}
            onChange={(next) => void setEnabled(job, next)}
          />
        ) : (
          <span title={waiting ?? undefined}>
            <ChipSlot labels={stateLabels}>
              <StatusChip
                tone={running ? "info" : job.spec.enabled ? "success" : "neutral"}
                hint={!running && !job.spec.enabled && stateHint("backup.jobOff")}
              >
                {t(
                  running
                    ? "backupJobs.state.running"
                    : job.spec.enabled
                      ? "backupJobs.state.enabled"
                      : "backupJobs.state.disabled",
                )}
              </StatusChip>
            </ChipSlot>
          </span>
        );
      },
    },
    {
      id: "vms",
      header: t("backupJobs.vms"),
      className: "max-w-64 whitespace-normal [overflow-wrap:anywhere]",
      cell: (job) => {
        const vms = job.spec.vms;
        return "all" in vms ? (
          t("backupJobs.targets.all")
        ) : "names" in vms ? (
          vms.names.join(", ")
        ) : (
          <span className="font-mono text-xs">
            {Object.entries(vms.labels)
              .map(([k, v]) => `${k}=${v}`)
              .join(", ")}
          </span>
        );
      },
    },
    {
      id: "target",
      header: t("backups.target"),
      priority: 2,
      value: (job) => job.spec.store ?? job.spec.pool ?? "",
      cell: (job) =>
        job.spec.store ? (
          <span className="flex flex-col">
            <span>{job.spec.store}</span>
            <span className="text-xs text-muted-foreground">
              {/* 다른 저장소로 보내는 복사본(계획 68 §12.5) */}
              {job.spec.copy_to
                ? t("backupJobs.copiesTo", { store: job.spec.copy_to.store })
                : t("backups.storeTarget")}
            </span>
          </span>
        ) : (
          job.spec.pool
        ),
    },
    {
      id: "schedule",
      header: t("backupJobs.scheduleIn", { zone }),
      cell: (job) => {
        const fullEvery = job.spec.full_every ?? 0;
        return (
          <span className="flex flex-col" title={formatUtc0(job)}>
            <span className="tabular-nums">{scheduleText(job)}</span>
            {fullEvery > 0 && (
              <span className="text-xs text-muted-foreground">
                {t("backupJobs.fullEveryShort", { count: fullEvery })}
              </span>
            )}
          </span>
        );
      },
    },
    {
      id: "keep",
      header: t("backupJobs.keep"),
      priority: 3,
      cell: (job) => {
        const keep = keepParts(job.spec.keep);
        return keep.length === 0
          ? t("backupJobs.keepAll")
          : keep.map(([unit, n]) => t(`backupJobs.keepUnit.${unit}`, { n })).join(", ");
      },
    },
    ...(anyReplicate
      ? [
          {
            id: "replicate",
            header: t("backupJobs.replicate"),
            priority: 3.5,
            cell: (job: BackupJob) =>
              job.spec.replicate
                ? `${job.spec.replicate.remote} / ${job.spec.replicate.pool}`
                : "—",
          } satisfies Column<BackupJob>,
        ]
      : []),
    {
      id: "next",
      header: t("backupJobs.nextRun"),
      value: (job) => (job.spec.enabled && job.status.next_run !== null ? job.status.next_run : 0),
      cell: (job) =>
        job.spec.enabled && job.status.next_run !== null ? (
          <Stamp
            time={new Date(job.status.next_run * 1000)}
            hint={`${formatFromNow(new Date(job.status.next_run * 1000), now, i18n.language)} · ${formatUtc(job.status.next_run)}`}
          />
        ) : (
          "—"
        ),
    },
    {
      id: "last",
      header: t("backupJobs.lastRun"),
      priority: 2,
      className: "whitespace-normal",
      cell: (job) => {
        const { last_run: last, errors } = job.status;
        return (
          <span className="flex flex-col">
            {last ? (
              <>
                <Stamp time={new Date(last.finished_at * 1000)} />
                <span
                  className={
                    last.failed > 0 ? "text-xs text-danger-fg" : "text-xs text-muted-foreground"
                  }
                >
                  {t("backupJobs.result", { ok: last.ok, failed: last.failed })}
                </span>
              </>
            ) : (
              "—"
            )}
            {/* 마지막(또는 진행 중인) 실행에서 백업하지 못한 VM */}
            {errors.length > 0 && (
              <ul className="max-w-xs text-xs break-words text-destructive">
                {errors.map((e) => (
                  <li key={e.vm}>
                    {e.vm}: {e.error}
                  </li>
                ))}
              </ul>
            )}
          </span>
        );
      },
    },
    ...(write
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: (job: BackupJob) => (
              <ConfigRowActions
                target={{ kind: "backup-job", id: job.id, name: job.name }}
                primary={{
                  id: "run",
                  label: t("backupJobs.runNow"),
                  // 서버는 진행 중이거나 꺼 둔 작업을 거절한다.
                  reason: job.status.run
                    ? t("backupJobs.runningReason")
                    : !job.spec.enabled
                      ? t("backupJobs.disabledReason")
                      : null,
                  onSelect: () => void run(job),
                }}
                items={[
                  {
                    id: "similar",
                    label: t("rowActions.similar"),
                    onSelect: (el) =>
                      opener.from(el, () => setEditing({ job: null, start: { from: job.id } })),
                  },
                  {
                    id: "edit",
                    label: t("table.edit"),
                    onSelect: (el) => opener.from(el, () => setEditing({ job })),
                  },
                  {
                    id: "delete",
                    label: t("common.delete"),
                    destructive: true,
                    onSelect: (el) =>
                      opener.from(el, () => {
                        setDeleting(job);
                        setDeleteOpen(true);
                      }),
                  },
                ]}
              />
            ),
          } satisfies Column<BackupJob>,
        ]
      : []),
  ];

  // 일정을 UTC로(풍선 — 서버·CLI가 보이는 값)
  function formatUtc0(job: BackupJob) {
    const days = job.spec.schedule.days ?? [];
    const text =
      days.length === 0
        ? t("backupJobs.everyDay")
        : days.map((d) => t(`backupJobs.day.${d}`)).join(", ");
    const utc = `${text} ${job.spec.schedule.at} UTC`;
    return dst ? `${utc} · ${t("backupJobs.dstNote")}` : utc;
  }

  const create = (
    <Button
      disabled={!pools.isSuccess || !jobs.isSuccess}
      onClick={(e) => opener.from(e.currentTarget, () => setEditing({ job: null }))}
    >
      <Plus />
      {t("backupJobs.createTitle")}
    </Button>
  );

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="backup-jobs-title"
        nav="/backup-jobs"
        help="backupJobs"
        intro={t("help.backupJobs.intro")}
        actions={
          write && (
            <div className="flex flex-wrap items-center gap-2 text-sm">
              {/* 풀 목록을 읽어야 백업 풀을 고른다. */}
              {!pools.isSuccess && <ListPending error={pools.error} />}
              {create}
            </div>
          )
        }
      />
      <DataTable
        id="backup-jobs"
        labelledBy="backup-jobs-title"
        rows={list}
        columns={columns}
        rowId={(job) => job.id}
        rowName={(job) => job.name}
        query={jobs}
        state={state}
        search={(job) => `${job.name} ${job.spec.store ?? job.spec.pool ?? ""}`}
        pageSize="fit"
        fit={FIT}
        empty={t("backupJobs.empty")}
        emptyState={
          <EmptyState
            title={t("backupJobs.empty")}
            description={t("help.backupJobs.empty")}
            diagram="backupChain"
            help="backupJobs.page"
          />
        }
      />
      {editing && (
        <Suspense fallback={null}>
          <JobCreate
            job={editing.job}
            start={editing.start}
            onClose={() => {
              setEditing(undefined);
              opener.back();
            }}
          />
        </Suspense>
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener.ref}
        title={t("backupJobs.deleteTitle", { name: deleting?.name })}
        description={t("backupJobs.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const job = deleting!;
          await call(api.DELETE("/backup-jobs/{key}", { params: { path: { key: job.id } } }));
          toast.success(t("backupJobs.deleted", { name: job.name }));
        }}
      />
    </div>
  );
}
