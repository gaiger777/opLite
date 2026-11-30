import { useQueryClient } from "@tanstack/react-query";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useSettings } from "@/api/live";
import type { TelemetryReport } from "@/api/types";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { InfoButton } from "@/components/InfoButton";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { formatTime } from "@/lib/format";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError, storeSettings } from "@/settings/save";

/**
 * 일반 카드: 옵트인 텔레메트리(사용 통계 보내기)와 보고 받을 주소. 켜기 전에는 지금 보낼 보고를 그대로 보여 주고
 * 확인을 받는다 — 확인하면 저장 막대에 "켜기"가 들고, 저장하면 켜진다. 상태(id, 마지막 전송, 오류)는 리더가 설정
 * status에 적는다. 보고 ID 새로 만들기는 설정 값이 아니라 동작이라 바로 한다.
 */
export function TelemetrySection({ write, order }: { write: boolean; order: number }) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const busy = useSettingsBusy();
  // 입력하기 전에는 서버의 값을 보인다.
  const [endpoint, setEndpoint] = useState<string | null>(null);
  const [enabledDraft, setEnabledDraft] = useState<boolean | null>(null);
  const [editing, setEditing] = useState(false);
  const [preview, setPreview] = useState<TelemetryReport | null>(null);
  const [acting, setActing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const spec = settings.data?.spec.telemetry;
  const status = settings.data?.status.telemetry;
  const enabled = spec?.enabled ?? false;
  const saved = spec?.endpoint ?? "";
  const typed = endpoint ?? saved;
  const on = enabledDraft ?? enabled;
  const endpointChanged = typed.trim() !== saved;
  const title = t("settingsUi.general.title");

  useSaveUnit({
    id: "general",
    order,
    title,
    changes: [
      ...(on !== enabled ? [t("settingsUi.general.telemetry")] : []),
      ...(endpointChanged ? [t("settings.telemetry.endpoint")] : []),
    ],
    async save(latest) {
      setError(null);
      try {
        // 켜기는 입력한 끝점으로 보내야 하므로 함께 보낸다.
        await patchSettings(queryClient, latest.revision, {
          telemetry: {
            ...(on !== enabled && { enabled: on }),
            ...(endpointChanged && { endpoint: typed.trim() }),
          },
        });
        setEnabledDraft(null);
        setEndpoint(null);
        setEditing(false);
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard() {
      setEnabledDraft(null);
      setEndpoint(null);
      setEditing(false);
      setError(null);
    },
  });

  if (!settings.data) {
    return null;
  }

  async function act(action: () => Promise<void>, done?: string) {
    setActing(true);
    setError(null);
    try {
      await action();
      if (done) {
        toast.success(done);
      }
    } catch (err) {
      setError(settingsError(t, err));
    } finally {
      setActing(false);
    }
  }

  const disabled = !write || busy || acting;
  return (
    <SettingsCard
      id="general"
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
        id="telemetry"
        name={t("settingsUi.general.telemetry")}
        description={t("settingsUi.general.telemetryShort")}
        control={
          <>
            <InfoButton
              topic="settings.telemetry"
              label={t("settings.telemetry.title")}
              line={t("settings.telemetry.intro")}
            />
            <Switch
              ref={toggle}
              aria-labelledby="setting-telemetry-name"
              checked={on}
              disabled={disabled}
              onCheckedChange={(next) => {
                if (!next) {
                  setEnabledDraft(enabled ? false : null);
                } else if (enabled) {
                  setEnabledDraft(null);
                } else {
                  // 켜기 전에 보낼 내용을 보여 준다.
                  void act(async () => setPreview(await call(api.GET("/telemetry/preview"))));
                }
              }}
            />
          </>
        }
      >
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-[12.5px]">
          <dt className="text-muted-foreground">{t("common.state")}</dt>
          <dd>
            {enabled ? t("settings.telemetry.on") : t("settings.telemetry.off")}
            {on && !enabled && (
              <span className="text-muted-foreground">
                {" "}
                — {t("settingsUi.general.telemetryPending")}
              </span>
            )}
          </dd>
          <dt className="text-muted-foreground">{t("settings.telemetry.id")}</dt>
          <dd className="font-mono text-xs">{status?.id ?? "—"}</dd>
          <dt className="text-muted-foreground">{t("settings.telemetry.lastSent")}</dt>
          <dd>
            {status?.last_sent_at
              ? formatTime(new Date(status.last_sent_at * 1000), i18n.language)
              : t("settings.telemetry.never")}
          </dd>
          {status?.last_error && (
            <>
              <dt className="text-muted-foreground">{t("settings.telemetry.lastError")}</dt>
              <dd className="text-destructive">{status.last_error}</dd>
            </>
          )}
        </dl>
        {write && (
          <div>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={disabled}
              onClick={() =>
                void act(async () => {
                  storeSettings(queryClient, await call(api.POST("/telemetry/reset-id")));
                }, t("settings.telemetry.idReset"))
              }
            >
              {t("settings.telemetry.resetId")}
            </Button>
          </div>
        )}
      </SettingRow>
      <SettingRow
        id="telemetryEndpoint"
        name={t("settings.telemetry.endpoint")}
        description={t("settingsUi.general.endpointShort")}
        value={typed.trim() || t("settings.telemetry.buildDefault")}
        canChange={write}
        open={editing}
        onOpenChange={setEditing}
      >
        <Field
          id="settings-telemetry-endpoint"
          label={t("settings.telemetry.endpoint")}
          hideLabel
          help={t("settings.telemetry.endpointHint")}
        >
          {(a11y) => (
            <Input
              id="settings-telemetry-endpoint"
              type="url"
              placeholder="https://"
              value={typed}
              disabled={disabled}
              onChange={(e) => setEndpoint(e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      </SettingRow>
      {preview && (
        <FormDialog
          title={t("settings.telemetry.previewTitle")}
          description={`${t("settings.telemetry.previewDescription")} ${t("settingsUi.general.telemetryPending")}`}
          submitLabel={t("settings.telemetry.confirmEnable")}
          returnFocus={toggle}
          onClose={() => setPreview(null)}
          onSubmit={async () => setEnabledDraft(true)}
        >
          <pre className="max-h-80 overflow-auto rounded-md bg-muted p-2 font-mono text-xs">
            {JSON.stringify(preview, null, 2)}
          </pre>
        </FormDialog>
      )}
    </SettingsCard>
  );
}
