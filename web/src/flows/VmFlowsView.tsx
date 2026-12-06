import { Eye, Waypoints } from "lucide-react";
import { lazy, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { EmptyState } from "@/components/EmptyState";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { Label } from "@/components/ui/label";
import { isForbidden, isOldServer, useFlows, useFlowWatches } from "@/flows/api";
import { Badges, WatchBand } from "@/flows/bands";
import { FlowTable } from "@/flows/FlowTable";
import { flowQuery, periodOfRange, watchCovers, watchSummary } from "@/flows/model";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { useNow } from "@/lib/useNow";

// 관측 빠른 카드는 처음 펼칠 때 받는다(만들기 개편 CX-7)
const WatchCard = lazy(() => import("@/flows/create/load").then((m) => m.loadWatchCard()));

/**
 * VM 모니터의 "흐름" 보기(설계 §11): 이 VM의 흐름 표(기간은 모니터 범위 — 1년은 30일), "막힘만" 거르기, 이 VM을 덮는 관측 띠와
 * "이 VM 관측" 단추. 흐름 화면으로 이 VM 범위를 열 수 있다.
 */
export function VmFlowsView({ vm, range }: { vm: Vm; range: string }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const [deniedOnly, setDeniedOnly] = useState(false);
  // VM 범위의 관측 빠른 카드(null은 아직 연 적 없음)
  const [watching, setWatching] = useState<boolean | null>(null);
  const watchButton = useRef<HTMLButtonElement>(null);
  const now = useNow(60_000);
  const { live, query } = flowQuery(
    { kind: "vm", id: vm.id },
    periodOfRange(range),
    { groupBy: "flow", ...(deniedOnly && { verdict: "deny,would_deny" }) },
    now,
  );
  const flows = useFlows(live, query);
  const watches = useFlowWatches();
  // 이 VM을 덮는 관측만 띠에 센다
  const folderPath = useFolderPaths();
  const networks = useList("network");
  const groups = useList("security-group");
  const names = {
    folderPath,
    network: (id: string) => networks.data?.find((n) => n.id === id)?.name,
    group: (id: string) => groups.data?.find((g) => g.id === id)?.name,
  };
  const mine = (watches.data ?? []).filter((w) => watchCovers(w.spec.scope, vm, names));
  const summary = watchSummary(mine, Math.floor(now / 1000));
  if (isOldServer(flows.error) || isForbidden(flows.error)) {
    const old = isOldServer(flows.error);
    return (
      <EmptyState
        icon={Waypoints}
        title={old ? t("flows.empty.oldTitle") : t("flows.empty.forbiddenTitle")}
        description={old ? t("flows.empty.old") : t("flows.empty.forbidden")}
        help="flows.page"
      />
    );
  }
  return (
    <div className="flex flex-col gap-3">
      <WatchBand summary={summary} loading={watches.isPending} />
      <div className="flex flex-wrap items-center gap-3">
        <div className="flex items-center gap-2">
          <Switch id="vm-flows-denied" checked={deniedOnly} onCheckedChange={setDeniedOnly} />
          <Label htmlFor="vm-flows-denied">{t("flows.vm.deniedOnly")}</Label>
        </div>
        <div className="ml-auto flex flex-wrap items-center gap-2">
          <Button variant="outline" size="sm" asChild>
            <Link to={`/flows?vm=${encodeURIComponent(vm.id)}`}>{t("flows.vm.openAll")}</Link>
          </Button>
          {perms.anywhere("network.flows") && (
            <Button ref={watchButton} variant="outline" size="sm" onClick={() => setWatching(true)}>
              <Eye />
              {t("flows.vm.watch")}
            </Button>
          )}
        </div>
      </div>
      {watching !== null && (
        <Suspense fallback={null}>
          <WatchCard
            scope={{ kind: "vm", id: vm.id }}
            open={watching}
            onOpenChange={(o) => {
              setWatching(o);
              if (!o) {
                setTimeout(() => watchButton.current?.focus());
              }
            }}
          />
        </Suspense>
      )}
      {flows.data && <Badges res={flows.data} />}
      <FlowTable
        id="vm-flows"
        label={t("flows.vm.tableLabel", { name: vm.name })}
        rows={flows.data?.rows ?? []}
        groupBy="flow"
        hideVm
        query={flows}
        empty={t("flows.empty.rows")}
        emptyState={
          <EmptyState
            icon={Waypoints}
            title={t("flows.empty.rows")}
            description={
              summary.active.length === 0 ? t("flows.empty.noWatch") : t("flows.empty.rowsHint")
            }
            help="flows.page"
          />
        }
      />
    </div>
  );
}
