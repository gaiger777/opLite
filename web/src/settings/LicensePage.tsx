import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { LICENSE_KEY, SETTINGS_KEY, SUBSCRIPTION_KEY, useLicense } from "@/api/live";
import type {
  LicenseKeyState,
  LicenseKeyView,
  LicensePreview,
  LicenseStatus,
  SubscriptionState,
} from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CopyButton } from "@/components/CopyButton";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { saveText } from "@/declarative/api";
import { formatDate } from "@/lib/format";
import { SettingsDraftProvider } from "@/settings/draft";
import { licenseSoon } from "@/settings/licenseNotice";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { settingsError, withSettingsError } from "@/settings/save";
import { type HintKey, stateHint } from "@/stateHints/stateHint";

const TONE: Record<SubscriptionState, StatusTone> = {
  active: "success",
  expired: "danger",
  over_limit: "danger",
  none: "neutral",
  invalid: "warning",
};

const KEY_HINT: Record<Exclude<LicenseKeyState, "active">, HintKey> = {
  pending: "license.keyPending",
  expired: "license.keyExpired",
  replaced: "license.keyReplaced",
  wrong_cluster: "license.keyWrongCluster",
  wrong_metric: "license.keyWrongMetric",
  invalid: "license.invalid",
};

const KEY_TONE: Record<LicenseKeyState, StatusTone> = {
  active: "success",
  pending: "info",
  expired: "neutral",
  replaced: "neutral",
  wrong_cluster: "warning",
  wrong_metric: "warning",
  invalid: "warning",
};

/**
 * 설정 › 라이선스(계획 119): 요약(기준, 사용/권리, 가장 이른 끝, 유예), 앞으로의 부족, 키 목록, 키 넣기("이 키를 넣으면"
 * 미리보기), 클러스터 ID, 사용 보고서. 누구나 상태를 읽고 admin만 키를 넣고 지우고 보고서를 받는다. 키 문자열은 서버가
 * 돌려주지 않는다.
 */
export function LicensePage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const write = perms.can("write", "settings");
  const license = useLicense();
  const info = license.data;
  return (
    <SettingsDraftProvider>
      <div className="flex flex-col gap-3.5">
        <PageHeader
          nav="/settings/license"
          help="subscription"
          intro={t("help.subscription.intro")}
        />
        {!info ? (
          <ListPending error={license.error} />
        ) : (
          <>
            <Summary info={info} now={license.dataUpdatedAt} />
            <Keys info={info} write={write} />
            {write && <AddKey />}
            <ClusterId info={info} write={write} />
          </>
        )}
      </div>
    </SettingsDraftProvider>
  );
}

function useDate() {
  const { i18n } = useTranslation();
  return (at: number | undefined) =>
    at === undefined ? "-" : formatDate(new Date(at * 1000), i18n.language);
}

function useStore() {
  const queryClient = useQueryClient();
  return (updated: LicenseStatus) => {
    queryClient.setQueryData(LICENSE_KEY, updated);
    // 옛 구독 상태(업데이트 채널 줄)와 설정(키는 설정에 있다)도 다시 읽는다.
    void queryClient.invalidateQueries({ queryKey: SUBSCRIPTION_KEY, exact: true });
    void queryClient.invalidateQueries({ queryKey: SETTINGS_KEY });
  };
}

function Summary({ info, now }: { info: LicenseStatus; now: number }) {
  const { t } = useTranslation();
  const date = useDate();
  const unit = t(`settings.license.units.${info.metric ?? "node"}`);
  // 앞으로의 부족은 90일 안의 것만 경고한다(1년짜리 키를 넣자마자 1년 뒤 일로 경고하지 않게 — 홈 안내와 같은 문턱)
  const shortfalls = info.shortfalls?.filter((s) => licenseSoon(s.at, now)) ?? [];
  return (
    <SettingsCard
      id="subscription"
      title={t("settings.license.title")}
      sub={t("settingsUi.allNodes")}
      alert={
        (shortfalls.length > 0 || info.build_after_support || info.join_blocked) && (
          <ul role="alert" className="flex flex-col gap-1 text-sm text-warning-fg">
            {info.join_blocked && <li>{t("settings.license.blocked")}</li>}
            {info.build_after_support && <li>{t("settings.license.buildAfterSupport")}</li>}
            {shortfalls.map((s) => (
              <li key={s.at}>
                {t("settings.license.shortfall", {
                  date: date(s.at),
                  unit,
                  entitled: s.entitled,
                  used: s.used,
                })}
              </li>
            ))}
          </ul>
        )
      }
    >
      <SettingRow
        id="license-state"
        name={t("common.state")}
        value={
          <span className="inline-flex flex-wrap items-center justify-end gap-1.5">
            <StatusChip
              tone={TONE[info.state]}
              hint={info.state !== "active" && stateHint(`license.${info.state}`)}
            >
              {t(`settings.license.states.${info.state}`)}
            </StatusChip>
            {info.development && (
              <StatusChip tone="neutral">{t("settings.subscription.development")}</StatusChip>
            )}
          </span>
        }
      />
      {info.metric && (
        <SettingRow
          id="license-metric"
          name={t("settings.license.metric")}
          description={t(`settings.license.metricShort.${info.metric}`)}
          value={unit}
        />
      )}
      <SettingRow
        id="license-usage"
        name={t("settings.license.usage", { unit })}
        description={t("settings.license.usageShort")}
        value={info.state === "none" ? info.used : `${info.used} / ${info.entitled}`}
      />
      {info.customer && (
        <SettingRow
          id="license-customer"
          name={t("settings.subscription.customer")}
          value={info.customer}
        />
      )}
      {info.level && (
        <SettingRow
          id="license-level"
          name={t("settings.subscription.level")}
          value={t(`settings.subscription.levels.${info.level}`)}
        />
      )}
      {info.ends_at !== undefined && (
        <SettingRow
          id="license-ends"
          name={t("settings.license.ends")}
          description={t("settings.license.endsShort")}
          value={date(info.ends_at)}
        />
      )}
      {info.over_since !== undefined && (
        <SettingRow
          id="license-grace"
          name={t("settings.license.grace")}
          description={t("settings.license.graceShort")}
          value={t("settings.license.graceValue", {
            since: date(info.over_since),
            until: date(info.grace_until),
          })}
        />
      )}
      {info.updates_until !== undefined && (
        <SettingRow
          id="license-updates"
          name={t("settings.license.updates")}
          description={t("settings.license.updatesShort")}
          value={
            info.updates_blocked
              ? t("settings.license.updatesBlocked")
              : t("settings.license.updatesUntil", { date: date(info.updates_until) })
          }
        />
      )}
    </SettingsCard>
  );
}

function period(key: LicenseKeyView, date: (at: number | undefined) => string, t: TFunction) {
  if (key.starts_at === undefined) {
    return "-";
  }
  return key.term === "perpetual"
    ? t("settings.license.perpetualPeriod", {
        start: date(key.starts_at),
        support: date(key.support_until),
      })
    : `${date(key.starts_at)} – ${date(key.expires_at)}`;
}

function Keys({ info, write }: { info: LicenseStatus; write: boolean }) {
  const { t } = useTranslation();
  const date = useDate();
  const store = useStore();
  const [removing, setRemoving] = useState<LicenseKeyView | null>(null);
  const returnFocus = useRef<HTMLElement | null>(null);
  return (
    <SettingsCard id="license-keys" title={t("settings.license.keys")}>
      {info.keys.length === 0 ? (
        <p className="px-4 py-3.5 text-muted-foreground sm:px-[18px]">
          {t("settings.license.noKeys")}
        </p>
      ) : (
        <div className="overflow-x-auto">
          <table className="w-full text-[13px]">
            <thead className="text-left text-xs text-muted-foreground">
              <tr>
                <th className="px-4 py-2 font-medium sm:px-[18px]">
                  {t("settings.license.keyId")}
                </th>
                <th className="px-2 py-2 font-medium">{t("settings.license.quantity")}</th>
                <th className="px-2 py-2 font-medium">{t("settings.license.term")}</th>
                <th className="px-2 py-2 font-medium">{t("settings.license.period")}</th>
                <th className="px-2 py-2 font-medium">{t("common.state")}</th>
                {write && <th className="px-4 py-2 sm:px-[18px]" />}
              </tr>
            </thead>
            <tbody className="divide-y">
              {info.keys.map((key) => (
                <tr key={key.fingerprint} data-license-key={key.id ?? key.fingerprint}>
                  <td className="px-4 py-2 font-mono text-xs sm:px-[18px]">
                    {key.id ?? key.fingerprint}
                    {key.bound && (
                      <span className="ml-1.5 font-sans text-muted-foreground">
                        {t("settings.license.bound")}
                      </span>
                    )}
                  </td>
                  <td className="px-2 py-2 tabular-nums">
                    {key.quantity === undefined
                      ? "-"
                      : `${key.quantity} ${t(`settings.license.units.${key.metric ?? "node"}`)}`}
                  </td>
                  <td className="px-2 py-2">
                    {key.term ? t(`settings.license.terms.${key.term}`) : "-"}
                  </td>
                  <td className="px-2 py-2 whitespace-nowrap">{period(key, date, t)}</td>
                  <td className="px-2 py-2">
                    <StatusChip
                      tone={KEY_TONE[key.state]}
                      hint={key.state !== "active" && stateHint(KEY_HINT[key.state])}
                    >
                      {t(`settings.license.keyStates.${key.state}`)}
                    </StatusChip>
                    {key.replaced_by && (
                      <span className="ml-1.5 text-xs text-muted-foreground">
                        {t("settings.license.replacedBy", { id: key.replaced_by })}
                      </span>
                    )}
                    {key.error && (
                      <span className="ml-1.5 text-xs text-muted-foreground">{key.error}</span>
                    )}
                  </td>
                  {write && (
                    <td className="px-4 py-2 text-right sm:px-[18px]">
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        aria-label={t("settings.license.removeNamed", {
                          id: key.id ?? key.fingerprint,
                        })}
                        onClick={(e) => {
                          returnFocus.current = e.currentTarget;
                          setRemoving(key);
                        }}
                      >
                        {t("settings.license.remove")}
                      </Button>
                    </td>
                  )}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        title={t("settings.license.removeTitle", { id: removing?.id ?? removing?.fingerprint })}
        description={t("settings.license.removeDescription")}
        confirmLabel={t("settings.license.remove")}
        returnFocus={returnFocus}
        onConfirm={() =>
          withSettingsError(t, async () => {
            const target = removing?.id ?? removing?.fingerprint ?? "";
            store(
              await call(api.DELETE("/license/keys/{key}", { params: { path: { key: target } } })),
            );
            const heading = document.getElementById("card-license-keys-title");
            if (heading) {
              heading.tabIndex = -1;
              returnFocus.current = heading;
            }
            toast.success(t("settings.license.removed"));
          })
        }
      />
    </SettingsCard>
  );
}

function AddKey() {
  const { t } = useTranslation();
  const date = useDate();
  const store = useStore();
  const [key, setKey] = useState("");
  const [preview, setPreview] = useState<LicensePreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [dragging, setDragging] = useState(false);

  const change = (text: string) => {
    setKey(text);
    setPreview(null);
    setError(null);
  };
  const readFile = async (file: File | undefined) => {
    if (file) {
      change((await file.text()).trim());
    }
  };
  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(settingsError(t, err));
    } finally {
      setBusy(false);
    }
  };
  const unit = (metric: string | undefined) => t(`settings.license.units.${metric ?? "node"}`);

  return (
    <SettingsCard
      id="license-add"
      title={t("settings.license.add")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <div
        className={
          dragging
            ? "flex flex-col gap-2 bg-brand-soft/40 px-4 py-3.5 sm:px-[18px]"
            : "flex flex-col gap-2 px-4 py-3.5 sm:px-[18px]"
        }
        onDragOver={(e) => {
          e.preventDefault();
          setDragging(true);
        }}
        onDragLeave={() => setDragging(false)}
        onDrop={(e) => {
          e.preventDefault();
          setDragging(false);
          void readFile(e.dataTransfer.files[0]);
        }}
      >
        <label htmlFor="settings-license-key" className="text-[13.5px] font-medium">
          {t("settings.license.keyLabel")}
        </label>
        <textarea
          id="settings-license-key"
          rows={3}
          spellCheck={false}
          autoComplete="off"
          value={key}
          disabled={busy}
          aria-describedby="settings-license-key-hint"
          onChange={(e) => change(e.target.value)}
          className="w-full min-w-0 rounded-lg border border-input bg-transparent px-2.5 py-1 font-mono text-xs break-all outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30"
        />
        <p id="settings-license-key-hint" className="text-xs text-muted-foreground">
          {t("settings.license.keyHint")}
        </p>
        <div className="flex flex-wrap items-center gap-2">
          <label className="cursor-pointer text-xs text-brand-fg underline underline-offset-4">
            {t("settings.license.fromFile")}
            <input
              type="file"
              accept=".txt,.key,.lic,text/plain"
              className="sr-only"
              onChange={(e) => void readFile(e.target.files?.[0])}
            />
          </label>
          <span className="flex-1" />
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={busy || key.trim() === ""}
            onClick={() =>
              void run(async () => {
                setPreview(
                  await call(api.POST("/license/keys/preview", { body: { key: key.trim() } })),
                );
              })
            }
          >
            {t("settings.license.preview")}
          </Button>
          <Button
            type="button"
            size="sm"
            disabled={busy || !preview?.ok}
            onClick={() =>
              void run(async () => {
                store(await call(api.POST("/license/keys", { body: { key: key.trim() } })));
                change("");
                toast.success(t("settings.license.added"));
              })
            }
          >
            {t("settings.license.apply")}
          </Button>
        </div>
        {preview && (
          <section
            aria-label={t("settings.license.previewTitle")}
            className="flex flex-col gap-1 rounded-lg bg-muted/50 px-3 py-2 text-[13px]"
          >
            <h3 className="font-medium">{t("settings.license.previewTitle")}</h3>
            {preview.ok ? (
              <>
                <p>
                  {t("settings.license.previewChange", {
                    unit: unit(preview.after.metric),
                    used: preview.after.used,
                    before: preview.before.entitled,
                    after: preview.after.entitled,
                  })}{" "}
                  <StatusChip tone={TONE[preview.after.state]}>
                    {t(`settings.license.states.${preview.after.state}`)}
                  </StatusChip>
                </p>
                {preview.key && (
                  <p className="text-muted-foreground">
                    {t("settings.license.previewKey", {
                      id: preview.key.id,
                      quantity: preview.key.quantity,
                      unit: unit(preview.key.metric),
                      term: preview.key.term ? t(`settings.license.terms.${preview.key.term}`) : "",
                      state: t(`settings.license.keyStates.${preview.key.state}`),
                    })}
                  </p>
                )}
                {preview.retires && preview.retires.length > 0 && (
                  <p>{t("settings.license.previewRetires", { ids: preview.retires.join(", ") })}</p>
                )}
                {preview.after.shortfalls?.map((s) => (
                  <p key={s.at} className="text-warning-fg">
                    {t("settings.license.shortfall", {
                      date: date(s.at),
                      unit: unit(preview.after.metric),
                      entitled: s.entitled,
                      used: s.used,
                    })}
                  </p>
                ))}
              </>
            ) : (
              <p role="alert" className="text-destructive">
                {preview.error}
              </p>
            )}
          </section>
        )}
      </div>
    </SettingsCard>
  );
}

function ClusterId({ info, write }: { info: LicenseStatus; write: boolean }) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  return (
    <SettingsCard id="license-cluster" title={t("settings.license.clusterId")}>
      <SettingRow
        id="license-cluster-id"
        name={t("settings.license.clusterId")}
        description={t("settings.license.clusterIdShort")}
        value={<code className="font-mono text-xs">{info.cluster_id}</code>}
        control={<CopyButton text={info.cluster_id} label={t("settings.license.copyClusterId")} />}
      />
      {write && (
        <SettingRow
          id="license-report"
          name={t("settings.license.report")}
          description={t("settings.license.reportShort")}
          control={
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={busy}
              onClick={() => {
                setBusy(true);
                void call(api.GET("/license/report"))
                  .then((report) => {
                    const day = new Date().toISOString().slice(0, 10);
                    saveText(
                      `orbivisor-usage-${day}.json`,
                      JSON.stringify(report, null, 2) + "\n",
                      "application/json",
                    );
                  })
                  .catch((err: unknown) => toast.error(settingsError(t, err)))
                  .finally(() => setBusy(false));
              }}
            >
              {t("settings.license.download")}
            </Button>
          }
        />
      )}
    </SettingsCard>
  );
}
