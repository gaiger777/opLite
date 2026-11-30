import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useSettings } from "@/api/live";
import { CopyButton } from "@/components/CopyButton";
import { InfoButton } from "@/components/InfoButton";
import { Switch } from "@/components/ui/switch";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

/** 노드마다 긁을 주소(이 노드의 것을 예로 보인다) */
export function scrapeUrl(): string {
  return `${window.location.origin}/api/v1/metrics`;
}

/** Prometheus `scrape_configs` 예. 노드마다 대상 하나, 토큰은 viewer 이상의 API 토큰이다. */
export function scrapeConfig(): string {
  const host = window.location.host;
  return [
    "scrape_configs:",
    "  - job_name: orbivisor",
    "    scheme: https",
    "    metrics_path: /api/v1/metrics",
    "    authorization:",
    "      credentials_file: /etc/prometheus/orbivisor.token",
    "    tls_config:",
    "      ca_file: /etc/prometheus/orbivisor-ca.pem",
    "    static_configs:",
    `      - targets: ["${host}"]`,
  ].join("\n");
}

/** 모니터링 연동 카드: Prometheus 끝점(`GET /api/v1/metrics`) 켜기·끄기(저장 막대로)와 스크레이프 예 */
export function PrometheusSection({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const busy = useSettingsBusy();
  const [chosen, setChosen] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const enabled = settings.data?.spec.prometheus?.enabled ?? false;
  const on = chosen ?? enabled;
  const title = t("settingsUi.monitoring.title");

  useSaveUnit({
    id: "monitoring",
    order,
    title,
    changes: on !== enabled ? [t("settings.prometheus.title")] : [],
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, { prometheus: { enabled: on } });
        setChosen(null);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setChosen(null);
      setError(null);
    },
  });

  if (!settings.data) {
    return null;
  }
  return (
    <SettingsCard
      id="monitoring"
      title={title}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="prometheus"
        name={t("settings.prometheus.title")}
        description={t("settingsUi.monitoring.prometheusShort")}
        value={on ? t("settings.prometheus.on") : t("settings.prometheus.off")}
        badge={on ? undefined : "default"}
        control={
          <>
            <InfoButton
              topic="settings.prometheus"
              label={t("settings.prometheus.title")}
              line={t("settings.prometheus.intro")}
            />
            <Switch
              aria-labelledby="setting-prometheus-name"
              checked={on}
              disabled={!write || busy}
              onCheckedChange={(next) => setChosen(next === enabled ? null : next)}
            />
          </>
        }
      >
        <p className="text-[12.5px] text-muted-foreground">{t("settings.prometheus.intro")}</p>
        <dl className="grid grid-cols-[auto_1fr] items-center gap-x-4 gap-y-1 text-[12.5px]">
          <dt className="text-muted-foreground">{t("settings.prometheus.url")}</dt>
          <dd className="flex min-w-0 items-center gap-2">
            <code className="font-mono text-xs break-all">{scrapeUrl()}</code>
            <CopyButton text={scrapeUrl()} label={t("settings.prometheus.copyUrl")} />
          </dd>
        </dl>
        <p className="text-[12.5px] text-muted-foreground">{t("settings.prometheus.auth")}</p>
        {/* 설정 예시는 접어 둔다(설정 화면의 절반을 차지하지 않게 — 리뷰 1 작음 4). 복사는 접은 채로도 된다. */}
        <div className="flex items-start gap-2">
          <details className="min-w-0 flex-1 text-[12.5px]">
            <summary className="cursor-pointer py-1 text-muted-foreground select-none hover:text-foreground">
              {t("settings.prometheus.showExample")}
            </summary>
            <pre
              aria-label={t("settings.prometheus.example")}
              className="mt-1 min-w-0 overflow-x-auto rounded-md bg-muted p-2 font-mono text-xs"
            >
              {scrapeConfig()}
            </pre>
          </details>
          <CopyButton text={scrapeConfig()} label={t("settings.prometheus.copyExample")} />
        </div>
      </SettingRow>
    </SettingsCard>
  );
}
