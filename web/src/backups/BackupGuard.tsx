// 백업 잠금·의심 표시(계획 78 §6): 표의 자물쇠·빨간 방패, 상세 서랍의 신호 그림, 잠금 늘리기·오탐 표시 대화상자.
import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { Lock, ShieldAlert } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { type List, listKey } from "@/api/live";
import type { Backup } from "@/api/types";
import {
  activeLock,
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
  type Suspicion,
} from "@/backups/locks";
import { ConfirmDialog, TypeToConfirm } from "@/components/ConfirmDialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { formatDate } from "@/lib/format";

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
      const suspect = autoSuspect(lock.reason);
      return suspect
        ? t("backups.lock.why.auto", { backup: suspect })
        : t("backups.lock.why.autoPlain");
    }
    const user = manualUser(lock.reason);
    return user ? t("backups.lock.why.manual", { user }) : t("backups.lock.why.manualPlain");
  };
}

/** "잠김 ~ 2026. 12. 30. · 저장소 정책 30일" */
export function useLockText() {
  const { t, i18n } = useTranslation();
  const why = useLockWhy();
  return (backup: Backup, lock: BackupLock) =>
    t("backups.lock.until", {
      date: formatDate(new Date(lock.until * 1000), i18n.language),
      why: why(backup, lock),
    });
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
    ratio: s.ratio.toFixed(2),
    usualRatio: s.baseline_ratio.toFixed(2),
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
        text={suspicion.ratio.toFixed(2)}
        usualText={t("backups.suspicion.usual", { value: suspicion.baseline_ratio.toFixed(2) })}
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
  const { t, i18n } = useTranslation();
  const store = useStoreBackup();
  const now = nowSecs();
  const current = activeLock(backup, now)?.until;
  const least = minLockDays(current, now);
  const [mode, setMode] = useState<LockInput["mode"]>("days");
  const [days, setDays] = useState(() => String(Math.max(least, 30)));
  const [date, setDate] = useState(() => dateInput(Math.max(current ?? now, now) + 30 * DAY));
  const input: LockInput = mode === "days" ? { mode, days } : { mode, date };
  const result = lockUntil(input, current, now);
  const error = "error" in result ? result.error : undefined;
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
        const body = "until" in result ? { until: result.until } : {};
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
            date: formatDate(new Date((locked.status.lock?.until ?? 0) * 1000), i18n.language),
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
          {t("backups.lock.current", {
            date: formatDate(new Date(current * 1000), i18n.language),
          })}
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
            <Label htmlFor="lock-date">{t("backups.lock.date")}</Label>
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
        <p
          id="lock-hint"
          className={error ? "text-xs text-destructive" : "text-xs text-muted-foreground"}
        >
          {error
            ? t(error, { days: least })
            : t("backups.lock.result", {
                date: formatDate(
                  new Date(("until" in result ? result.until : 0) * 1000),
                  i18n.language,
                ),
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
