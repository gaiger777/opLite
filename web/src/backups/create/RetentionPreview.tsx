// 백업 보관 미리보기(계획 120 §1): 작성기 rail의 "미리보기" 칸. 서버 `POST /backup-jobs/-preview`가 리더의 보존 정리와 같은
// 함수로 앞으로 90일의 백업을 모의로 만들고 지운 결과를 달력(주 × 요일, 이 브라우저 날짜)과 문장으로 보인다. 화면은 판단하지
// 않는다 — 날짜 칸에 나누어 칠하기만.
import type { TFunction } from "i18next";

import type { components } from "@/api/schema";
import { hourMinute, type JobValues } from "@/backups/create/job";
import { specOf } from "@/backups/jobs";
import { formatBytes } from "@/lib/format";
import { cn } from "@/lib/utils";

export type PreviewRequest = components["schemas"]["BackupJobPreviewRequest"];
export type Preview = components["schemas"]["BackupJobPreview"];
type Run = components["schemas"]["PreviewRun"];

const DAY_MS = 86_400_000;

const whole = (n: number) => Number.isInteger(n) && n >= 0;

/** 미리보기 본문: 시각·보존 칸이 바른 값일 때만(이름·풀은 없어도 된다). VM 고르기가 성립하면 VM 수·크기 추정도 묻는다. */
export function previewBody(v: JobValues, offset: number): PreviewRequest | null {
  if (!hourMinute(v.at)) {
    return null;
  }
  const spec = specOf(v, offset);
  const keeps = [spec.keep, spec.copy_to?.keep].filter((k) => k !== undefined);
  if (keeps.some((k) => !Object.values(k).every((n) => whole(n ?? 0)))) {
    return null;
  }
  const fullEvery = spec.full_every ?? 0;
  if (!whole(fullEvery)) {
    return null;
  }
  const vms = spec.vms;
  const picks =
    "all" in vms ||
    ("names" in vms && (vms.names ?? []).length > 0) ||
    ("labels" in vms && Object.keys(vms.labels ?? {}).length > 0);
  return {
    schedule: spec.schedule,
    keep: spec.keep,
    ...(fullEvery > 0 && { full_every: fullEvery }),
    ...(spec.copy_to && { copy_to: spec.copy_to }),
    ...(picks && { vms }),
  };
}

/** 이 브라우저 날짜의 자정(ms) */
function dayStart(ms: number): number {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

type Cell = "kept" | "dropped" | "none";

/** 날마다 그날 만든 백업의 운명: 하나라도 끝까지 남으면 "남음", 만들었다 지우면 "지움" */
function cells(runs: readonly Run[]): Map<number, { state: Cell; full: boolean; lived: number }> {
  const out = new Map<number, { state: Cell; full: boolean; lived: number }>();
  for (const r of runs) {
    const day = dayStart(r.at * 1000);
    const lived = r.deleted_at === undefined ? -1 : Math.round((r.deleted_at - r.at) / 86400);
    const prev = out.get(day);
    const state: Cell = r.deleted_at === undefined ? "kept" : "dropped";
    if (!prev || state === "kept") {
      out.set(day, { state, full: r.full || (prev?.full ?? false), lived });
    }
  }
  return out;
}

const TONE: Record<Cell, string> = {
  kept: "bg-brand",
  dropped: "bg-muted-foreground/35",
  none: "bg-muted",
};

/** rail 안 달력과 문장 */
export function RetentionPreview({
  t,
  preview,
  language,
}: {
  t: TFunction;
  preview: Preview;
  language: string;
}) {
  const days = cells(preview.runs);
  const first = dayStart(preview.from * 1000);
  const last = dayStart(preview.to * 1000);
  // 월요일부터 한 주
  const monday = first - ((new Date(first).getDay() + 6) % 7) * DAY_MS;
  const weeks: number[][] = [];
  for (let w = monday; w <= last; w += 7 * DAY_MS) {
    weeks.push(Array.from({ length: 7 }, (_, i) => dayStart(w + i * DAY_MS + DAY_MS / 2)));
  }
  const kept = preview.runs.filter((r) => r.deleted_at === undefined);
  const oldest = kept.length > 0 ? Math.min(...kept.map((r) => r.at)) : undefined;
  const span = oldest === undefined ? 0 : Math.round((preview.to - oldest) / 86400);
  const dateText = (ms: number) =>
    new Date(ms).toLocaleDateString(language, { month: "short", day: "numeric" });
  const copiesKept = (preview.copies ?? []).filter((r) => r.deleted_at === undefined).length;
  const vms = preview.vms;
  return (
    <div className="flex flex-col gap-2" data-retention-preview>
      <p className="text-sm">
        {preview.runs.length === 0
          ? t("protectCreate.job.preview.none")
          : t("protectCreate.job.preview.sentence", {
              runs: preview.runs.length,
              kept: preview.kept,
              days: Math.round((preview.to - preview.from) / 86400),
              span,
            })}
      </p>
      {vms !== undefined && vms > 0 && (
        <p className="text-xs text-muted-foreground">
          {preview.estimate
            ? t("protectCreate.job.preview.estimate", {
                count: vms,
                total: vms * preview.kept,
                bytes: formatBytes(preview.estimate.bytes),
                sized: preview.estimate.sized_vms,
              })
            : t("protectCreate.job.preview.noSize", { count: vms, total: vms * preview.kept })}
        </p>
      )}
      {(preview.copies ?? []).length > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("protectCreate.job.preview.copies", { kept: copiesKept })}
        </p>
      )}
      <div
        role="img"
        aria-label={t("protectCreate.job.preview.calendar", {
          from: dateText(first),
          to: dateText(last),
        })}
        className="flex gap-[3px] overflow-x-auto"
      >
        {weeks.map((week) => (
          <div key={week[0]} className="flex flex-col gap-[3px]">
            {week.map((day) => {
              const c = days.get(day);
              const out = day < first || day > last;
              const state: Cell = c?.state ?? "none";
              const title = out
                ? undefined
                : `${dateText(day)} · ${
                    c === undefined
                      ? t("protectCreate.job.preview.noRun")
                      : c.state === "kept"
                        ? t("protectCreate.job.preview.keptCell")
                        : t("protectCreate.job.preview.droppedCell", { days: c.lived })
                  }${c?.full && preview.runs.some((r) => !r.full) ? ` · ${t("protectCreate.job.preview.full")}` : ""}`;
              return (
                <span
                  key={day}
                  title={title}
                  data-cell={out ? "out" : state}
                  className={cn(
                    "size-2.5 rounded-[2px]",
                    out ? "bg-transparent" : TONE[state],
                    c?.full && preview.runs.some((r) => !r.full) && "ring-1 ring-foreground/60",
                  )}
                />
              );
            })}
          </div>
        ))}
      </div>
      <ul className="flex flex-wrap gap-x-3 gap-y-0.5 text-xs text-muted-foreground">
        <li className="flex items-center gap-1">
          <span className={cn("size-2.5 rounded-[2px]", TONE.kept)} />
          {t("protectCreate.job.preview.legendKept", { date: dateText(last) })}
        </li>
        <li className="flex items-center gap-1">
          <span className={cn("size-2.5 rounded-[2px]", TONE.dropped)} />
          {t("protectCreate.job.preview.legendDropped")}
        </li>
        {preview.runs.some((r) => !r.full) && (
          <li className="flex items-center gap-1">
            <span className="size-2.5 rounded-[2px] ring-1 ring-foreground/60" />
            {t("protectCreate.job.preview.full")}
          </li>
        )}
      </ul>
    </div>
  );
}
