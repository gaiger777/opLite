// 설정 › 일반 › 클러스터 이름(계획 174): 화면·알림·다른 클러스터에 보이는 이름. 쿠버네티스 region은 처음 이름 그대로다.
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { CLUSTER_KEY, useCluster } from "@/api/live";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { useSaveUnit, useSettingsBusy } from "@/settings/draft";
import { SettingRow, SettingsCard } from "@/settings/parts";
import { settingsError } from "@/settings/save";

/** 서버 `node::CLUSTER_RENAME` */
export const CLUSTER_RENAME_FEATURE = "cluster-rename";

export function ClusterNameSection({ order }: { order: number }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const cluster = useCluster();
  const busy = useSettingsBusy();
  const [draft, setDraft] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const saved = cluster.data?.name ?? "";
  const name = (draft ?? saved).trim();
  const title = t("settingsUi.clusterName.title");

  function reset() {
    setDraft(null);
    setEditing(false);
    setError(null);
  }

  useSaveUnit({
    id: "cluster-name",
    order,
    title,
    own: true,
    changes: name !== saved ? [title] : [],
    async save() {
      setError(null);
      try {
        await call(api.PUT("/cluster/name", { body: { name } }));
        await queryClient.invalidateQueries({ queryKey: CLUSTER_KEY });
        reset();
      } catch (err) {
        setError(settingsError(t, err));
        throw err;
      }
    },
    discard: reset,
  });

  if (!cluster.data) {
    return null;
  }
  return (
    <SettingsCard
      id="cluster-name"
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
        id="clusterName"
        name={title}
        description={t("settingsUi.clusterName.description")}
        value={name}
        canChange
        open={editing}
        onOpenChange={setEditing}
      >
        <Field
          id="settings-cluster-name"
          label={title}
          hideLabel
          help={t("settingsUi.clusterName.help")}
        >
          {(a11y) => (
            <Input
              id="settings-cluster-name"
              value={draft ?? saved}
              maxLength={63}
              disabled={busy}
              onChange={(e) => setDraft(e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      </SettingRow>
    </SettingsCard>
  );
}
