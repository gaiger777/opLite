// 설정 › 잠금·신뢰·감사 › 클러스터 CA(계획 171): CA 키가 복구 코드로 잠겼는지, 도는 교체의 단계와 기다리는 것, 서명을 기다리는
// 노드 인증서. 바꾸는 일은 모두 관리자 컴퓨터의 `orbivisorctl`이 하므로 여기서는 돌릴 명령만 보인다. 관리자만 그린다.
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { CopyButton } from "@/components/CopyButton";
import { StatusChip } from "@/components/StatusChip";
import { SettingRow, SettingsCard } from "@/settings/parts";

/** 서버 `node::CA_LOCK` */
export const CA_LOCK_FEATURE = "ca-lock";

function Command({ text }: { text: string }) {
  const { t } = useTranslation();
  return (
    <div className="flex min-w-0 items-center gap-2">
      <code className="min-w-0 flex-1 rounded-md bg-muted px-2.5 py-1.5 font-mono text-xs break-all">
        {text}
      </code>
      <CopyButton text={text} label={t("cluster.copyCommand")} />
    </div>
  );
}

export function ClusterCaSection() {
  const api = useApi();
  const { t } = useTranslation();
  const c = (key: string, values?: Record<string, unknown>) =>
    t(`settingsUi.clusterCa.${key}`, values);
  // 교체는 노드가 하나씩 다시 시작하며 나아간다.
  const refetchInterval = 5000;
  const rotation = useQuery({
    queryKey: ["cluster-ca", "rotation"],
    queryFn: () => call(api.GET("/cluster/ca/rotation")),
    refetchInterval,
  });
  const requests = useQuery({
    queryKey: ["cluster-ca", "requests"],
    queryFn: () => call(api.GET("/cluster/ca/requests")),
    refetchInterval,
  });
  const view = rotation.data;
  const running = view?.rotation;
  const locked = view?.locked !== undefined;
  const waiting = (requests.data?.requests ?? []).filter((r) => !r.signed);
  const error = rotation.error ?? requests.error;
  return (
    <SettingsCard
      id="cluster-ca"
      title={c("title")}
      sub={c("sub")}
      alert={error && <p className="text-sm text-danger-fg">{error.message}</p>}
    >
      {view && (
        <SettingRow
          id="cluster-ca-key"
          name={c("key")}
          description={c(locked ? "lockedNote" : "unlockedNote")}
          value={
            <StatusChip tone={locked ? "success" : "warning"}>
              {c(locked ? "locked" : "unlocked")}
            </StatusChip>
          }
        >
          {!locked && !running && <Command text="orbivisorctl cluster ca rotate" />}
        </SettingRow>
      )}
      {view && running && (
        <SettingRow
          id="cluster-ca-rotation"
          name={c("rotation")}
          description={c(`step.${running.step}`)}
          value={
            <StatusChip tone={view.waiting.length > 0 ? "warning" : "success"}>
              {view.waiting.length > 0 ? c("inProgress") : c("stepDone")}
            </StatusChip>
          }
        >
          <div className="flex flex-col gap-2">
            {view.waiting.length > 0 && (
              <ul className="list-disc pl-5 text-xs text-muted-foreground">
                {view.waiting.map((w) => (
                  <li key={w} className="break-words">
                    {w}
                  </li>
                ))}
              </ul>
            )}
            <Command
              text={`orbivisorctl cluster ca rotate${
                running.step === "abort"
                  ? " --abort"
                  : running.step === "reissue" && view.waiting.length === 0
                    ? " --finish"
                    : ""
              }`}
            />
          </div>
        </SettingRow>
      )}
      {waiting.length > 0 && !running && (
        <SettingRow
          id="cluster-ca-requests"
          name={c("requests")}
          description={c("requestsNote")}
          value={<StatusChip tone="warning">{c("count", { count: waiting.length })}</StatusChip>}
        >
          <div className="flex flex-col gap-2">
            <ul className="list-disc pl-5 text-xs text-muted-foreground">
              {waiting.map((r) => (
                <li key={r.id} className="break-words">
                  {`${r.node_name} · ${c(`purpose.${r.request.purpose}`)} · ${r.request.names.join(", ")}`}
                </li>
              ))}
            </ul>
            <Command text="orbivisorctl cluster ca sign" />
          </div>
        </SettingRow>
      )}
    </SettingsCard>
  );
}
