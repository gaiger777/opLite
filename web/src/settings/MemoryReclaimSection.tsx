import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useList, useSettings } from "@/api/live";
import { InfoButton } from "@/components/InfoButton";
import { Switch } from "@/components/ui/switch";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { patchSettings, settingsError } from "@/settings/save";
import { clusterHas } from "@/storage/san";

/** 모든 노드가 알아야 하는 기능(계획 188) */
export const RECLAIM_FEATURE = "memory-reclaim";

/** 메모리 회수 카드(계획 188): 노드의 메모리가 부족할 때 VM이 덜 쓰는 메모리를 보장 메모리까지 되찾는다. */
export function MemoryReclaimSection({ write, order }: { write: boolean; order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const nodes = useList("node");
  const busy = useSettingsBusy();
  const [chosen, setChosen] = useState<boolean | null>(null);
  const [error, setError] = useState<string | null>(null);
  const enabled = settings.data?.spec.memory_reclaim?.enabled ?? false;
  const on = chosen ?? enabled;
  const title = t("settingsUi.reclaim.title");

  useSaveUnit({
    id: "memory-reclaim",
    order,
    title,
    changes: on !== enabled ? [title] : [],
    async save(latest) {
      setError(null);
      try {
        await patchSettings(queryClient, latest.revision, { memory_reclaim: { enabled: on } });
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

  if (!settings.data || !clusterHas(nodes.data, RECLAIM_FEATURE)) {
    return null;
  }
  return (
    <SettingsCard
      id="memory-reclaim"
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
        id="memory-reclaim"
        name={title}
        description={t("settingsUi.reclaim.short")}
        value={on ? t("settingsUi.reclaim.on") : t("settingsUi.reclaim.off")}
        badge={on ? "recommended" : "changed"}
        control={
          <>
            <InfoButton
              topic="settings.memoryReclaim"
              label={title}
              line={t("settingsUi.reclaim.short")}
            />
            <Switch
              aria-labelledby="setting-memory-reclaim-name"
              checked={on}
              disabled={!write || busy}
              onCheckedChange={(next) => setChosen(next === enabled ? null : next)}
            />
          </>
        }
      />
    </SettingsCard>
  );
}
