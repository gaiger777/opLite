import { Pencil, Play, Plus, Trash2 } from "lucide-react";
import { type RefObject, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { RowConfigMenu } from "@/declarative/ConfigMenu";
import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { BackupJob } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { backupPools } from "@/backups/backups";
import {
  checkForm,
  emptyForm,
  formatUtc,
  formOf,
  type JobForm,
  KEEP_UNITS,
  keepParts,
  patchOf,
  specOf,
  WEEKDAYS,
} from "@/backups/jobs";
import { RemoteTargetFields } from "@/backups/RemoteTargetFields";
import { useBackupStores } from "@/backupStores/stores";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { CreateSheet, FormSection } from "@/components/CreateSheet";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { TableMessage } from "@/components/TableMessage";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam } from "@/lib/createParam";

/** 백업 작업: 목록과 만들기·바꾸기·지우기·지금 실행. 시각은 모두 UTC다(작업 일정이 UTC다). */
export function BackupJobsPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const jobs = useList("backup-job");
  const pools = useList("storage-pool");
  // 만들기는 `null`, 바꾸기는 그 작업
  const [editing, setEditing] = useState<BackupJob | null | undefined>(undefined);
  const [deleting, setDeleting] = useState<BackupJob | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const opener = useRef<HTMLElement | null>(null);
  const write = perms.can("write", "backup-job");
  useCreateParam(() => setEditing(null), write, pools.isSuccess && jobs.isSuccess);
  const list = [...(jobs.data ?? [])].sort((a, b) => a.name.localeCompare(b.name));

  async function run(job: BackupJob) {
    try {
      await call(api.POST("/backup-jobs/{key}/run", { params: { path: { key: job.id } } }));
      toast.success(t("backupJobs.runRequested", { name: job.name }));
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  }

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
              <Button
                disabled={!pools.isSuccess || !jobs.isSuccess}
                onClick={(e) => {
                  opener.current = e.currentTarget;
                  setEditing(null);
                }}
              >
                <Plus />
                {t("backupJobs.createTitle")}
              </Button>
            </div>
          )
        }
      />
      {jobs.isSuccess && list.length === 0 ? (
        <EmptyState
          title={t("backupJobs.empty")}
          description={t("help.backupJobs.empty")}
          diagram="backupChain"
          help="backupJobs.page"
          action={
            write && (
              <Button
                disabled={!pools.isSuccess}
                onClick={(e) => {
                  opener.current = e.currentTarget;
                  setEditing(null);
                }}
              >
                <Plus />
                {t("backupJobs.createTitle")}
              </Button>
            )
          }
        />
      ) : (
        <Table aria-labelledby="backup-jobs-title">
          <TableHeader>
            <TableRow>
              <TableHead>{t("common.name")}</TableHead>
              <TableHead>{t("backupJobs.vms")}</TableHead>
              <TableHead>{t("backups.target")}</TableHead>
              <TableHead>{t("backupJobs.schedule")}</TableHead>
              <TableHead>{t("backupJobs.keep")}</TableHead>
              <TableHead>{t("backupJobs.replicate")}</TableHead>
              <TableHead>{t("common.state")}</TableHead>
              <TableHead>{t("backupJobs.nextRun")}</TableHead>
              <TableHead>{t("backupJobs.lastRun")}</TableHead>
              {write && (
                <TableHead>
                  <span className="sr-only">{t("vms.actions")}</span>
                </TableHead>
              )}
            </TableRow>
          </TableHeader>
          <TableBody>
            {list.length === 0 && (
              <TableMessage colSpan={write ? 10 : 9} query={jobs} empty={t("backupJobs.empty")} />
            )}
            {list.map((job) => {
              const { vms, schedule, enabled, replicate, full_every: fullEvery = 0 } = job.spec;
              const { run: running, last_run: last, next_run: next, errors } = job.status;
              const days = schedule.days ?? [];
              const keep = keepParts(job.spec.keep);
              return (
                <TableRow key={job.id}>
                  <TableCell className="font-medium">{job.name}</TableCell>
                  <TableCell>
                    {"all" in vms ? (
                      t("backupJobs.targets.all")
                    ) : "names" in vms ? (
                      vms.names.join(", ")
                    ) : (
                      <span className="font-mono text-xs">
                        {Object.entries(vms.labels)
                          .map(([k, v]) => `${k}=${v}`)
                          .join(", ")}
                      </span>
                    )}
                  </TableCell>
                  <TableCell>
                    {job.spec.store ? (
                      <span className="flex flex-col">
                        <span>{job.spec.store}</span>
                        <span className="text-xs text-muted-foreground">
                          {t("backups.storeTarget")}
                        </span>
                        {/* 다른 저장소로 보내는 복사본(계획 68 §12.5) */}
                        {job.spec.copy_to && (
                          <span className="text-xs text-muted-foreground">
                            {t("backupJobs.copiesTo", { store: job.spec.copy_to.store })}
                          </span>
                        )}
                      </span>
                    ) : (
                      job.spec.pool
                    )}
                  </TableCell>
                  <TableCell>
                    {days.length === 0
                      ? t("backupJobs.everyDay")
                      : days.map((d) => t(`backupJobs.day.${d}`)).join(", ")}{" "}
                    {schedule.at}
                    {fullEvery > 0 && (
                      <div className="text-xs text-muted-foreground">
                        {t("backupJobs.fullEveryShort", { count: fullEvery })}
                      </div>
                    )}
                  </TableCell>
                  <TableCell>
                    {keep.length === 0
                      ? t("backupJobs.keepAll")
                      : keep.map(([unit, n]) => t(`backupJobs.keepUnit.${unit}`, { n })).join(", ")}
                  </TableCell>
                  <TableCell>
                    {replicate ? `${replicate.remote} / ${replicate.pool}` : "—"}
                  </TableCell>
                  <TableCell>
                    {running ? (
                      <>
                        <Badge>{t("backupJobs.state.running")}</Badge>
                        <div className="text-xs text-muted-foreground">
                          {t("backupJobs.waiting", { count: running.queue?.length ?? 0 })}
                        </div>
                      </>
                    ) : (
                      <Badge variant={enabled ? "secondary" : "outline"}>
                        {t(enabled ? "backupJobs.state.enabled" : "backupJobs.state.disabled")}
                      </Badge>
                    )}
                  </TableCell>
                  <TableCell>{enabled && next !== null ? formatUtc(next) : "—"}</TableCell>
                  <TableCell>
                    {last ? (
                      <>
                        {formatUtc(last.finished_at)}
                        <div className="text-xs text-muted-foreground">
                          {t("backupJobs.result", { ok: last.ok, failed: last.failed })}
                        </div>
                      </>
                    ) : (
                      "—"
                    )}
                    {/* 마지막(또는 진행 중인) 실행에서 백업하지 못한 VM */}
                    {errors.length > 0 && (
                      <ul className="max-w-xs text-xs whitespace-normal break-words text-destructive">
                        {errors.map((e) => (
                          <li key={e.vm}>
                            {e.vm}: {e.error}
                          </li>
                        ))}
                      </ul>
                    )}
                  </TableCell>
                  {write && (
                    <TableCell className="text-right whitespace-nowrap">
                      <Button
                        variant="outline"
                        size="sm"
                        aria-label={t("backupJobs.runNamed", { name: job.name })}
                        // 서버는 진행 중이거나 꺼 둔 작업을 거절한다.
                        disabled={running !== null || !enabled}
                        onClick={() => void run(job)}
                      >
                        <Play />
                        {t("backupJobs.runNow")}
                      </Button>
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        className="ml-2"
                        aria-label={t("backupJobs.editNamed", { name: job.name })}
                        onClick={(e) => {
                          opener.current = e.currentTarget;
                          setEditing(job);
                        }}
                      >
                        <Pencil />
                      </Button>
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        aria-label={t("backupJobs.deleteNamed", { name: job.name })}
                        onClick={(e) => {
                          opener.current = e.currentTarget;
                          setDeleting(job);
                          setDeleteOpen(true);
                        }}
                      >
                        <Trash2 />
                      </Button>
                      <RowConfigMenu target={{ kind: "backup-job", id: job.id, name: job.name }} />
                    </TableCell>
                  )}
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      )}
      {editing !== undefined && (
        <JobDialog
          job={editing}
          taken={(jobs.data ?? []).map((j) => j.name)}
          returnFocus={opener}
          onClose={() => setEditing(undefined)}
        />
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener}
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
    job ? formOf(job) : emptyForm(pools[0] ?? "", stores[0] ?? ""),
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
  const unchanged = job !== null && Object.keys(patchOf(job, specOf(form))).length === 0;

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
          body: patchOf(job, specOf(form)),
        }),
      );
      toast.success(t("backupJobs.saved", { name: job.name }));
    } else {
      await call(api.POST("/backup-jobs", { body: { name: form.name, spec: specOf(form) } }));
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
          label={t("backupJobs.at")}
          error={errors.at}
          help={t("backupJobs.atHint")}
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
