// 저장소의 랜섬웨어 대비(계획 78 §4·§6): 불변 정책, S3 버킷이 스스로 강제하는 보호(버전 관리·객체 잠금), 시점 되돌리기와
// 마지막 되돌리기 결과.
import { useQueryClient } from "@tanstack/react-query";
import { History, ShieldAlert, ShieldCheck, ShieldQuestion } from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { formatUtc } from "@/backups/jobs";
import {
  type BackupStore,
  canRecover,
  enforcedImmutability,
  isS3,
  protectionWarnings,
  type RecoverResult,
  refreshStores,
} from "@/backupStores/stores";
import { TypeToConfirm } from "@/components/ConfirmDialog";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { errorMessage } from "@/i18n/errors";
import { formatZoned, zoneName } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";
import { openTask } from "@/tasks/center";
import { trackTask } from "@/tasks/tasks";

/** 이름과 값 한 줄(`dl` 안) */
function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="grid grid-cols-[10rem_1fr] gap-2 text-sm">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0 break-words">{children}</dd>
    </div>
  );
}

/** 백업 이름 목록(많으면 앞 몇 개와 "외 N개") */
function Names({ label, names, tone }: { label: string; names: string[]; tone?: "danger" }) {
  const { t } = useTranslation();
  const shown = names.slice(0, 8);
  return (
    <div className="flex flex-col gap-0.5">
      <p className={tone === "danger" ? "font-medium text-destructive" : "font-medium"}>{label}</p>
      <ul aria-label={label} className="flex flex-wrap gap-x-3 gap-y-0.5 text-sm">
        {shown.map((n) => (
          <li key={n} className="font-mono text-xs">
            {n}
          </li>
        ))}
        {names.length > shown.length && (
          <li className="text-xs text-muted-foreground">
            {t("backupStores.recover.more", { count: names.length - shown.length })}
          </li>
        )}
      </ul>
    </div>
  );
}

/**
 * 되돌리기 결과(미리 보기면 할 일): 키 수·되살림·가림, 되살아날 백업과 없어질(실패로 바뀔) 백업 이름(새 서버 — 리뷰 1 웹
 * 중요 5), 표본 키. 실패 문구는 서버 영어라 "자세히"로만 붙인다.
 */
export function RecoverSummary({ result }: { result: RecoverResult }) {
  const { t } = useTranslation();
  const s = result.summary;
  const { backups_revived: revived, backups_missing: missing, skipped_owned: owned } = s;
  return (
    <div className="flex flex-col gap-1 text-sm">
      <p>
        {t(result.dry_run ? "backupStores.recover.wouldDo" : "backupStores.recover.did", {
          keys: s.keys,
          restore: s.restore,
          hide: s.hide,
        })}
      </p>
      {!result.dry_run &&
        ((result.backups_created ?? 0) > 0 || (result.backups_failed ?? 0) > 0) && (
          <p className="text-muted-foreground">
            {t("backupStores.recover.backups", {
              created: result.backups_created ?? 0,
              failed: result.backups_failed ?? 0,
            })}
          </p>
        )}
      {revived.length > 0 && (
        <Names
          label={t(
            result.dry_run ? "backupStores.recover.wouldRevive" : "backupStores.recover.revived",
            { count: revived.length },
          )}
          names={revived}
        />
      )}
      {missing.length > 0 && (
        <Names
          tone="danger"
          label={t(
            result.dry_run ? "backupStores.recover.wouldMiss" : "backupStores.recover.missed",
            { count: missing.length },
          )}
          names={missing}
        />
      )}
      {owned > 0 && (
        <p className="text-xs text-muted-foreground">
          {t("backupStores.recover.owned", { count: owned })}
        </p>
      )}
      {s.sample.length > 0 && (
        <ul
          aria-label={t("backupStores.recover.sample")}
          className="max-h-32 overflow-y-auto rounded-md border bg-surface-1 px-3 py-1.5 font-mono text-xs"
        >
          {s.sample.map((k) => (
            <li key={k.key} className="break-all">
              {t(`backupStores.recover.step.${k.action}`)} {k.key}
            </li>
          ))}
        </ul>
      )}
      {result.error && (
        <p className="text-destructive">
          {t("errors.withDetail", {
            text: t("backupStores.recover.failed"),
            detail: result.error,
          })}
        </p>
      )}
    </div>
  );
}

/**
 * 저장소 서랍의 "랜섬웨어 대비" 카드: 불변 정책(백업 잠금 날 수), S3면 버킷 보호(버전 관리·객체 잠금 모드·기본 보존·경고와
 * "저장소가 강제하는 불변성: 예/아니오"), 시점 되돌리기(루트 `backup.lock` — 서버도 같다, 버전 관리 버킷의 주인만), 마지막
 * 되돌리기 결과. 시각은 저장소 서랍의 다른 시각처럼 이 브라우저의 시간대와 그 이름으로 보인다.
 */
export function ProtectionCard({ store, recover }: { store: BackupStore; recover: boolean }) {
  const { t, i18n } = useTranslation();
  const [recovering, setRecovering] = useState(false);
  const s3 = isS3(store);
  const protection = store.status.protection;
  const enforced = enforcedImmutability(protection);
  const last = store.status.last_recover;
  const time = (s: number) => formatZoned(new Date(s * 1000), i18n.language);
  // 약한 곳: 코드는 이 언어로 번역하고 할 일을 함께(리뷰 1 웹 중요 3), 옛 서버의 영어 문구는 그대로
  const weak = protectionWarnings(protection);
  const warnings =
    "codes" in weak
      ? weak.codes.map((code) =>
          t(`backupStores.protection.warning.${code}`, {
            bucket: protection?.object_lock_days ?? 0,
            store: store.spec.immutability?.days ?? 0,
          }),
        )
      : weak.texts;
  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2 text-base">
          <ShieldCheck className="size-4" aria-hidden />
          {t("backupStores.protection.title")}
        </CardTitle>
      </CardHeader>
      <CardContent className="flex flex-col gap-3 text-sm">
        <dl className="flex flex-col gap-2">
          <Row label={t("backupStores.immutable")}>
            {store.spec.immutability
              ? t("backupStores.immutableDays", { count: store.spec.immutability.days })
              : t("backupStores.immutableOff")}
          </Row>
          {s3 && (
            <>
              <Row label={t("backupStores.protection.enforced")}>
                {enforced === undefined ? (
                  <StatusChip
                    tone="neutral"
                    icon={ShieldQuestion}
                    hint={stateHint("store.protectionUnknown")}
                  >
                    {t("backupStores.protection.unknown")}
                  </StatusChip>
                ) : enforced ? (
                  <StatusChip tone="success" icon={ShieldCheck}>
                    {t("backupStores.protection.yes")}
                  </StatusChip>
                ) : (
                  <StatusChip
                    tone="warning"
                    icon={ShieldAlert}
                    hint={stateHint("store.protectionNo")}
                  >
                    {t("backupStores.protection.no")}
                  </StatusChip>
                )}
              </Row>
              {protection && (
                <>
                  <Row label={t("backupStores.protection.versioning")}>
                    {t(`backupStores.protection.versioningState.${protection.versioning}`)}
                  </Row>
                  <Row label={t("backupStores.protection.objectLock")}>
                    {protection.object_lock_mode
                      ? t(`backupStores.protection.mode.${protection.object_lock_mode}`)
                      : t("backupStores.protection.noObjectLock")}
                  </Row>
                  <Row label={t("backupStores.protection.retention")}>
                    {protection.object_lock_days !== undefined
                      ? t("backupStores.immutableDays", { count: protection.object_lock_days })
                      : "—"}
                  </Row>
                  <Row label={t("backupStores.checkedAt")}>{time(protection.checked_at)}</Row>
                </>
              )}
            </>
          )}
        </dl>
        {s3 && !protection && (
          <p className="text-muted-foreground">{t("backupStores.protection.notRead")}</p>
        )}
        {!s3 && <p className="text-muted-foreground">{t("backupStores.protection.localOnly")}</p>}
        {warnings.length > 0 && (
          <ul
            aria-label={t("backupStores.protection.warnings")}
            className="flex list-disc flex-col gap-1 rounded-md border border-warning/40 bg-warning-soft py-2 pr-3 pl-7 text-warning-fg"
          >
            {warnings.map((w) => (
              <li key={w}>{w}</li>
            ))}
          </ul>
        )}
        {s3 && (
          <section className="flex flex-col gap-2" aria-labelledby="store-recover">
            <h4 id="store-recover" className="font-medium">
              {t("backupStores.recover.title")}
            </h4>
            <p className="text-xs text-muted-foreground">{t("backupStores.recover.hint")}</p>
            {last && (
              <div className="flex flex-col gap-1 rounded-md border px-3 py-2">
                <p className="text-xs text-muted-foreground">
                  {t(
                    last.dry_run ? "backupStores.recover.lastPreview" : "backupStores.recover.last",
                    { before: time(last.before), at: time(last.finished_at) },
                  )}
                </p>
                <RecoverSummary result={last} />
              </div>
            )}
            {recover &&
              (canRecover(store) ? (
                <div>
                  <Button variant="outline" size="sm" onClick={() => setRecovering(true)}>
                    <History />
                    {t("backupStores.recover.open")}
                  </Button>
                </div>
              ) : (
                <p className="text-xs text-muted-foreground">
                  {t(
                    store.spec.read_only
                      ? "backupStores.recover.readOnly"
                      : "backupStores.recover.notVersioned",
                  )}
                </p>
              ))}
          </section>
        )}
      </CardContent>
      {recovering && <RecoverDialog store={store} onClose={() => setRecovering(false)} />}
    </Card>
  );
}

/** `<input type=datetime-local>` 값(이 브라우저의 시간대)을 유닉스 초로. 틀리면 undefined */
export function localSeconds(value: string): number | undefined {
  if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(:\d{2})?$/.test(value)) {
    return undefined;
  }
  const ms = new Date(value).getTime();
  return Number.isNaN(ms) ? undefined : Math.floor(ms / 1000);
}

/** 유닉스 초를 `<input type=datetime-local>` 값으로(이 브라우저의 시간대) */
function localValue(seconds: number): string {
  const d = new Date(seconds * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`;
}

/**
 * 시점으로 되돌리기(`POST /backup-stores/{key}/actions/recover`): ① 시각을 고른다 → ② 미리 보기(`dry_run` Task — 끝나면
 * 저장소 `status.last_recover`에 할 일이 적힌다) → ③ 저장소 이름을 쳐서 확인 → 실행(Task 서랍을 연다). 미리 보기 없이는
 * 실행하지 못한다.
 */
function RecoverDialog({ store, onClose }: { store: BackupStore; onClose(): void }) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  // 연 때의 시각(미래 시각을 막는 기준 — 그리기마다 읽지 않는다)
  const [now] = useState(() => Math.floor(Date.now() / 1000));
  const [value, setValue] = useState(() => localValue(now - 86_400));
  const [preview, setPreview] = useState<{ task: string; before: number } | null>(null);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const before = localSeconds(value);
  const future = before !== undefined && before > now;
  const last = store.status.last_recover;
  // 미리 보기 Task가 끝나 저장소에 적은 결과(같은 Task id)
  const result = preview && last?.task === preview.task ? last : undefined;
  const waiting = preview !== null && result === undefined;

  // 미리 보기를 기다리는 동안 저장소 목록을 2초마다 다시 읽는다(watch가 오지 않아도).
  useEffect(() => {
    if (!waiting) {
      return;
    }
    const timer = setInterval(() => void refreshStores(queryClient), 2000);
    return () => clearInterval(timer);
  }, [waiting, queryClient]);

  async function run(dryRun: boolean) {
    if (before === undefined || future) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const task = await call(
        api.POST("/backup-stores/{key}/actions/recover", {
          params: { path: { key: store.id } },
          body: { before, ...(dryRun && { dry_run: true }) },
        }),
      );
      trackTask(
        task,
        t(dryRun ? "backupStores.recover.previewOp" : "tasks.op.backup-store-recover", {
          target: store.name,
        }),
      );
      if (dryRun) {
        setPreview({ task: task.id, before });
        setTyped("");
        await refreshStores(queryClient);
      } else {
        onClose();
        openTask(task.id);
      }
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      setBusy(false);
    }
  }

  const stale = preview !== null && preview.before !== before;
  const canRun = result !== undefined && !result.error && !stale && typed === store.name && !busy;
  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("backupStores.recover.dialogTitle", { name: store.name })}</DialogTitle>
          <DialogDescription>{t("backupStores.recover.description")}</DialogDescription>
        </DialogHeader>
        <ol className="flex flex-col gap-4">
          <li className="flex flex-col gap-1.5">
            <Label htmlFor="recover-before">
              {t("backupStores.recover.before", { zone: zoneName(new Date(), i18n.language) })}
            </Label>
            <Input
              id="recover-before"
              type="datetime-local"
              value={value}
              aria-invalid={before === undefined || future ? true : undefined}
              aria-describedby="recover-before-hint"
              disabled={busy}
              onChange={(e) => setValue(e.target.value)}
            />
            <p
              id="recover-before-hint"
              className={future ? "text-xs text-destructive" : "text-xs text-muted-foreground"}
            >
              {t(future ? "backupStores.recover.future" : "backupStores.recover.beforeHint")}
            </p>
            {/* 고른 시각을 시간대 이름과 UTC로도 보인다(버킷의 LastModified는 UTC). */}
            {before !== undefined && (
              <p className="text-xs text-muted-foreground">
                {t("backupStores.recover.beforeIs", {
                  local: formatZoned(new Date(before * 1000), i18n.language),
                  utc: formatUtc(before),
                })}
              </p>
            )}
            <div>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy || waiting || before === undefined || future}
                onClick={() => void run(true)}
              >
                {t("backupStores.recover.preview")}
              </Button>
            </div>
          </li>
          {preview && (
            <li className="flex flex-col gap-2" aria-live="polite">
              <p className="text-sm font-medium">{t("backupStores.recover.previewTitle")}</p>
              {result ? (
                <RecoverSummary result={result} />
              ) : (
                <p className="text-sm text-muted-foreground">
                  {t("backupStores.recover.previewing")}
                </p>
              )}
              {stale && (
                <p className="text-xs text-warning-fg">{t("backupStores.recover.stale")}</p>
              )}
            </li>
          )}
          {result && !result.error && !stale && (
            <li className="flex flex-col gap-2">
              <p
                role="note"
                className="rounded-md border border-warning/40 bg-warning-soft px-3 py-2 text-sm text-warning-fg"
              >
                {t("backupStores.recover.warning", {
                  before: formatZoned(new Date(preview!.before * 1000), i18n.language),
                })}
              </p>
              <TypeToConfirm
                id="recover-confirm"
                expected={store.name}
                value={typed}
                onChange={setTyped}
              />
            </li>
          )}
        </ol>
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        <DialogFooter>
          <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            variant="destructive"
            disabled={!canRun}
            onClick={() => void run(false)}
          >
            {t("backupStores.recover.run")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
