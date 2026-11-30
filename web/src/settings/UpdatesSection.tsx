import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useSettings, useSubscription } from "@/api/live";
import type { Channel } from "@/api/types";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { ChoiceCards, SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";

const CHANNELS: Channel[] = ["stable", "testing", "enterprise"];

/** 업데이트 카드: 채널을 선택 카드로 고른다. enterprise는 구독이 active일 때만(서버도 확인한다). */
export function UpdatesSection({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const subscription = useSubscription();
  const busy = useSettingsBusy();
  // 고르기 전에는 서버의 값을 보인다(watch로 바뀌어도 따라간다).
  const [chosen, setChosen] = useState<Channel | null>(null);
  const [error, setError] = useState<string | null>(null);
  const current = settings.data?.spec.updates?.channel ?? "stable";
  const channel = chosen ?? current;
  const subscribed = subscription.data?.state === "active";
  const title = t("settings.updates");

  useSaveUnit({
    id: "updates",
    order,
    title,
    changes: channel !== current ? [t("settings.channel")] : [],
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, { updates: { channel } });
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
      id="updates"
      title={title}
      sub={t("settingsUi.allNodes")}
      alert={
        error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )
      }
    >
      <SettingRow
        id="channel"
        name={t("settings.channel")}
        description={t("settingsUi.updates.channelShort")}
        badge={channel === "stable" ? "default" : undefined}
      >
        <ChoiceCards<Channel>
          name="settings-channel"
          labelledBy="setting-channel-name"
          describedBy="settings-channel-hint"
          value={channel}
          disabled={!write || busy}
          onChange={setChosen}
          choices={CHANNELS.map((c) => ({
            value: c,
            label: t(`settings.channels.${c}`),
            description: t(`settingsUi.updates.choice.${c}`),
            disabled: c === "enterprise" && !subscribed,
          }))}
        />
        <p id="settings-channel-hint" className="text-xs text-muted-foreground">
          {subscribed
            ? t("settings.channelHint")
            : `${t("settings.channelHint")} ${t("settings.enterpriseHint")}`}
        </p>
      </SettingRow>
    </SettingsCard>
  );
}
