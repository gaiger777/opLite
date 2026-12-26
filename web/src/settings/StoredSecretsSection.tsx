// 설정 › 잠금·신뢰·감사 › 저장된 비밀(계획 172): 클러스터에 저장된 비밀번호·토큰을 노드만 가진 키로 잠갔는지, 남은 일, 켜기와 키
// 바꾸기. 서버는 키와 비밀 값을 주지 않는다. 관리자만 그린다.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CopyButton } from "@/components/CopyButton";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { SettingRow, SettingsCard } from "@/settings/parts";

/** 서버 `node::SEALED_SECRETS` */
export const SEALED_SECRETS_FEATURE = "sealed-secrets";

const QUERY_KEY = ["cluster-secrets"];
const EXPOSURE = "orbivisorctl cluster secrets exposure";

export function StoredSecretsSection() {
  const api = useApi();
  const queryClient = useQueryClient();
  const { t } = useTranslation();
  const c = (key: string, values?: Record<string, unknown>) =>
    t(`settingsUi.storedSecrets.${key}`, values);
  const [asking, setAsking] = useState<"seal" | "rotate" | null>(null);
  // 켜기와 교체는 노드들이 키를 받으며 나아간다.
  const secrets = useQuery({
    queryKey: QUERY_KEY,
    queryFn: () => call(api.GET("/cluster/secrets")),
    refetchInterval: 5000,
  });
  const backup = useQuery({
    queryKey: ["state-backup", "for-secrets"],
    queryFn: () => call(api.GET("/cluster/state-backup")),
    enabled: asking === "seal",
  });
  const view = secrets.data;
  const started = view !== undefined && (view.sealed || view.next !== undefined);
  const nodes = (names: string[]) => ({ nodes: names.join(", ") });
  const left =
    view && started
      ? [
          view.next_lost && c("nextLost"),
          view.nodes_without_key.length > 0 && c("waitingNodes", nodes(view.nodes_without_key)),
          view.plain_records > 0 && c("plain", { count: view.plain_records }),
          view.old_key_records > 0 && c("oldKey", { count: view.old_key_records }),
        ].filter((line) => line !== false)
      : [];
  const busy = left.length > 0 || view?.next !== undefined;
  return (
    <SettingsCard
      id="stored-secrets"
      title={c("title")}
      sub={c("sub")}
      alert={secrets.error && <p className="text-sm text-danger-fg">{secrets.error.message}</p>}
    >
      {view && (
        <SettingRow
          id="stored-secrets-state"
          name={c("state")}
          description={c(view.sealed ? "onNote" : "offNote")}
          value={
            <StatusChip tone={view.sealed && !busy ? "success" : "warning"}>
              {c(busy ? "progress" : view.sealed ? "on" : "off")}
            </StatusChip>
          }
        >
          <div className="flex flex-col items-start gap-2">
            {(left.length > 0 || view.nodes_without_tpm.length > 0) && (
              <ul className="list-disc pl-5 text-xs text-muted-foreground">
                {left.map((line) => (
                  <li key={line} className="break-words">
                    {line}
                  </li>
                ))}
                {view.nodes_without_tpm.length > 0 && (
                  <li className="break-words">{c("noTpm", nodes(view.nodes_without_tpm))}</li>
                )}
              </ul>
            )}
            {(view.next === undefined || view.next_lost) && (
              <Button
                variant="outline"
                size="sm"
                onClick={() => setAsking(view.sealed ? "rotate" : "seal")}
              >
                {c(view.sealed ? "rotate" : "seal")}
              </Button>
            )}
            {started && (
              <>
                <p className="text-xs text-muted-foreground">{c("oldCopies")}</p>
                <div className="flex w-full min-w-0 items-center gap-2">
                  <code className="min-w-0 flex-1 rounded-md bg-muted px-2.5 py-1.5 font-mono text-xs break-all">
                    {EXPOSURE}
                  </code>
                  <CopyButton text={EXPOSURE} label={t("cluster.copyCommand")} />
                </div>
              </>
            )}
          </div>
        </SettingRow>
      )}
      {asking && (
        <ConfirmDialog
          open
          onOpenChange={(open) => !open && setAsking(null)}
          title={c(`${asking}Title`)}
          description={c(`${asking}Text`)}
          confirmLabel={c(asking)}
          onConfirm={async () => {
            await call(api.POST(`/cluster/secrets/${asking}`));
            await queryClient.invalidateQueries({ queryKey: QUERY_KEY });
          }}
        >
          {asking === "seal" && backup.data && backup.data.status.last_ok === undefined && (
            <p className="text-sm text-warning-fg">{c("noBackup")}</p>
          )}
        </ConfirmDialog>
      )}
    </SettingsCard>
  );
}
