// 백업 잠금·의심 표시(계획 78 §6): 표의 자물쇠·빨간 방패, 상세 서랍의 신호 그림, 잠금 늘리기·오탐 표시 대화상자.
import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { Lock, ShieldAlert } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { type List, listKey, useList } from "@/api/live";
import type { Backup } from "@/api/types";
import {
  aboutYears,
  activeLock,
  autoIncident,
  autoSuspect,
  type BackupLock,
  dateInput,
  DAY,
  type LockInput,
  lockUntil,
  manualUser,
  minLockDays,
  percent,
  policyDays,
  policyImpact,
  type PolicyTarget,
  type Suspicion,
} from "@/backups/locks";
import { ConfirmDialog, TypeToConfirm } from "@/components/ConfirmDialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { formatZoned, zoneName } from "@/lib/format";

/** 지금 시각(유닉스 초) */
export function nowSecs(): number {
  return Math.floor(Date.now() / 1000);
}

/** 응답으로 받은 백업을 실시간 목록 캐시에 넣는다(watch가 오기 전에도 화면이 바뀌게). */
function useStoreBackup() {
  const queryClient = useQueryClient();
  return (backup: Backup) =>
    queryClient.setQueryData<List<Backup>>(
      listKey("backup"),
      (list) =>
        list && {
          ...list,
          items: list.items.map((b) =>
            b.id === backup.id && backup.revision >= b.revision ? backup : b,
          ),
        },
    );
}

/** 잠금의 까닭: "저장소 정책 30일"·"손 잠금(admin)"·"자동 잠금(의심 백업 web-9 뒤)" */
export function useLockWhy() {
  const { t } = useTranslation();
  return (backup: Backup, lock: BackupLock) => {
    if (lock.source === "policy") {
      return t(backup.spec.store ? "backups.lock.why.store" : "backups.lock.why.pool", {
        count: policyDays(backup, lock) ?? 0,
      });
    }
    if (lock.source === "auto") {
      const incident = autoIncident(lock.reason);
      if (incident) {
        return t("backups.lock.why.autoIncident", { vm: incident });
      }
      const suspect = autoSuspect(lock.reason);
      return suspect
        ? t("backups.lock.why.auto", { backup: suspect })
        : t("backups.lock.why.autoPlain");
    }
    const user = manualUser(lock.reason);
    return user ? t("backups.lock.why.manual", { user }) : t("backups.lock.why.manualPlain");
  };
}

/** 잠금 끝 시각을 이 브라우저의 시간대로(시간대 이름과 함께 — 저장소 서랍·백업 서랍의 시각과 같은 꼴) */
export function useZoned() {
  const { i18n } = useTranslation();
  return (seconds: number) => formatZoned(new Date(seconds * 1000), i18n.language);
}

/** "잠김 ~ 2026. 12. 30. 오후 11:59 GMT+9 · 저장소 정책 30일" */
export function useLockText() {
  const { t } = useTranslation();
  const why = useLockWhy();
  const zoned = useZoned();
  return (backup: Backup, lock: BackupLock) =>
    t("backups.lock.until", { date: zoned(lock.until), why: why(backup, lock) });
}

/** 표 이름 옆 자물쇠(잠긴 동안만). 까닭은 툴팁과 화면 읽기용 글에 */
export function LockBadge({ backup, now }: { backup: Backup; now: number }) {
  const text = useLockText();
  const lock = activeLock(backup, now);
  if (!lock) {
    return null;
  }
  const title = text(backup, lock);
  return (
    <span
      data-lock={lock.source}
      className="ml-2 inline-flex items-center align-middle text-info-fg"
      title={title}
    >
      <Lock aria-hidden className="size-3.5" />
      <span className="sr-only">{title}</span>
    </span>
  );
}

/** 표 이름 옆 빨간 방패와 "의심"(오탐 표시 전까지) */
export function SuspectBadge({ backup }: { backup: Backup }) {
  const { t } = useTranslation();
  const s = backup.status.suspicion;
  if (!s || s.dismissed_at !== undefined) {
    return null;
  }
  return (
    <span
      data-suspect
      className="ml-2 inline-flex items-center gap-0.5 rounded bg-danger-soft px-1 align-middle text-xs font-medium text-danger-fg"
      title={suspicionText(t, s)}
    >
      <ShieldAlert aria-hidden className="size-3.5" />
      {t("backups.suspicion.badge")}
      <span className="sr-only">{`: ${suspicionText(t, s)}`}</span>
    </span>
  );
}

/** 의심 까닭을 이 언어로(서버 `reason`은 영어라 숫자로 다시 쓴다) */
export function suspicionText(t: TFunction, s: Suspicion): string {
  return t("backups.suspicion.reason", {
    change: percent(s.change),
    usualChange: percent(s.baseline_change),
    ratio: percent(s.ratio),
    usualRatio: percent(s.baseline_ratio),
  });
}

/** 막대 하나: 이번 값(채움)과 평소 값(세로 표시) */
function Meter({
  label,
  value,
  usual,
  text,
  usualText,
  hint,
}: {
  label: string;
  value: number;
  usual: number;
  text: string;
  usualText: string;
  hint: string;
}) {
  const clamp = (v: number) => `${Math.min(100, Math.max(0, v * 100))}%`;
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-baseline justify-between gap-2 text-sm">
        <span>{label}</span>
        <span className="tabular-nums">
          <span className="font-medium text-danger-fg">{text}</span>{" "}
          <span className="text-xs text-muted-foreground">{usualText}</span>
        </span>
      </div>
      <div
        role="img"
        aria-label={`${label}: ${text}, ${usualText}`}
        className="relative h-2.5 rounded-full bg-muted"
      >
        <div className="h-full rounded-full bg-danger" style={{ width: clamp(value) }} />
        <div
          aria-hidden
          className="absolute -top-1 h-4.5 w-0.5 rounded bg-foreground"
          style={{ left: clamp(usual) }}
        />
      </div>
      <p className="text-xs text-muted-foreground">{hint}</p>
    </div>
  );
}

/** 의심 신호 그림: 바뀐 비율·압축률 막대와 평소 값 */
export function SuspicionSignals({ suspicion }: { suspicion: Suspicion }) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-3">
      <Meter
        label={t("backups.suspicion.change")}
        value={suspicion.change}
        usual={suspicion.baseline_change}
        text={percent(suspicion.change)}
        usualText={t("backups.suspicion.usual", { value: percent(suspicion.baseline_change) })}
        hint={t("backups.suspicion.changeHint")}
      />
      <Meter
        label={t("backups.suspicion.ratio")}
        value={suspicion.ratio}
        usual={suspicion.baseline_ratio}
        text={percent(suspicion.ratio)}
        usualText={t("backups.suspicion.usual", { value: percent(suspicion.baseline_ratio) })}
        hint={t("backups.suspicion.ratioHint")}
      />
    </div>
  );
}

/**
 * 손 잠금 걸기·늘리기(`POST /backups/{key}/actions/lock`): 지금부터 날 수 또는 날짜. 잠금은 줄이거나 풀 수 없으므로 확인
 * 문구는 백업 이름이다. 지금 잠금(정책 포함)보다 짧은 값은 고를 수 없다.
 */
export function LockDialog({
  backup,
  open,
  onOpenChange,
}: {
  backup: Backup;
  open: boolean;
  onOpenChange(open: boolean): void;
}) {
  const api = useApi();
  const { t, i18n } = useTranslation();
  const store = useStoreBackup();
  const zoned = useZoned();
  const now = nowSecs();
  const current = activeLock(backup, now)?.until;
  const least = minLockDays(current, now);
  const [mode, setMode] = useState<LockInput["mode"]>("days");
  const [days, setDays] = useState(() => String(Math.max(least, 30)));
  const [date, setDate] = useState(() => dateInput(Math.max(current ?? now, now) + 30 * DAY));
  const input: LockInput = mode === "days" ? { mode, days } : { mode, date };
  const result = lockUntil(input, current, now);
  const error = "error" in result ? result.error : undefined;
  const until = "until" in result ? result.until : undefined;
  // 고른 기간이 1년을 넘으면 햇수를 함께, 경고 색으로(365와 3650을 헷갈리지 않게 — 리뷰 1 웹 작음 4)
  const years = until !== undefined ? aboutYears(Math.round((until - now) / DAY)) : undefined;
  // 확인 문구(백업 이름)는 고른 기간을 본 뒤 맨 아래에서 친다.
  const [typed, setTyped] = useState("");

  return (
    <ConfirmDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t(current ? "backups.lock.extendTitle" : "backups.lock.title", { name: backup.name })}
      description={t("backups.lock.description")}
      confirmLabel={t(current ? "backups.lock.extend" : "backups.lock.lock")}
      confirmDisabled={error !== undefined || typed !== backup.name}
      onConfirm={async () => {
        // 날 수는 서버 시계로 센다(브라우저 시계가 빠르면 3650일이 거절되던 것 — 리뷰 1 웹 중요 6). 날짜만 끝 시각을 보낸다.
        const body = mode === "days" ? { days: Number(days.trim()) } : { until };
        const locked = await call(
          api.POST("/backups/{key}/actions/lock", {
            params: { path: { key: backup.id } },
            body,
          }),
        );
        store(locked);
        toast.success(
          t("backups.lock.done", {
            name: backup.name,
            date: zoned(locked.status.lock?.until ?? 0),
          }),
        );
      }}
    >
      <p
        role="note"
        className="rounded-md border border-warning/40 bg-warning-soft px-3 py-2 text-sm text-warning-fg"
      >
        {t("backups.lock.warning")}
      </p>
      {current && (
        <p className="text-sm text-muted-foreground">
          {t("backups.lock.current", { date: zoned(current) })}
        </p>
      )}
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1 text-sm font-medium">{t("backups.lock.how")}</legend>
        <div className="flex flex-wrap gap-4">
          {(["days", "date"] as const).map((m) => (
            <div key={m} className="flex items-center gap-1.5">
              <input
                type="radio"
                id={`lock-mode-${m}`}
                name="lock-mode"
                checked={mode === m}
                onChange={() => setMode(m)}
                className="accent-primary"
              />
              <Label htmlFor={`lock-mode-${m}`}>{t(`backups.lock.mode.${m}`)}</Label>
            </div>
          ))}
        </div>
        {mode === "days" ? (
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="lock-days">{t("backups.lock.days")}</Label>
            <Input
              id="lock-days"
              type="number"
              inputMode="numeric"
              min={least}
              max={3650}
              value={days}
              aria-invalid={error ? true : undefined}
              aria-describedby="lock-hint"
              onChange={(e) => setDays(e.target.value)}
            />
          </div>
        ) : (
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="lock-date">
              {t("backups.lock.date", { zone: zoneName(new Date(), i18n.language) })}
            </Label>
            <Input
              id="lock-date"
              type="date"
              min={dateInput((current ?? now) + DAY)}
              value={date}
              aria-invalid={error ? true : undefined}
              aria-describedby="lock-hint"
              onChange={(e) => setDate(e.target.value)}
            />
          </div>
        )}
        {/* 입력 중 오류도 화면 읽기가 바로 읽는다(리뷰 1 웹 작음 5). */}
        <p
          id="lock-hint"
          aria-live="polite"
          className={
            error
              ? "text-sm text-destructive"
              : years !== undefined
                ? "text-sm font-medium text-warning-fg"
                : "text-sm font-medium"
          }
        >
          {error
            ? t(error, { days: least })
            : t(years !== undefined ? "backups.lock.resultYears" : "backups.lock.result", {
                date: zoned(until ?? 0),
                count: years,
              })}
        </p>
      </fieldset>
      <TypeToConfirm id="lock-confirm" expected={backup.name} value={typed} onChange={setTyped} />
    </ConfirmDialog>
  );
}

/** 오탐으로 표시(`POST /backups/{key}/actions/dismiss-suspicion`). 자동 잠금은 그대로 남는다. */
export function DismissDialog({
  backup,
  open,
  onOpenChange,
}: {
  backup: Backup;
  open: boolean;
  onOpenChange(open: boolean): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const store = useStoreBackup();
  return (
    <ConfirmDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t("backups.suspicion.dismissTitle", { name: backup.name })}
      description={t("backups.suspicion.dismissDescription")}
      confirmLabel={t("backups.suspicion.dismiss")}
      onConfirm={async () => {
        const dismissed = await call(
          api.POST("/backups/{key}/actions/dismiss-suspicion", {
            params: { path: { key: backup.id } },
          }),
        );
        store(dismissed);
        toast.success(t("backups.suspicion.dismissed", { name: backup.name }));
      }}
    />
  );
}

/**
 * 대상 잠금 정책(풀 `backup_lock_days`·저장소 `immutability`)을 켜거나 늘리기 전의 확인(계획 78 리뷰 1 웹 중요 1): 정책은 되돌릴
 * 수 없고 이미 있는 백업도 곧바로 잠기므로, 몇 개가 언제까지 잠기는지 숫자로 보이고 대상 이름을 치게 한다. 백업 목록을 읽지
 * 못하면 수는 빼고 경고만 보인다.
 */
export function PolicyConfirmDialog({
  target,
  days,
  open,
  onOpenChange,
  onConfirm,
}: {
  target: PolicyTarget;
  days: number;
  open: boolean;
  onOpenChange(open: boolean): void;
  onConfirm(): Promise<void>;
}) {
  const { t } = useTranslation();
  const zoned = useZoned();
  const backups = useList("backup").data;
  const impact = backups ? policyImpact(backups, target, days, nowSecs()) : undefined;
  const years = aboutYears(days);
  // 확인 문구(대상 이름)는 잠기는 수를 본 뒤 맨 아래에서 친다.
  const [typed, setTyped] = useState("");
  return (
    <ConfirmDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t("backups.policy.confirmTitle", { name: target.name, count: days })}
      description={t("backups.policy.confirmDescription")}
      confirmLabel={t("backups.policy.confirm")}
      confirmDisabled={typed !== target.name}
      onConfirm={onConfirm}
    >
      <p
        role="note"
        className="rounded-md border border-warning/40 bg-warning-soft px-3 py-2 text-sm text-warning-fg"
      >
        {t("backups.policy.irreversible", { count: days })}
        {years !== undefined && ` ${t("backups.policy.years", { count: years })}`}
      </p>
      {impact && (
        <p className="text-sm font-medium">
          {impact.count > 0 && impact.latest !== undefined
            ? t("backups.policy.impact", { count: impact.count, date: zoned(impact.latest) })
            : t("backups.policy.noImpact", { count: days })}
        </p>
      )}
      <TypeToConfirm id="policy-confirm" expected={target.name} value={typed} onChange={setTyped} />
    </ConfirmDialog>
  );
}
