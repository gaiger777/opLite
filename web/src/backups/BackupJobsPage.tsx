import { useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { listKey, useList } from "@/api/live";
import type { BackupJob } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { backupPools } from "@/backups/backups";
import {
  browserOffset,
  checkForm,
  emptyForm,
  formatUtc,
  formOf,
  type JobForm,
  KEEP_UNITS,
  keepParts,
  observesDst,
  offsetName,
  patchOf,
  shiftSchedule,
  specOf,
  WEEKDAYS,
} from "@/backups/jobs";
import { RemoteTargetFields } from "@/backups/RemoteTargetFields";
import { useBackupStores } from "@/backupStores/stores";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CreateSheet, FormSection } from "@/components/CreateSheet";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { useOpener } from "@/components/RowActions";
import { RowSwitch } from "@/components/RowSwitch";
import { Stamp } from "@/components/Stamp";
import { ChipSlot, StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam } from "@/lib/createParam";
import { formatFromNow } from "@/lib/format";
import { undoToast } from "@/lib/undo";
import { useNow } from "@/lib/useNow";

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
  // 만들기는 `null`, 바꾸기는 그 작업
  const [editing, setEditing] = useState<BackupJob | null | undefined>(undefined);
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
  useCreateParam(() => setEditing(null), write, pools.isSuccess && jobs.isSuccess);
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
            onClick={(e) => opener.from(e.currentTarget, () => setEditing(job))}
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
              <StatusChip tone={running ? "info" : job.spec.enabled ? "success" : "neutral"}>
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
                    id: "edit",
                    label: t("table.edit"),
                    onSelect: (el) => opener.from(el, () => setEditing(job)),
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
      onClick={(e) => opener.from(e.currentTarget, () => setEditing(null))}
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
            action={write && create}
          />
        }
      />
      {editing !== undefined && (
        <JobDialog
          job={editing}
          taken={(jobs.data ?? []).map((j) => j.name)}
          returnFocus={opener.ref}
          onClose={() => setEditing(undefined)}
        />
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

/** 작업 만들기(`job`이 null)와 바꾸기. 열 때만 그린다. */
function JobDialog({
  job,
  taken,
  returnFocus,
  onClose,
}: {
  job: BackupJob | null;
  /** 있는 작업 이름 */
  taken: string[];
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  // 시각·요일은 이 브라우저의 시간대로 넣고 UTC로 보낸다(서랍을 연 때의 시간대 하나로 — 고치는 사이 바뀌지 않게)
  const [offset] = useState(browserOffset);
  const zone = offsetName(offset);
  const pools = backupPools(useList("storage-pool").data ?? []).map((p) => p.name);
  // 백업을 받을 수 있는 저장소(계획 68). 작업의 저장소는 이제 받을 수 없어도 고른 값으로 보인다.
  const storeList = useBackupStores(perms.reads("backup-store")).data ?? [];
  const stores = storeList
    .filter((s) => s.status.phase === "ready" && !s.spec.read_only)
    .map((s) => s.name);
  const jobStore = job?.spec.store;
  if (jobStore && !stores.includes(jobStore)) {
    stores.unshift(jobStore);
  }
  // 작업의 풀이 이제 백업 풀이 아니어도 고른 값으로 보인다(서버가 저장할 때 거절한다).
  // 저장소 작업(계획 68)은 풀이 없다.
  const jobPool = job?.spec.pool;
  if (jobPool && !pools.includes(jobPool)) {
    pools.unshift(jobPool);
  }
  // 복사 대상은 이제 받을 수 없어도(읽기 전용·초기화 중) 고른 값으로 보인다 — "복사 안 함"으로 보이지 않게.
  const jobCopy = job?.spec.copy_to?.store;
  const copyStores = jobCopy && !stores.includes(jobCopy) ? [...stores, jobCopy] : stores;
  const [picked, setForm] = useState<JobForm>(() =>
    job ? formOf(job, offset) : emptyForm(pools[0] ?? "", stores[0] ?? ""),
  );
  // 새 작업에서 아직 대상을 고르지 않았으면 지금 목록의 첫 대상(풀·저장소 목록이 대화상자를 연 뒤에 와도). 폼을 처음
  // 바꿀 때 보이던 대상으로 굳힌다 — 그 뒤 바뀐 목록이 대상을 바꾸지 않는다(리뷰 2 N3).
  const fresh = emptyForm(pools[0] ?? "", stores[0] ?? "");
  const withTarget = (f: JobForm): JobForm =>
    !job && f.pool === "" && f.store === ""
      ? { ...f, targetKind: fresh.targetKind, pool: fresh.pool, store: fresh.store }
      : f;
  // 원격 대상을 고를 때의 대상 종류. 그 뒤 대상 종류가 바뀌었으면(목록이 오기 전에 골랐다) 원격 풀을 원격 저장소로(또는
  // 거꾸로) 보내지 않게 원격 대상을 다시 고른다(리뷰 2 N3).
  const [replicateKind, setReplicateKind] = useState<JobForm["targetKind"]>();
  const shown = withTarget(picked);
  const form =
    replicateKind !== undefined && replicateKind !== shown.targetKind
      ? { ...shown, replicatePool: "" }
      : shown;
  const [errors, setErrors] = useState<Record<string, string>>({});
  const change = (part: Partial<JobForm>) => setForm((f) => ({ ...withTarget(f), ...part }));
  // 저장소 작업의 원격 대상은 그 저장소와 같은 키의 원격 저장소만(리뷰 2 N2)
  const targetStore = storeList.find((s) => s.name === form.store);
  const storeFingerprint =
    form.targetKind === "store" && targetStore
      ? (targetStore.spec.encryption?.fingerprint ?? null)
      : undefined;
  const unchanged = job !== null && Object.keys(patchOf(job, specOf(form, offset))).length === 0;
  // 넣은 시각이 UTC로 무엇인지(서버·CLI가 보이는 값)
  const utc = shiftSchedule(form.at, form.days, -offset);
  const utcDays =
    utc.days.length === 0
      ? t("backupJobs.everyDay")
      : utc.days.map((d) => t(`backupJobs.day.${d}`)).join(", ");

  async function submit() {
    const found = checkForm(form, job ? null : taken);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    if (job) {
      await call(
        api.PATCH("/backup-jobs/{key}", {
          params: { path: { key: job.id } },
          body: patchOf(job, specOf(form, offset)),
        }),
      );
      toast.success(t("backupJobs.saved", { name: job.name }));
    } else {
      await call(
        api.POST("/backup-jobs", { body: { name: form.name, spec: specOf(form, offset) } }),
      );
      toast.success(t("backupJobs.created", { name: form.name }));
    }
  }

  return (
    <CreateSheet
      // 보관·복사 칸이 많다 — 1440에서도 칸이 두 줄로 나란히 들어 서랍 안 스크롤이 없다
      size="xl"
      title={job ? t("backupJobs.editTitle", { name: job.name }) : t("backupJobs.createTitle")}
      description={t(job ? "backupJobs.editDescription" : "backupJobs.createDescription")}
      submitLabel={job ? t("common.save") : t("common.create")}
      submitDisabled={(pools.length === 0 && stores.length === 0) || unchanged}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <FormSection title={t("forms.section.basics")}>
        {!job && (
          <Field
            id="job-name"
            label={t("common.name")}
            error={errors.name}
            help={t("help.backupJobs.name")}
          >
            {(a11y) => (
              <Input
                id="job-name"
                value={form.name}
                onChange={(e) => change({ name: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        )}
        {pools.length === 0 && stores.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("backups.noPools")}</p>
        ) : stores.length > 0 ? (
          // 백업 풀 | 저장소(계획 68 §14 웹)
          <Field
            id="job-target-store"
            label={t("backups.target")}
            error={errors.pool ?? errors.store}
            help={t("backups.targetHint")}
            info="backups.target"
          >
            {(a11y) => (
              <NativeSelect
                id="job-target-store"
                className="w-full"
                value={form.targetKind === "store" ? `store:${form.store}` : `pool:${form.pool}`}
                onChange={(e) => {
                  const value = e.target.value;
                  const name = value.slice(value.indexOf(":") + 1);
                  const kind = value.startsWith("store:") ? "store" : "pool";
                  // 복제 대상은 풀 작업이면 원격 풀, 저장소 작업이면 원격 저장소다: 바뀌면 다시 고른다.
                  const replicate = kind === form.targetKind ? {} : { replicatePool: "" };
                  change(
                    kind === "store"
                      ? { targetKind: "store", store: name, ...replicate }
                      : { targetKind: "pool", pool: name, copyStore: "", ...replicate },
                  );
                }}
                {...a11y}
              >
                {pools.length > 0 && (
                  <optgroup label={t("backups.poolsGroup")}>
                    {pools.map((p) => (
                      <NativeSelectOption key={p} value={`pool:${p}`}>
                        {p}
                      </NativeSelectOption>
                    ))}
                  </optgroup>
                )}
                <optgroup label={t("backups.storesGroup")}>
                  {stores.map((s) => (
                    <NativeSelectOption key={s} value={`store:${s}`}>
                      {s}
                    </NativeSelectOption>
                  ))}
                </optgroup>
              </NativeSelect>
            )}
          </Field>
        ) : (
          <Field
            id="job-pool"
            label={t("backups.pool")}
            error={errors.pool}
            help={t("help.backups.pool")}
          >
            {(a11y) => (
              <NativeSelect
                id="job-pool"
                className="w-full"
                value={form.pool}
                onChange={(e) => change({ pool: e.target.value })}
                {...a11y}
              >
                {pools.map((p) => (
                  <NativeSelectOption key={p} value={p}>
                    {p}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
        )}
        <Field id="job-target" label={t("backupJobs.target")} help={t("help.backupJobs.target")}>
          {(a11y) => (
            <NativeSelect
              id="job-target"
              className="w-full"
              value={form.target}
              onChange={(e) => change({ target: e.target.value as JobForm["target"] })}
              {...a11y}
            >
              {(["all", "names", "labels"] as const).map((target) => (
                <NativeSelectOption key={target} value={target}>
                  {t(`backupJobs.targets.${target}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        {form.target === "names" && (
          <Field
            id="job-names"
            label={t("backupJobs.names")}
            error={errors.names}
            help={t("backupJobs.namesHint")}
          >
            {(a11y) => (
              <Input
                id="job-names"
                placeholder="web, db"
                value={form.names}
                onChange={(e) => change({ names: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        )}
        {form.target === "labels" && (
          <Field
            id="job-labels"
            label={t("backupJobs.labels")}
            error={errors.labels}
            help={t("backupJobs.labelsHint")}
          >
            {(a11y) => (
              <Input
                id="job-labels"
                placeholder="tier=prod"
                value={form.labels}
                onChange={(e) => change({ labels: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        )}
        <Field
          id="job-at"
          label={t("backupJobs.atIn", { zone })}
          error={errors.at}
          help={
            offset !== 0 && /^([01]\d|2[0-3]):[0-5]\d$/.test(form.at)
              ? `${t("backupJobs.atUtc", { days: utcDays, at: utc.at })}${observesDst() ? ` ${t("backupJobs.dstNote")}` : ""}`
              : t("backupJobs.atHint")
          }
        >
          {(a11y) => (
            <Input
              id="job-at"
              placeholder="03:00"
              value={form.at}
              onChange={(e) => change({ at: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
        <Field
          id="job-full-every"
          label={t("backupJobs.fullEvery")}
          error={errors.fullEvery}
          help={t("backupJobs.fullEveryHint")}
          info="backupJobs.fullEvery"
        >
          {(a11y) => (
            <Input
              id="job-full-every"
              inputMode="numeric"
              placeholder="0"
              value={form.fullEvery}
              onChange={(e) => change({ fullEvery: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
        {/* 요일은 칸 하나로 센다 — 넓은 서랍에서 "전체 백업 사이" 옆에 */}
        <fieldset data-slot="field" className="flex min-w-0 flex-col gap-1.5">
          <legend className="mb-1.5 text-sm font-medium">{t("backupJobs.days")}</legend>
          <div className="flex flex-wrap gap-x-3 gap-y-2">
            {WEEKDAYS.map((day) => (
              <div key={day} className="flex items-center gap-1.5">
                <Checkbox
                  id={`job-day-${day}`}
                  checked={form.days.includes(day)}
                  onCheckedChange={(on) =>
                    change({
                      days: on === true ? [...form.days, day] : form.days.filter((d) => d !== day),
                    })
                  }
                />
                <Label htmlFor={`job-day-${day}`}>{t(`backupJobs.day.${day}`)}</Label>
              </div>
            ))}
          </div>
          <p className="text-xs text-muted-foreground">{t("backupJobs.daysHint")}</p>
        </fieldset>
      </FormSection>
      <FormSection title={t("backupJobs.section.keep")}>
        <fieldset className="flex flex-col gap-1.5">
          <legend className="mb-1.5 flex items-center gap-1 text-sm font-medium">
            {t("backupJobs.retention")}
            <InfoButton
              topic="backupJobs.retention"
              label={t("backupJobs.retention")}
              line={t("backupJobs.retentionHint")}
            />
          </legend>
          <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
            {KEEP_UNITS.map((unit) => (
              <div key={unit} className="flex flex-col gap-1.5">
                <Label htmlFor={`job-keep-${unit}`}>{t(`backupJobs.keepLabel.${unit}`)}</Label>
                <Input
                  id={`job-keep-${unit}`}
                  inputMode="numeric"
                  placeholder="0"
                  value={form.keep[unit]}
                  aria-invalid={errors.keep ? true : undefined}
                  onChange={(e) => change({ keep: { ...form.keep, [unit]: e.target.value } })}
                />
              </div>
            ))}
          </div>
          {errors.keep ? (
            <p className="text-xs text-destructive">{t(errors.keep)}</p>
          ) : (
            <p className="text-xs text-muted-foreground">{t("backupJobs.retentionHint")}</p>
          )}
        </fieldset>
        {form.targetKind === "store" && copyStores.some((s) => s !== form.store) && (
          <fieldset className="flex flex-col gap-1.5">
            <legend className="mb-1.5 text-sm font-medium">{t("backupJobs.copyTo")}</legend>
            <Field
              id="job-copy-store"
              label={t("backupJobs.copyStore")}
              error={errors.copyStore}
              help={t("backupJobs.copyHint")}
            >
              {(a11y) => (
                <NativeSelect
                  id="job-copy-store"
                  className="w-full"
                  value={form.copyStore}
                  onChange={(e) => change({ copyStore: e.target.value })}
                  {...a11y}
                >
                  <NativeSelectOption value="">{t("backupJobs.noCopy")}</NativeSelectOption>
                  {copyStores
                    .filter((s) => s !== form.store)
                    .map((s) => (
                      <NativeSelectOption key={s} value={s}>
                        {s}
                      </NativeSelectOption>
                    ))}
                </NativeSelect>
              )}
            </Field>
            {form.copyStore !== "" && (
              <>
                <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
                  {KEEP_UNITS.map((unit) => (
                    <div key={unit} className="flex flex-col gap-1.5">
                      <Label htmlFor={`job-copy-keep-${unit}`}>
                        {t("backupJobs.copyKeepLabel", { unit: t(`backupJobs.keepLabel.${unit}`) })}
                      </Label>
                      <Input
                        id={`job-copy-keep-${unit}`}
                        inputMode="numeric"
                        placeholder={form.keep[unit] || "0"}
                        value={form.copyKeep[unit]}
                        aria-invalid={errors.copyKeep ? true : undefined}
                        onChange={(e) =>
                          change({ copyKeep: { ...form.copyKeep, [unit]: e.target.value } })
                        }
                      />
                    </div>
                  ))}
                </div>
                {errors.copyKeep ? (
                  <p className="text-xs text-destructive">{t(errors.copyKeep)}</p>
                ) : (
                  <p className="text-xs text-muted-foreground">{t("backupJobs.copyKeepHint")}</p>
                )}
              </>
            )}
          </fieldset>
        )}
        <RemoteTargetFields
          id="job-replicate"
          label={t("backupJobs.replicateLabel")}
          none={t("backupJobs.noReplicate")}
          help={t(
            form.targetKind === "store"
              ? "backupJobs.replicateStoreHint"
              : "backupJobs.replicateHint",
          )}
          kind={form.targetKind === "store" ? "store" : "pool"}
          fingerprint={storeFingerprint}
          value={{ remote: form.replicateRemote, pool: form.replicatePool }}
          errors={{ pool: errors.replicatePool }}
          onChange={(target) => {
            setReplicateKind(form.targetKind);
            change({ replicateRemote: target.remote, replicatePool: target.pool });
          }}
        />
      </FormSection>
      <div className="flex items-center gap-2">
        <Checkbox
          id="job-enabled"
          checked={form.enabled}
          onCheckedChange={(on) => change({ enabled: on === true })}
        />
        <Label htmlFor="job-enabled">{t("backupJobs.enabled")}</Label>
      </div>
    </CreateSheet>
  );
}
