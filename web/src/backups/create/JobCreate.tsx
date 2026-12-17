// 백업 일정 작성기 서랍(만들기 개편 CX-6, 설계 §11): [무엇: 모두 / VM 여럿 / 레이블] → [어디로: 백업 풀·저장소(여유 가장 큼 자동,
// 없으면 창 안 백업 풀 빠른 카드)] → [언제: 주간 시각표(조용한 시각 자동)] → [얼마나: 보존 칩 + 직접] · [복사·원격 복제] · [이름]·[방식].
// 만들기와 고치기가 같은 작성기다. 값 꼴·검사·요청은 지금 폼 그대로(`jobs.ts`의 `JobForm`·`checkForm`·`specOf`·`patchOf` — 바이트
// 같음). 시각은 이 브라우저 시간대로 고르고 UTC로 보낸다(서랍을 연 때의 시간대 하나로).
import { type ReactNode, useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { BackupJob, StoragePool, Weekday } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { backupPools } from "@/backups/backups";
import {
  bestTarget,
  editJob,
  hourMinute,
  initialJob,
  jobFrom,
  jobProblems,
  type JobValues,
  type JobWorld,
  KEEP_CHOICES,
  type KeepUnit,
  otherTimes,
  PRESETS,
  RECOMMENDED_KEEP,
  sameKeep,
  withAutoName,
  withMinute,
} from "@/backups/create/job";
import {
  type Preview,
  type PreviewRequest,
  previewBody,
  RetentionPreview,
} from "@/backups/create/RetentionPreview";
import { WEEK_STYLE, WeekGrid } from "@/backups/create/WeekGrid";
import {
  type BackupJobPatch,
  browserOffset,
  checkForm,
  KEEP_UNITS,
  observesDst,
  offsetName,
  patchOf,
  shiftSchedule,
  specOf,
} from "@/backups/jobs";
import { RemoteTargetFields } from "@/backups/RemoteTargetFields";
import { useBackupStores } from "@/backupStores/stores";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceList, MultiPick, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import { takeDraft } from "@/composer/draft";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import { usePhone } from "@/composer/useNarrow";
import { formatBytes } from "@/lib/format";
import type { CreateParams } from "@/lib/createParam";
import { settled } from "@/networks/create/common";
import { BackupPoolCard } from "@/storage/create/BackupPoolCard";
import { poolCapacity } from "@/storage/pools";

type Ctx = CreateCtx<JobWorld>;
type P = PickerProps<JobValues, JobWorld>;
type JobRequest = { name: string; spec: BackupJob["spec"] } | BackupJobPatch;

const MINUTES = Array.from({ length: 12 }, (_, i) => i * 5);
const two = (n: number) => String(n).padStart(2, "0");

/** 창 안 칸의 오류(지금 폼 검사 — 만들기를 누르기 전에는 빈 칸의 것을 감춘다) */
function fieldErrors(v: JobValues, w: JobWorld, tried = false) {
  const errors = checkForm(v, w.job ? null : w.jobs.map((j) => j.name));
  if (!tried && v.name.trim() === "") {
    delete errors.name;
  }
  return errors;
}

/** 작은 폼: 값을 창 안에 들고 있다가 Enter·"적용"으로 넣는다(Esc로 닫으면 버림) */
function Draft({
  p,
  children,
  onApply,
}: {
  p: P;
  children(d: JobValues, set: (patch: Partial<JobValues>) => void): ReactNode;
  onApply?(d: JobValues): JobValues;
}) {
  const [d, setD] = useState(p.v);
  return (
    <PickerForm onApply={() => p.choose(onApply ? onApply(d) : d)}>
      {children(d, (patch) => setD((x) => ({ ...x, ...patch })))}
    </PickerForm>
  );
}

function daysText(t: TFunction, days: readonly Weekday[]) {
  return days.length === 0
    ? t("backupJobs.everyDay")
    : days.map((d) => t(`backupJobs.day.${d}`)).join(", ");
}

function keepText(t: TFunction, keep: Record<KeepUnit, string>) {
  const parts = KEEP_UNITS.filter((u) => Number(keep[u].trim() || "0") > 0).map((u) =>
    t(`backupJobs.keepUnit.${u}`, { n: Number(keep[u].trim()) }),
  );
  return parts.length === 0 ? t("backupJobs.keepAll") : parts.join(", ");
}

function whatText(t: TFunction, v: JobValues) {
  return v.target === "all"
    ? t("backupJobs.targets.all")
    : v.target === "names"
      ? v.names.trim()
      : v.labels.trim();
}

// ---- 고르기 창 ----

function WhatPicker({ v, ctx, set, choose, tried }: P) {
  const { t } = useTranslation();
  const w = ctx.world;
  const errors = fieldErrors(v, w, tried);
  const chosen = v.names
    .split(",")
    .map((n) => n.trim())
    .filter(Boolean);
  const names = [...new Set([...w.vms.map((x) => x.name).sort(), ...chosen])];
  const labelPairs = [
    ...new Set(
      w.vms.flatMap((x) => Object.entries(x.labels ?? {}).map(([k, val]) => `${k}=${val}`)),
    ),
  ].sort();
  const mode = (target: JobValues["target"]) => withAutoName({ ...v, target }, w);
  return (
    <div id="job-what" tabIndex={-1} className="flex flex-col gap-3 outline-none">
      <ChoiceList
        label={t("protectCreate.backupJobs.target")}
        choices={(["all", "names", "labels"] as const).map((target) => ({
          id: target,
          label: t(`protectCreate.backupJobs.targets.${target}`),
          detail: t(`protectCreate.job.targetLine.${target}`),
          current: v.target === target,
          onChoose: () => (target === "all" ? choose(mode("all")) : set(mode(target))),
        }))}
      />
      {v.target === "names" && (
        <>
          <MultiPick
            label={t("protectCreate.backupJobs.names")}
            focus={false}
            items={names.map((name) => ({ id: name, label: name }))}
            value={chosen}
            onChange={(next) => set(withAutoName({ ...v, names: next.join(", ") }, w))}
          />
          {(tried || chosen.length > 0) && errors.names && (
            <p className="text-xs text-destructive">{t(errors.names)}</p>
          )}
        </>
      )}
      {v.target === "labels" && (
        <Draft p={{ v, ctx, set, choose, close: () => {} }} onApply={(d) => withAutoName(d, w)}>
          {(d, change) => (
            <>
              <Field
                id="job-labels"
                label={t("protectCreate.backupJobs.labels")}
                error={
                  tried || d.labels.trim() !== ""
                    ? checkForm({ ...d, target: "labels" }, null).labels
                    : undefined
                }
                help={t("protectCreate.backupJobs.labelsHint")}
              >
                {(a11y) => (
                  <Input
                    id="job-labels"
                    list="job-label-pairs"
                    placeholder="tier=prod"
                    autoComplete="off"
                    value={d.labels}
                    onChange={(e) => change({ labels: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              <datalist id="job-label-pairs">
                {labelPairs.map((x) => (
                  <option key={x} value={x} />
                ))}
              </datalist>
            </>
          )}
        </Draft>
      )}
    </div>
  );
}

function WherePicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const w = ctx.world;
  const pools = backupPools(w.pools).map((p) => p.name);
  const jobPool = w.job?.spec.pool;
  if (jobPool && !pools.includes(jobPool)) {
    pools.unshift(jobPool);
  }
  const stores = w.stores.map((s) => s.name);
  const jobStore = w.job?.spec.store;
  if (jobStore && !stores.includes(jobStore)) {
    stores.unshift(jobStore);
  }
  const free = (name: string) => {
    const p = w.pools.find((x) => x.name === name);
    if (!p) {
      return undefined;
    }
    const best = poolCapacity(p as StoragePool, [...w.nodes]).reduce<number | null>(
      (m, c) => (m === null || c.free > m ? c.free : m),
      null,
    );
    return best === null ? undefined : t("protectCreate.free", { size: formatBytes(best) });
  };
  const pick = (kind: "pool" | "store", name: string) => {
    // 복제 대상은 풀 작업이면 원격 풀, 저장소 작업이면 원격 저장소 — 종류가 바뀌면 다시 고른다(지금 폼 규칙)
    const replicate = kind === v.targetKind ? {} : { replicatePool: "" };
    choose(
      kind === "store"
        ? { ...v, targetKind: "store", store: name, ...replicate, targetAuto: false }
        : { ...v, targetKind: "pool", pool: name, copyStore: "", ...replicate, targetAuto: false },
    );
  };
  return (
    <div id="job-where" tabIndex={-1} className="flex flex-col gap-3 outline-none">
      {pools.length + stores.length > 0 ? (
        <ChoiceList
          label={t("backups.target")}
          choices={[
            ...pools.map((name) => ({
              id: `pool:${name}`,
              label: name,
              detail: free(name),
              group: stores.length > 0 ? t("protectCreate.backups.poolsGroup") : undefined,
              current: v.targetKind === "pool" && v.pool === name,
              onChoose: () => pick("pool", name),
            })),
            ...stores.map((name) => {
              const store = w.allStores.find((s) => s.name === name);
              return {
                id: `store:${name}`,
                label: name,
                detail: store?.spec.encryption ? t("protectCreate.encrypted") : undefined,
                group: t("protectCreate.backups.storesGroup"),
                current: v.targetKind === "store" && v.store === name,
                onChoose: () => pick("store", name),
              };
            }),
          ]}
        />
      ) : (
        <p role="alert" className="text-sm text-muted-foreground">
          {t("backups.noPools")}
        </p>
      )}
      {pools.length + stores.length === 0 && ctx.perms.has("cluster.admin") && (
        <BackupPoolCard taken={w.pools.map((p) => p.name)} onMade={(pool) => pick("pool", pool)} />
      )}
      <p className="text-xs text-muted-foreground">{t("protectCreate.backups.targetHint")}</p>
    </div>
  );
}

function WhenPicker({ v, ctx, set }: P) {
  const { t } = useTranslation();
  const w = ctx.world;
  const zone = offsetName(w.offset);
  const hm = hourMinute(v.at);
  const utc = shiftSchedule(v.at, v.days, -w.offset);
  const change = (next: { at: string; days: Weekday[] }) => set({ ...v, ...next, atWhy: null });
  // 휴대폰 폭에서는 시각표가 돌아간다(요일이 열) — 끄는 방향 글도 따라 바꾼다
  const phone = usePhone();
  return (
    <div className="flex flex-col gap-3">
      <style>{WEEK_STYLE}</style>
      <WeekGrid
        id="job-when"
        label={t("protectCreate.job.grid", { zone })}
        at={v.at}
        days={v.days}
        busy={otherTimes(w)}
        onChange={change}
      />
      <p id="job-when-hint" className="text-xs text-muted-foreground">
        {t(phone ? "protectCreate.job.gridHintPhone" : "protectCreate.job.gridHint")}
      </p>
      <div className="flex flex-wrap items-end gap-3">
        <Field id="job-minute" label={t("protectCreate.job.minute")}>
          {(a11y) => (
            <NativeSelect
              id="job-minute"
              value={String(hm?.[1] ?? 0)}
              disabled={!hm}
              onChange={(e) =>
                change({ at: withMinute(v.at, Number(e.target.value)), days: v.days })
              }
              {...a11y}
            >
              {[...new Set([...MINUTES, hm?.[1] ?? 0])]
                .sort((a, b) => a - b)
                .map((m) => (
                  <NativeSelectOption key={m} value={String(m)}>
                    :{two(m)}
                  </NativeSelectOption>
                ))}
            </NativeSelect>
          )}
        </Field>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={v.days.length === 0}
          onClick={() => change({ at: v.at, days: [] })}
        >
          {t("backupJobs.everyDay")}
        </Button>
      </div>
      {hm && (
        <p className="text-xs text-muted-foreground">
          {w.offset !== 0
            ? `${t("protectCreate.backupJobs.atUtc", { days: daysText(t, utc.days), at: utc.at })}${observesDst() ? ` ${t("backupJobs.dstNote")}` : ""}`
            : t("protectCreate.job.quietHint")}
        </p>
      )}
    </div>
  );
}

function KeepInputs({
  prefix,
  keep,
  placeholder,
  label,
  invalid,
  onChange,
}: {
  prefix: string;
  keep: Record<KeepUnit, string>;
  placeholder?: Record<KeepUnit, string>;
  label(unit: KeepUnit): string;
  invalid: boolean;
  onChange(keep: Record<KeepUnit, string>): void;
}) {
  return (
    <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
      {KEEP_UNITS.map((unit) => (
        <div key={unit} className="flex flex-col gap-1.5">
          <Label htmlFor={`${prefix}-${unit}`}>{label(unit)}</Label>
          <Input
            id={`${prefix}-${unit}`}
            inputMode="numeric"
            placeholder={placeholder?.[unit] || "0"}
            value={keep[unit]}
            aria-invalid={invalid || undefined}
            onChange={(e) => onChange({ ...keep, [unit]: e.target.value })}
          />
        </div>
      ))}
    </div>
  );
}

function KeepPicker(p: P) {
  const { t } = useTranslation();
  const { v, choose } = p;
  return (
    <div className="flex flex-col gap-3">
      <ChoiceList
        label={t("backupJobs.retention")}
        choices={KEEP_CHOICES.map((c) => ({
          id: c.id,
          label: t(`protectCreate.job.keepChoice.${c.id}`),
          detail: keepText(t, c.keep),
          current: sameKeep(v.keep, c.keep),
          onChoose: () => choose({ ...v, keep: { ...c.keep }, keepAuto: c.id === "recommended" }),
        }))}
      />
      <Draft p={p} onApply={(d) => ({ ...d, keepAuto: false })}>
        {(d, set) => {
          const error = checkForm(d, null).keep;
          return (
            <fieldset className="flex flex-col gap-1.5">
              <legend className="mb-1.5 text-sm font-medium">
                {t("protectCreate.job.keepOwn")}
              </legend>
              <KeepInputs
                prefix="job-keep"
                keep={d.keep}
                label={(u) => t(`backupJobs.keepLabel.${u}`)}
                invalid={!!error}
                onChange={(keep) => set({ keep })}
              />
              <p className={error ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
                {t(error ?? "protectCreate.backupJobs.retentionHint")}
              </p>
            </fieldset>
          );
        }}
      </Draft>
    </div>
  );
}

function CopyPicker(p: P) {
  const { t } = useTranslation();
  const w = p.ctx.world;
  const stores = w.stores.map((s) => s.name);
  const jobCopy = w.job?.spec.copy_to?.store;
  const copyStores = jobCopy && !stores.includes(jobCopy) ? [...stores, jobCopy] : stores;
  return (
    <Draft p={p}>
      {(d, set) => {
        const errors = checkForm(d, null);
        const fingerprint =
          d.targetKind === "store"
            ? (w.allStores.find((s) => s.name === d.store)?.spec.encryption?.fingerprint ?? null)
            : undefined;
        return (
          <>
            {d.targetKind === "store" && copyStores.some((s) => s !== d.store) && (
              <fieldset className="flex flex-col gap-1.5">
                <legend className="mb-1.5 text-sm font-medium">
                  {t("protectCreate.backupJobs.copyTo")}
                </legend>
                <Field
                  id="job-copy-store"
                  label={t("protectCreate.backupJobs.copyStore")}
                  error={errors.copyStore}
                  help={t("protectCreate.backupJobs.copyHint")}
                >
                  {(a11y) => (
                    <NativeSelect
                      id="job-copy-store"
                      className="w-full"
                      value={d.copyStore}
                      onChange={(e) => set({ copyStore: e.target.value })}
                      {...a11y}
                    >
                      <NativeSelectOption value="">
                        {t("protectCreate.backupJobs.noCopy")}
                      </NativeSelectOption>
                      {copyStores
                        .filter((s) => s !== d.store)
                        .map((s) => (
                          <NativeSelectOption key={s} value={s}>
                            {s}
                          </NativeSelectOption>
                        ))}
                    </NativeSelect>
                  )}
                </Field>
                {d.copyStore !== "" && (
                  <>
                    <KeepInputs
                      prefix="job-copy-keep"
                      keep={d.copyKeep}
                      placeholder={d.keep}
                      label={(u) =>
                        t("protectCreate.backupJobs.copyKeepLabel", {
                          unit: t(`backupJobs.keepLabel.${u}`),
                        })
                      }
                      invalid={!!errors.copyKeep}
                      onChange={(copyKeep) => set({ copyKeep })}
                    />
                    <p
                      className={
                        errors.copyKeep
                          ? "text-xs text-destructive"
                          : "text-xs text-muted-foreground"
                      }
                    >
                      {t(errors.copyKeep ?? "protectCreate.backupJobs.copyKeepHint")}
                    </p>
                  </>
                )}
              </fieldset>
            )}
            <RemoteTargetFields
              id="job-replicate"
              label={t("protectCreate.backupJobs.replicateLabel")}
              none={t("protectCreate.backupJobs.noReplicate")}
              help={t(
                d.targetKind === "store"
                  ? "protectCreate.backupJobs.replicateStoreHint"
                  : "protectCreate.backupJobs.replicateHint",
              )}
              kind={d.targetKind === "store" ? "store" : "pool"}
              fingerprint={fingerprint}
              value={{ remote: d.replicateRemote, pool: d.replicatePool }}
              errors={{
                pool: p.tried ? errors.replicatePool : undefined,
              }}
              onChange={(target) =>
                set({ replicateRemote: target.remote, replicatePool: target.pool })
              }
            />
          </>
        );
      }}
    </Draft>
  );
}

function ModePicker(p: P) {
  const { t } = useTranslation();
  return (
    <Draft p={p}>
      {(d, set) => (
        <>
          <Field
            id="job-full-every"
            label={t("protectCreate.backupJobs.fullEvery")}
            error={checkForm(d, null).fullEvery}
            help={t("protectCreate.backupJobs.fullEveryHint")}
            info="backupJobs.fullEvery"
          >
            {(a11y) => (
              <Input
                id="job-full-every"
                inputMode="numeric"
                placeholder="0"
                value={d.fullEvery}
                onChange={(e) => set({ fullEvery: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <div className="flex items-center gap-2">
            <Checkbox
              id="job-enabled"
              checked={d.enabled}
              onCheckedChange={(on) => set({ enabled: on === true })}
            />
            <Label htmlFor="job-enabled">{t("protectCreate.backupJobs.enabled")}</Label>
          </div>
        </>
      )}
    </Draft>
  );
}

function NamePicker(p: P) {
  const { t } = useTranslation();
  return (
    <Draft p={p} onApply={(d) => ({ ...d, nameAuto: d.nameAuto && d.name === p.v.name })}>
      {(d, set) => (
        <Field
          id="job-name"
          label={t("common.name")}
          error={fieldErrors(d, p.ctx.world, p.tried).name}
          help={t("help.backupJobs.name")}
        >
          {(a11y) => (
            <Input
              id="job-name"
              autoComplete="off"
              value={d.name}
              onChange={(e) => set({ name: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
    </Draft>
  );
}

// ---- 흐름 계약 ----

export function jobSpec(
  t: TFunction,
  job: BackupJob | null,
  start: (ctx: Ctx) => JobValues,
  language = "ko",
): ComposerSpec<JobValues, JobRequest, JobWorld, PreviewRequest, Preview> {
  const editing = job !== null;
  return {
    id: "backup-job",
    title: () =>
      editing
        ? t("protectCreate.backupJobs.editTitle", { name: job.name })
        : t("backupJobs.createTitle"),
    initial: start,
    cols: 2,
    panels: [
      {
        id: "what",
        title: t("protectCreate.job.what"),
        required: true,
        wide: true,
        at: { col: 1, row: 1 },
        summary: (v) => whatText(t, v),
        picker: (p) => <WhatPicker {...p} />,
      },
      {
        id: "where",
        title: t("protectCreate.job.where"),
        required: true,
        at: { col: 2, row: 1 },
        summary: (v) => {
          const name = v.targetKind === "store" ? v.store : v.pool;
          return (
            name && (v.targetKind === "store" ? t("protectCreate.job.inStore", { name }) : name)
          );
        },
        auto: (v, ctx) => {
          const best = v.targetAuto ? bestTarget(ctx.world) : null;
          return best ? t(`composer.why.${best.why}`) : null;
        },
        picker: (p) => <WherePicker {...p} />,
      },
      {
        id: "when",
        title: t("protectCreate.job.when"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
        summary: (v, ctx) =>
          hourMinute(v.at)
            ? `${daysText(t, v.days)} ${v.at} (${offsetName(ctx.world.offset)})`
            : "",
        auto: (v) => (v.atWhy ? t(`composer.why.${v.atWhy}`) : null),
        picker: (p) => <WhenPicker {...p} />,
      },
      {
        id: "keep",
        title: t("protectCreate.job.keep"),
        wide: true,
        at: { col: 2, row: 2 },
        summary: (v) => keepText(t, v.keep),
        auto: (v) =>
          v.keepAuto && sameKeep(v.keep, RECOMMENDED_KEEP) ? t("protectCreate.job.keepWhy") : null,
        picker: (p) => <KeepPicker {...p} />,
      },
      {
        id: "name",
        title: t("common.name"),
        required: true,
        visible: () => !editing,
        at: { col: 1, row: 3 },
        summary: (v) => v.name,
        auto: (v) => (v.nameAuto ? t("protectCreate.job.nameWhy") : null),
        picker: (p) => <NamePicker {...p} />,
      },
      {
        id: "copy",
        title: t("protectCreate.job.copy"),
        wide: true,
        at: { col: 2, row: 3 },
        summary: (v) =>
          [
            v.targetKind === "store" && v.copyStore
              ? t("backupJobs.copiesTo", { store: v.copyStore })
              : "",
            v.replicateRemote ? `${v.replicateRemote} / ${v.replicatePool || "…"}` : "",
          ]
            .filter(Boolean)
            .join(" · ") || t("protectCreate.job.noCopies"),
        picker: (p) => <CopyPicker {...p} />,
      },
      {
        id: "mode",
        title: t("protectCreate.job.mode"),
        wide: true,
        at: { col: 1, row: 4 },
        summary: (v) => {
          const every = Number(v.fullEvery.trim() || "0");
          return [
            every > 0
              ? t("backupJobs.fullEveryShort", { count: every })
              : t("protectCreate.job.alwaysFull"),
            v.enabled ? "" : t("backupJobs.state.disabled"),
          ]
            .filter(Boolean)
            .join(" · ");
        },
        picker: (p) => <ModePicker {...p} />,
      },
    ],
    links: [
      { from: "what", to: "where" },
      { from: "where", to: "when" },
      { from: "when", to: "keep" },
    ],
    problems: (v, ctx) => jobProblems(v, ctx.world),
    request: (v, ctx) => {
      const spec = specOf(v, ctx.world.offset);
      return job ? patchOf(job, spec) : { name: v.name, spec };
    },
    // 도우미 초안(CX-12): 만들기 본문을 고치기 값 꼴로(시각은 이 화면의 시간대로)
    fromRequest: (body, _v, ctx) => editJob(body as BackupJob, ctx.world.offset),
    submit: async (body) => {
      if (job) {
        // 바꾼 것이 없으면 보내지 않는다(옛 서랍은 저장 단추를 막았다)
        if (Object.keys(body).length > 0) {
          await call(
            api.PATCH("/backup-jobs/{key}", {
              params: { path: { key: job.id } },
              body: body as BackupJobPatch,
            }),
          );
          toast.success(t("protectCreate.backupJobs.saved", { name: job.name }));
        }
        return { name: job.name };
      }
      const req = body as { name: string; spec: BackupJob["spec"] };
      await call(api.POST("/backup-jobs", { body: req }));
      toast.success(t("protectCreate.backupJobs.created", { name: req.name }));
      return { name: req.name };
    },
    sentence: (v, ctx) =>
      t("protectCreate.job.sentence", {
        what: whatText(t, v) || "…",
        where: (v.targetKind === "store" ? v.store : v.pool) || "…",
        days: daysText(t, v.days),
        at: hourMinute(v.at) ? `${v.at} (${offsetName(ctx.world.offset)})` : "…",
        keep: keepText(t, v.keep),
      }),
    // 보관 미리보기(계획 120): 일정·보존만 있으면 묻는다(이름·풀이 비어도 — 브라우저 오류와 상관없이)
    serverCheck: {
      always: true,
      body: (v, ctx) => previewBody(v, ctx.world.offset),
      run: (body, signal) =>
        call(api.POST("/backup-jobs/-preview", { body, signal })) as Promise<Preview>,
      problems: () => [],
      view: (r) => <RetentionPreview t={t} preview={r} language={language} />,
    },
    presets: editing
      ? undefined
      : PRESETS.map((x) => ({
          id: x.id,
          label: t(`protectCreate.job.preset.${x.id}`),
          apply: (v: JobValues, ctx: Ctx) => x.apply(v, ctx.world),
        })),
  };
}

/**
 * 백업 일정 서랍(목록 화면이 늦게 받는다): 만들기(`job`이 null — `start`의 프리셋·비슷하게·초안)와 고치기. 목록을 다 읽은 뒤
 * 그린다(기본값을 셈하려고).
 */
export function JobCreate({
  job,
  start = {},
  onClose,
}: {
  job: BackupJob | null;
  start?: CreateParams;
  onClose(): void;
}) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const jobs = useList("backup-job");
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const vms = useList("vm");
  const readsStores = perms.reads("backup-store");
  const stores = useBackupStores(readsStores);
  // 서랍을 연 때의 시간대 하나로(고치는 사이 바뀌지 않게)
  const [offset] = useState(browserOffset);
  const ready =
    settled(jobs) && settled(pools) && settled(nodes) && settled(vms) && settled(stores);
  const all = stores.data ?? [];
  const world: JobWorld = {
    jobs: jobs.data ?? [],
    pools: pools.data ?? [],
    nodes: nodes.data ?? [],
    stores: all.filter((s) => s.status.phase === "ready" && !s.spec.read_only),
    allStores: all,
    vms: vms.data ?? [],
    job,
    offset,
  };
  const ctx: Ctx = { world, perms, folder: "", ready };
  const { preset, from, draft } = start;
  const spec = useMemo(
    () =>
      jobSpec(
        t,
        job,
        (c) => {
          if (job) {
            return editJob(job, c.world.offset);
          }
          const drafted = draft ? takeDraft<Partial<JobValues>>("backup-job", draft) : null;
          const source = from
            ? c.world.jobs.find((j) => j.id === from || j.name === from)
            : undefined;
          let v = source ? jobFrom(source, c.world) : initialJob(c.world);
          const chosen = PRESETS.find((x) => x.id === preset);
          if (chosen) {
            v = chosen.apply(v, c.world);
          }
          return drafted ? { ...v, ...drafted } : v;
        },
        i18n.language,
      ),
    // 문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language, job],
  );
  if (!ready) {
    return null;
  }
  return (
    <Composer
      spec={spec}
      ctx={ctx}
      as="sheet"
      edit={job !== null}
      onClose={onClose}
      draft={draft}
    />
  );
}
