import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import { RecoveryKeyView } from "@/backupStores/RecoveryKey";
import { useBackupStores } from "@/backupStores/stores";
import { isManagedPool, useCeph } from "@/ceph/ceph";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Field } from "@/components/Field";
import { Stamp } from "@/components/Stamp";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { trackTask, waitForTask } from "@/tasks/tasks";

type Schemas = components["schemas"];
type StateBackupView = Schemas["StateBackupView"];
type StateBackupKey = Schemas["StateBackupKey"];

/** 상태 백업 설정(`GET /cluster/state-backup`)과 그 밑의 파일 목록 */
export const STATE_BACKUP_KEY = ["state-backup"] as const;
const FILES_KEY = ["state-backup", "files"] as const;

const DEFAULT_AT = "02:30";
const DEFAULT_KEEP = 14;
const AT = /^([01]\d|2[0-3]):[0-5]\d$/;

/** 고친 값(저장 전). 없는 칸은 저장된 값 그대로다. 저장소의 `null`은 "없음" */
interface Draft {
  store?: string | null;
  at?: string;
  keep?: string;
}

/**
 * 클러스터 상태 백업 카드(계획 143-2c): 암호화 키(만들기·바꾸기 — 복구 키는 한 번만 보이고 복사·보관 확인 뒤에만 닫힌다),
 * 백업 저장소(클러스터 안 풀이면 밖 저장소 권장)·일정·보관 개수(저장 막대로), 지난 결과, 파일 목록(내려받기), 제목 줄
 * 오른쪽 "지금 백업". 모두 admin(`cluster.admin`)만 — 이 장은 admin에게만 보인다.
 */
export function StateBackupSection({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const busy = useSettingsBusy();
  const view = useQuery({
    queryKey: STATE_BACKUP_KEY,
    queryFn: () => call(api.GET("/cluster/state-backup")),
  });
  const stores = useBackupStores();
  const pools = useList("storage-pool");
  const ceph = useCeph();
  const [draft, setDraft] = useState<Draft>({});
  const [open, setOpen] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [invalid, setInvalid] = useState<{ at?: string; keep?: string }>({});
  // 복구 키는 대화상자를 닫으면 버린다(캐시·저장소에 두지 않는다).
  const [recovery, setRecovery] = useState<StateBackupKey | null>(null);
  const [rotating, setRotating] = useState(false);
  const [running, setRunning] = useState(false);
  const title = t("settingsUi.stateBackup.title");

  const saved = view.data;
  const store = draft.store !== undefined ? draft.store : (saved?.store ?? null);
  const at = draft.at ?? saved?.schedule.at ?? DEFAULT_AT;
  const keep = draft.keep ?? String(saved?.keep ?? DEFAULT_KEEP);
  const changes = [
    ...(store !== (saved?.store ?? null) ? [t("settingsUi.stateBackup.store")] : []),
    ...(saved && at !== saved.schedule.at ? [t("settingsUi.stateBackup.schedule")] : []),
    ...(saved && keep !== String(saved.keep) ? [t("settingsUi.stateBackup.keep")] : []),
  ];
  const discard = () => {
    setDraft({});
    setInvalid({});
    setError(null);
  };

  useSaveUnit({
    id: "state-backup",
    order,
    title,
    own: true,
    changes: saved ? changes : [],
    validate() {
      const found: { at?: string; keep?: string } = {};
      const n = Number(keep);
      if (!Number.isInteger(n) || n < 1 || n > 365) {
        found.keep = "settingsUi.stateBackup.keepRange";
        setOpen("keep");
      }
      if (!AT.test(at)) {
        found.at = "settingsUi.stateBackup.atInvalid";
        setOpen("schedule");
      }
      setInvalid(found);
      return Object.keys(found).length === 0;
    },
    async save() {
      setError(null);
      try {
        const next = await call(
          api.PUT("/cluster/state-backup", {
            body: {
              ...(store !== null && { store }),
              schedule: { at, days: saved?.schedule.days ?? [] },
              keep: Number(keep),
            },
          }),
        );
        queryClient.setQueryData(STATE_BACKUP_KEY, next);
        await queryClient.invalidateQueries({ queryKey: FILES_KEY });
        setDraft({});
        setOpen(null);
      } catch (err) {
        setError(errorMessage(t, err));
        throw err;
      }
    },
    discard,
  });

  async function createKey() {
    setError(null);
    try {
      const made = await call(api.POST("/cluster/state-backup/key"));
      setRecovery(made);
      await queryClient.invalidateQueries({ queryKey: STATE_BACKUP_KEY, exact: true });
    } catch (err) {
      setError(errorMessage(t, err));
    }
  }

  async function runNow() {
    setError(null);
    setRunning(true);
    try {
      const task = await call(api.POST("/cluster/state-backup/run"));
      trackTask(task, t("tasks.op.state-backup"));
      // 끝나면(성공이든 실패든) 지난 결과와 파일 목록을 다시 읽는다.
      void waitForTask(queryClient, task.id)
        .catch(() => undefined)
        .then(() => queryClient.invalidateQueries({ queryKey: STATE_BACKUP_KEY }));
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      setRunning(false);
    }
  }

  if (!saved) {
    // 읽지 못했으면 빈 자리 대신 까닭을 보인다
    return view.error ? (
      <SettingsCard id="state-backup" title={title} sub={t("settingsUi.stateBackup.sub")}>
        <p role="alert" className="text-sm text-destructive">
          {t("settingsUi.stateBackup.loadError", { message: errorMessage(t, view.error) })}
        </p>
      </SettingsCard>
    ) : null;
  }
  const chosen = (stores.data ?? []).find((s) => s.name === store);
  const poolName = chosen && "pool" in chosen.spec.backend ? chosen.spec.backend.pool : null;
  const pool = poolName ? (pools.data ?? []).find((p) => p.name === poolName) : undefined;
  // NFS 풀과 다른 곳의 CephFS, S3는 클러스터 밖이다. 다른 풀(디렉터리·LVM·ZFS·이 클러스터의 Ceph)은 클러스터와 함께 잃을 수 있다.
  // Ceph를 한 번도 읽지 못했으면 이 클러스터의 것일 수 있으므로 안으로 본다.
  const kind = pool?.spec.backend.kind;
  const inside =
    pool !== undefined &&
    kind !== "nfs" &&
    (kind !== "cephfs" ||
      (ceph.data === undefined && ceph.isError) ||
      isManagedPool(pool, ceph.data));
  const days = saved.schedule.days ?? [];
  const toggle = (id: string) => (next: boolean) => setOpen(next ? id : null);
  const disabled = !write || busy;

  return (
    <SettingsCard
      id="state-backup"
      title={title}
      sub={t("settingsUi.stateBackup.sub")}
      actions={
        write && (
          <Button type="button" size="sm" disabled={running} onClick={() => void runNow()}>
            {t("settingsUi.stateBackup.runNow")}
          </Button>
        )
      }
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="stateBackupKey"
        name={t("settingsUi.stateBackup.key")}
        description={t("settingsUi.stateBackup.keyHint")}
        value={
          saved.key_fingerprint ? (
            <span className="font-mono text-xs">{saved.key_fingerprint}</span>
          ) : (
            t("settingsUi.stateBackup.keyNone")
          )
        }
        control={
          write && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => (saved.key_fingerprint ? setRotating(true) : void createKey())}
            >
              {saved.key_fingerprint
                ? t("settingsUi.stateBackup.rotateKey")
                : t("settingsUi.stateBackup.createKey")}
            </Button>
          )
        }
      />
      <SettingRow
        id="stateBackupStore"
        name={t("settingsUi.stateBackup.store")}
        description={t("settingsUi.stateBackup.storeHint")}
        value={store ?? t("settingsUi.stateBackup.storeNone")}
        badge={store === (saved.store ?? null) ? undefined : "changed"}
        canChange={write}
        open={open === "store"}
        onOpenChange={toggle("store")}
      >
        <Field id="state-backup-store" label={t("settingsUi.stateBackup.store")} hideLabel>
          {(a11y) => (
            <NativeSelect
              id="state-backup-store"
              value={store ?? ""}
              disabled={disabled}
              onChange={(e) => setDraft((d) => ({ ...d, store: e.target.value || null }))}
              {...a11y}
            >
              <NativeSelectOption value="">
                {t("settingsUi.stateBackup.storeNone")}
              </NativeSelectOption>
              {(stores.data ?? []).map((s) => (
                <NativeSelectOption key={s.id} value={s.name}>
                  {s.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      </SettingRow>
      {inside && (
        <p
          role="note"
          className="bg-warning-soft px-4 py-2.5 text-[12.5px] text-warning-fg sm:px-[18px]"
        >
          {t("settingsUi.stateBackup.insideCluster")}
        </p>
      )}
      <SettingRow
        id="stateBackupSchedule"
        name={t("settingsUi.stateBackup.schedule")}
        description={t("settingsUi.stateBackup.scheduleHint")}
        value={t("settingsUi.stateBackup.scheduleValue", {
          days:
            days.length === 0
              ? t("backupJobs.everyDay")
              : days.map((d) => t(`backupJobs.day.${d}`)).join(", "),
          at,
        })}
        badge={at === DEFAULT_AT && days.length === 0 ? "default" : "changed"}
        canChange={write}
        open={open === "schedule"}
        onOpenChange={toggle("schedule")}
      >
        <Field
          id="state-backup-at"
          label={t("settingsUi.stateBackup.at")}
          {...(invalid.at && { error: invalid.at })}
        >
          {(a11y) => (
            <Input
              id="state-backup-at"
              type="time"
              value={at}
              disabled={disabled}
              className="max-w-40"
              onChange={(e) => setDraft((d) => ({ ...d, at: e.target.value }))}
              {...a11y}
            />
          )}
        </Field>
      </SettingRow>
      <SettingRow
        id="stateBackupKeep"
        name={t("settingsUi.stateBackup.keep")}
        description={t("settingsUi.stateBackup.keepHint")}
        value={t("settingsUi.stateBackup.keepValue", { count: Number(keep) })}
        badge={keep === String(DEFAULT_KEEP) ? "default" : "changed"}
        canChange={write}
        open={open === "keep"}
        onOpenChange={toggle("keep")}
      >
        <Field
          id="state-backup-keep"
          label={t("settingsUi.stateBackup.keep")}
          hideLabel
          {...(invalid.keep && { error: invalid.keep })}
        >
          {(a11y) => (
            <Input
              id="state-backup-keep"
              type="number"
              min={1}
              max={365}
              value={keep}
              disabled={disabled}
              className="max-w-40"
              onChange={(e) => setDraft((d) => ({ ...d, keep: e.target.value }))}
              {...a11y}
            />
          )}
        </Field>
      </SettingRow>
      <LastRun view={saved} />
      <Files store={saved.store ?? null} />
      {rotating && (
        <ConfirmDialog
          open
          onOpenChange={(next) => !next && setRotating(false)}
          title={t("settingsUi.stateBackup.rotateTitle")}
          description={t("settingsUi.stateBackup.rotateText")}
          confirmLabel={t("settingsUi.stateBackup.rotateKey")}
          onConfirm={async () => {
            const made = await call(api.POST("/cluster/state-backup/key"));
            setRecovery(made);
            await queryClient.invalidateQueries({ queryKey: STATE_BACKUP_KEY, exact: true });
          }}
        />
      )}
      {recovery && <RecoveryDialog shown={recovery} onClose={() => setRecovery(null)} />}
    </SettingsCard>
  );
}

/** 마지막 성공·실패와 다음 예약 실행 */
function LastRun({ view }: { view: StateBackupView }) {
  const { t } = useTranslation();
  const s = view.status;
  const stamp = (secs: number | undefined) =>
    secs === undefined ? t("settingsUi.stateBackup.never") : <Stamp time={new Date(secs * 1000)} />;
  return (
    <dl className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-4 gap-y-1 px-4 py-3.5 text-[12.5px] sm:px-[18px]">
      <dt className="whitespace-nowrap text-muted-foreground">
        {t("settingsUi.stateBackup.lastOk")}
      </dt>
      <dd>{stamp(s.last_ok)}</dd>
      {s.last_error && (
        <>
          <dt className="whitespace-nowrap text-muted-foreground">
            {t("settingsUi.stateBackup.lastError")}
          </dt>
          <dd className="break-words text-destructive">{s.last_error}</dd>
        </>
      )}
      {view.store && (
        <>
          <dt className="whitespace-nowrap text-muted-foreground">
            {t("settingsUi.stateBackup.nextRun")}
          </dt>
          <dd>{stamp(s.next_run)}</dd>
        </>
      )}
    </dl>
  );
}

/** 저장소의 상태 백업 파일(새것부터)과 내려받기 링크. 빈 목록에는 단추를 두지 않는다. */
function Files({ store }: { store: string | null }) {
  const { t } = useTranslation();
  const api = useApi();
  const files = useQuery({
    queryKey: [...FILES_KEY, store],
    queryFn: () => call(api.GET("/cluster/state-backup/files")),
    enabled: store !== null,
    retry: false,
  });
  const note = (text: string, error = false) => (
    <p
      className={
        error
          ? "px-4 py-3.5 text-[12.5px] text-destructive sm:px-[18px]"
          : "px-4 py-3.5 text-[12.5px] text-muted-foreground sm:px-[18px]"
      }
    >
      {text}
    </p>
  );
  if (store === null) {
    return note(t("settingsUi.stateBackup.filesNoStore"));
  }
  if (files.error) {
    return note(
      t("settingsUi.stateBackup.filesError", { message: errorMessage(t, files.error) }),
      true,
    );
  }
  if (!files.data) {
    return null;
  }
  if (files.data.length === 0) {
    return note(t("settingsUi.stateBackup.filesEmpty"));
  }
  return (
    <div className="overflow-x-auto px-4 py-3.5 sm:px-[18px]">
      <table aria-label={t("settingsUi.stateBackup.files")} className="w-full text-[12.5px]">
        <thead className="text-left text-muted-foreground">
          <tr>
            <th className="py-1 pr-3 font-medium whitespace-nowrap">
              {t("settingsUi.stateBackup.col.name")}
            </th>
            <th className="py-1 pr-3 font-medium whitespace-nowrap">
              {t("settingsUi.stateBackup.col.created")}
            </th>
            <th className="py-1 pr-3 text-right font-medium whitespace-nowrap">
              {t("settingsUi.stateBackup.col.size")}
            </th>
            <th className="py-1 pr-3 font-medium whitespace-nowrap">
              {t("settingsUi.stateBackup.col.version")}
            </th>
            <th className="py-1">
              <span className="sr-only">{t("settingsUi.stateBackup.download")}</span>
            </th>
          </tr>
        </thead>
        <tbody>
          {files.data.map((f) => (
            <tr key={f.name} className="border-t">
              <td className="py-1.5 pr-3 font-mono text-xs whitespace-nowrap">{f.name}</td>
              <td className="py-1.5 pr-3">
                <Stamp time={new Date(f.created_at * 1000)} />
              </td>
              <td className="py-1.5 pr-3 text-right tabular-nums whitespace-nowrap">
                {formatBytes(f.size)}
              </td>
              <td className="py-1.5 pr-3 whitespace-nowrap">{f.orbivisord_version}</td>
              <td className="py-1.5 text-right">
                <Button asChild variant="outline" size="sm">
                  <a
                    href={`/api/v1/cluster/state-backup/files/${encodeURIComponent(f.name)}`}
                    download={f.name}
                    aria-label={t("settingsUi.stateBackup.downloadOf", { name: f.name })}
                  >
                    {t("settingsUi.stateBackup.download")}
                  </a>
                </Button>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

/** 복구 키를 한 번 보여 준다. 복사하고 "보관했습니다"를 고르기 전에는 닫히지 않는다(Esc·바깥 누름도). */
function RecoveryDialog({ shown, onClose }: { shown: StateBackupKey; onClose(): void }) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const [saved, setSaved] = useState(false);
  const [nag, setNag] = useState(false);
  const ready = copied && saved;
  const name = t("settingsUi.stateBackup.title");
  return (
    <Dialog open onOpenChange={(next) => !next && (ready ? onClose() : setNag(true))}>
      <DialogContent size="lg" showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("settingsUi.stateBackup.recoveryTitle")}</DialogTitle>
          <DialogDescription>{t("settingsUi.stateBackup.recoveryText")}</DialogDescription>
        </DialogHeader>
        <RecoveryKeyView
          store={name}
          fingerprint={shown.key_fingerprint}
          recoveryKey={shown.recovery_key}
          warning={t("settingsUi.stateBackup.recoveryWarning")}
          printTitle={t("settingsUi.stateBackup.printTitle")}
          downloadName="orbivisor-state-backup-recovery-key.txt"
          saved={saved}
          onSavedChange={(on) => {
            setSaved(on);
            setNag(false);
          }}
          onCopied={() => {
            setCopied(true);
            setNag(false);
          }}
        />
        {nag && (
          <p role="alert" className="text-sm text-destructive">
            {t("settingsUi.stateBackup.confirmFirst")}
          </p>
        )}
        <DialogFooter>
          <Button type="button" disabled={!ready} onClick={onClose}>
            {t("settingsUi.stateBackup.done")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
