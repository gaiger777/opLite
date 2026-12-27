import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ApiError, call, useApi } from "@/api/client";
import type { components } from "@/api/schema";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { errorMessage } from "@/i18n/errors";
import { PlanView, UPGRADES_KEY } from "@/settings/ClusterUpgradeSection";
import { BUNDLES_KEY, useUpdateBundles, type Bundle } from "@/settings/UpdateBundles";

type Schemas = components["schemas"];
type StateProblem = Schemas["StateProblem"];
type UpgradeOptions = Schemas["UpgradeOptions"];
type VmAction = Schemas["VmAction"];

/** 노드마다 같은 기록은 한 줄로 모은다(클러스터 상태는 어느 노드에서나 같다). */
function problemRows(bundle: Bundle): (StateProblem & { nodes: string[] })[] {
  const rows = new Map<string, StateProblem & { nodes: string[] }>();
  for (const n of bundle.nodes) {
    for (const p of n.rollback?.report?.problems ?? []) {
      const key = JSON.stringify([p.level, p.what, p.name, p.id, p.paths, p.reason]);
      const row = rows.get(key) ?? { ...p, nodes: [] };
      row.nodes.push(n.name);
      rows.set(key, row);
    }
  }
  return [...rows.values()].sort((a, b) =>
    a.level === b.level ? 0 : a.level === "unreadable" ? -1 : 1,
  );
}

/**
 * "이 판으로 되돌리기"(계획 179): 열면 노드마다 그 판의 바이너리로 지금 상태를 읽어 보게 하고(`check-rollback`), 끝나면 읽지 못하는
 * 기록·잃는 칸과 사전 점검·노드 차례를 보인다. 막는 점검이 없을 때만 시작한다.
 */
export function RollbackDialog({ bundle, onClose }: { bundle: Bundle; onClose(): void }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const [acceptLoss, setAcceptLoss] = useState(false);
  const [noMargin, setNoMargin] = useState(false);
  const [vmActions, setVmActions] = useState<Record<string, VmAction>>({});
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const path = { params: { path: { key: bundle.id } } };

  // 열 때마다 새로 확인한다: 지난 확인 뒤에 새 기능을 쓴 기록이 생겼을 수 있다.
  const asked = useQuery({
    queryKey: ["update-bundle-rollback", bundle.id],
    queryFn: async () => {
      const view = await call(api.POST("/update-bundles/{key}/actions/check-rollback", path));
      await queryClient.invalidateQueries({ queryKey: BUNDLES_KEY });
      return view;
    },
    staleTime: 0,
    gcTime: 0,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  const live = useUpdateBundles().data?.items.find((b) => b.id === bundle.id) ?? bundle;
  const checking = asked.isPending || live.nodes.some((n) => n.checking);
  const rows = checking ? [] : problemRows(live);
  const more = live.nodes.reduce((most, n) => Math.max(most, n.rollback?.report?.more ?? 0), 0);

  const options: UpgradeOptions = {
    packages: "file",
    bundle: bundle.id,
    restart: "auto",
    rollback: true,
    accept_loss: acceptLoss,
    allow_no_quorum_margin: noMargin,
    vm_actions: vmActions,
  };
  const checkedAt = live.nodes.map((n) => n.rollback?.at ?? 0);
  const plan = useQuery({
    queryKey: ["cluster-upgrades", "rollback-plan", options, checkedAt],
    queryFn: () => call(api.POST("/cluster-upgrades/preview", { body: options })),
    enabled: !checking && !asked.isError,
    placeholderData: (last) => last,
    gcTime: 0,
    retry: false,
  });
  const has = (code: string) => plan.data?.checks.some((c) => c.code === code) === true;

  async function start() {
    setBusy(true);
    setError(null);
    try {
      await call(api.POST("/cluster-upgrades", { body: options }));
      await queryClient.invalidateQueries({ queryKey: UPGRADES_KEY });
      onClose();
    } catch (err) {
      setError(errorMessage(t, err));
      // 점검이 그 사이 바뀌었으면 새 계획을 보인다.
      if (err instanceof ApiError && err.code === "upgrade_precheck_failed") {
        void plan.refetch();
      }
      setBusy(false);
    }
  }

  const failure =
    error ?? ((asked.error ?? plan.error) ? errorMessage(t, asked.error ?? plan.error) : null);
  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("settingsUi.rollback.title", { version: bundle.version })}</DialogTitle>
          <DialogDescription className="break-keep">
            {t("settingsUi.rollback.text", { version: bundle.version })}
          </DialogDescription>
        </DialogHeader>
        {!asked.isError && checking && (
          <p role="status" className="text-sm text-muted-foreground">
            {t("settingsUi.rollback.checking", { version: bundle.version })}
          </p>
        )}
        {rows.length > 0 && (
          <div className="flex flex-col gap-1.5">
            <h3 className="text-[13px] font-medium">{t("settingsUi.rollback.problems")}</h3>
            <ul
              className="flex flex-col gap-1.5 text-[12.5px]"
              aria-label={t("settingsUi.rollback.problems")}
            >
              {rows.map((p) => (
                <li
                  key={`${p.level} ${p.what} ${p.id ?? p.name} ${p.nodes[0]}`}
                  className="flex flex-wrap items-start gap-2"
                >
                  <StatusChip tone={p.level === "unreadable" ? "danger" : "warning"}>
                    {t(`settingsUi.rollback.level.${p.level}`)}
                  </StatusChip>
                  <span className="min-w-0 flex-1 break-words">
                    {p.what} <span className="font-medium">{p.name}</span>
                    <span className="text-muted-foreground">
                      {" "}
                      {(p.paths ?? []).length > 0 ? p.paths!.join(", ") : p.reason} (
                      {p.nodes.join(", ")})
                    </span>
                  </span>
                </li>
              ))}
            </ul>
            {more > 0 && (
              <p className="text-xs text-muted-foreground">
                {t("settingsUi.rollback.more", { count: more })}
              </p>
            )}
          </div>
        )}
        {!checking && plan.data && (
          <PlanView
            plan={plan.data}
            write
            onChoose={(vm, action) => setVmActions({ ...vmActions, [vm]: action })}
          />
        )}
        {!checking && (has("rollback_lossy") || acceptLoss) && (
          <div className="flex items-center gap-2">
            <Checkbox
              id="rollback-accept-loss"
              checked={acceptLoss}
              onCheckedChange={(on) => setAcceptLoss(on === true)}
            />
            <Label htmlFor="rollback-accept-loss" className="text-[12.5px] font-medium">
              {t("settingsUi.rollback.acceptLoss")}
            </Label>
          </div>
        )}
        {!checking && (has("quorum_margin") || noMargin) && (
          <div className="flex items-center gap-2">
            <Checkbox
              id="rollback-no-margin"
              checked={noMargin}
              onCheckedChange={(on) => setNoMargin(on === true)}
            />
            <Label htmlFor="rollback-no-margin" className="text-[12.5px] font-medium">
              {t("settingsUi.upgrade.allowNoMargin")}
            </Label>
          </div>
        )}
        {failure && (
          <p role="alert" className="text-sm text-destructive">
            {failure}
          </p>
        )}
        <DialogFooter>
          <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            disabled={busy || checking || plan.isFetching || plan.data?.can_start !== true}
            onClick={() => void start()}
          >
            {t("settingsUi.rollback.start")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
