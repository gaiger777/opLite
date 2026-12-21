import { useQuery, useQueryClient } from "@tanstack/react-query";
import { TriangleAlert } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { CLUSTER_REFRESH_MS } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Button } from "@/components/ui/button";

type Failover = components["schemas"]["FailoverStatus"];

export const FAILOVER_KEY = ["cluster", "failover"] as const;

/** 상대 노드가 답하는지: 답함, N초째 답 없음, 아직 묻지 않음 */
export function peerState(view: Failover): "answers" | "silent" | "unknown" {
  if (view.peer_reachable === undefined) {
    return "unknown";
  }
  return view.peer_reachable ? "answers" : "silent";
}

/**
 * 노드 2대 자동 넘겨받기(계획 142): 이 화면이 붙은 노드의 자리(주·대기·붙잡힘), 상대가 답하는지, 넘겨받지 못하는
 * 까닭(펜싱 없음·실패)과 손으로 올리기. 노드 2대가 아니면(`off`) 그리지 않는다.
 */
export function FailoverPanel() {
  const { t } = useTranslation();
  const client = useApi();
  const queryClient = useQueryClient();
  const perms = usePermissions();
  const [promoting, setPromoting] = useState(false);
  const query = useQuery({
    queryKey: FAILOVER_KEY,
    queryFn: () => call(client.GET("/cluster/failover")),
    refetchInterval: CLUSTER_REFRESH_MS,
    enabled: perms.has("cluster.read"),
  });
  const view = query.data;
  if (!view || view.role === "off") {
    return null;
  }
  const peer = view.peer ?? "?";
  const state = peerState(view);
  return (
    <div
      data-failover
      role="group"
      aria-label={t("settingsUi.failover.title")}
      className="flex flex-col gap-1.5 rounded-lg bg-muted/50 px-3 py-2.5 text-[12.5px]"
    >
      <p className="font-medium">{t(`settingsUi.failover.role.${view.role}`, { peer })}</p>
      <p className="text-muted-foreground">
        {state === "silent" && view.unreachable_secs !== undefined
          ? t("settingsUi.failover.silentFor", { peer, secs: view.unreachable_secs })
          : t(`settingsUi.failover.peer.${state}`, { peer })}
      </p>
      {view.role !== "primary" && view.takeover_after_secs !== undefined && (
        <p className="text-muted-foreground">
          {t("settingsUi.failover.after", { secs: view.takeover_after_secs })}
        </p>
      )}
      {view.problem && (
        <p data-failover-problem className="flex items-start gap-1 text-warning-fg">
          <TriangleAlert aria-hidden className="mt-0.5 size-3.5 shrink-0" />
          {t(`settingsUi.failover.problem.${view.problem}`, { peer })}
        </p>
      )}
      {view.can_promote && perms.has("cluster.admin") && (
        <div>
          <Button size="sm" variant="outline" onClick={() => setPromoting(true)}>
            {t("settingsUi.failover.promote")}
          </Button>
        </div>
      )}
      <ConfirmDialog
        open={promoting}
        onOpenChange={setPromoting}
        title={t("settingsUi.failover.promoteTitle")}
        description={t("settingsUi.failover.promoteWarn", { peer })}
        confirmLabel={t("settingsUi.failover.promote")}
        typeToConfirm={peer}
        onConfirm={async () => {
          await call(client.POST("/cluster/promote", { body: { confirm: peer } }));
          await queryClient.invalidateQueries({ queryKey: FAILOVER_KEY });
        }}
      />
    </div>
  );
}
