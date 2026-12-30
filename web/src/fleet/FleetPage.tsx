import { useQuery } from "@tanstack/react-query";
import { cn } from "cn";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { ApiError, api, call } from "@/api/client";
import { usePermissions } from "@/auth/usePermissions";
import { EmptyState } from "@/components/EmptyState";
import { ListPending } from "@/components/ListPending";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { UsageBar } from "@/components/UsageBar";
import {
  clusterHref,
  clusterLoad,
  FLEET_REFRESH_MS,
  type FleetCluster,
  fleetTotals,
  FRESH_TONE,
  inDoubt,
  TILE_LIMIT,
  tilesShown,
} from "@/fleet/model";
import { useMoves } from "@/fleet/MovesPage";
import { NodeTiles, TileLegend } from "@/fleet/NodeTiles";
import { formatBytes, formatMib, formatRelative } from "@/lib/format";
import { useNow } from "@/lib/useNow";
import { stateHint } from "@/stateHints/stateHint";

export const FLEET_KEY = ["fleet"] as const;

/** `GET /fleet`(허브 리더의 캐시 + 이 클러스터). 리더에 닿지 않으면(503) 마지막 답을 그대로 둔다. */
export function useFleet() {
  return useQuery({
    queryKey: FLEET_KEY,
    queryFn: () => call(api.GET("/fleet")),
    refetchInterval: FLEET_REFRESH_MS,
    retry: (count, error) => !(error instanceof ApiError && error.status < 500) && count < 1,
  });
}

/** 화면이 열리지 않는 까닭(업그레이드 중·옛 서버) — 없으면 `null` */
function blockedKey(error: unknown): string | null {
  if (!(error instanceof ApiError)) return null;
  if (error.code === "cluster_upgrading") return "fleet.upgradingCluster";
  if (error.status === 404 && error.code !== "remote_not_found") return "fleet.oldServer";
  return null;
}

/**
 * 전체 클러스터 › 개요(설계 §7.2): 위 합 띠(클러스터·노드·VM·경보·옮기는 중)와 클러스터 카드(이름·판·신선함 칩·숫자·CPU·메모리·
 * 저장 막대·노드 건강 칸). 카드·칸을 누르면 그 클러스터의 화면으로 들어간다(원격은 중계 위 — `/fleet/c/<원격>`). 휴대폰은 카드
 * 목록이고 칸은 접는다.
 */
export function FleetPage() {
  const { t } = useTranslation();
  const fleet = useFleet();
  const admin = usePermissions().has("cluster.admin");
  const blocked = blockedKey(fleet.error);
  const clusters = fleet.data?.clusters ?? [];
  const tiles = tilesShown(clusters);
  // 풀어야 하는 옮기기(계획 90-9 — 설계 §8.9): 옛 서버(404)면 띠 없음
  const doubt = (useMoves(!blocked).data ?? []).filter(inDoubt);
  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        nav="/fleet"
        description={t("fleet.intro")}
        actions={
          admin && (
            <Button asChild>
              <Link to="/fleet/connections">{t("fleet.addRemote")}</Link>
            </Button>
          )
        }
      />
      {blocked ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t(blocked)}
        </p>
      ) : !fleet.data ? (
        <ListPending error={fleet.error} />
      ) : (
        <>
          {fleet.error !== null && (
            <p
              role="alert"
              className="rounded-md bg-warning-soft px-3 py-2 text-sm text-warning-fg"
            >
              {t("fleet.unavailable")}
            </p>
          )}
          {doubt.length > 0 && (
            <p
              role="alert"
              className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-md border border-danger bg-danger-soft text-danger-fg px-3 py-2 text-sm"
            >
              <span className="font-medium">
                {t("fleet.moves.doubtTitle", { count: doubt.length })}
              </span>
              <Link to="/fleet/moves" className="underline underline-offset-4">
                {t("fleet.moves.open")}
              </Link>
            </p>
          )}
          <Totals clusters={clusters} />
          {tiles.shown ? (
            <TileLegend />
          ) : (
            <p className="text-sm text-muted-foreground">
              {t("fleet.tilesOff", { count: tiles.count, limit: TILE_LIMIT })}
            </p>
          )}
          <ul className="grid grid-cols-1 gap-4 lg:grid-cols-2 2xl:grid-cols-3">
            {clusters.map((cluster) => (
              <li key={cluster.remote ?? ""}>
                <ClusterCard cluster={cluster} tiles={tiles.shown} />
              </li>
            ))}
          </ul>
          {clusters.every((c) => !c.remote) && (
            <EmptyState title={t("fleet.empty")} description={t("fleet.emptyHint")} />
          )}
        </>
      )}
    </div>
  );
}

/** 위 합 띠 */
function Totals({ clusters }: { clusters: readonly FleetCluster[] }) {
  const { t } = useTranslation();
  const sum = fleetTotals(clusters);
  const items = [
    ["clusters", String(sum.clusters)],
    ["nodes", t("fleet.of", { a: sum.nodesOnline, b: sum.nodes })],
    ["vms", t("fleet.of", { a: sum.vmsRunning, b: sum.vms })],
    ["alerts", t("fleet.alertCounts", { critical: sum.critical, warning: sum.warning })],
    ["moving", String(sum.moving)],
  ] as const;
  return (
    <dl
      aria-label={t("fleet.totals.label")}
      className="grid grid-cols-2 gap-px overflow-hidden rounded-lg border bg-border sm:grid-cols-3 lg:grid-cols-5"
    >
      {items.map(([key, value]) => (
        <div key={key} className="flex flex-col gap-0.5 bg-card px-4 py-3">
          <dt className="text-xs text-muted-foreground">{t(`fleet.totals.${key}`)}</dt>
          <dd
            className={cn(
              "text-lg font-semibold tabular-nums",
              key === "alerts" && sum.critical > 0 && "text-danger-fg",
            )}
          >
            {value}
          </dd>
        </div>
      ))}
    </dl>
  );
}

/** 신선함 칩(오래됐거나 닿지 않으면 받은 때를 덧붙임) */
export function FreshChip({ cluster }: { cluster: Pick<FleetCluster, "state" | "fetched_at"> }) {
  const { t, i18n } = useTranslation();
  const now = useNow(30_000);
  const age =
    cluster.state !== "fresh" && cluster.fetched_at !== undefined
      ? formatRelative(new Date(cluster.fetched_at), now, i18n.language)
      : null;
  return (
    <StatusChip
      tone={FRESH_TONE[cluster.state]}
      hint={cluster.state !== "fresh" && stateHint(`fleet.${cluster.state}`)}
    >
      {t(`fleet.fresh.${cluster.state}`)}
      {age && <span className="font-normal"> · {age}</span>}
    </StatusChip>
  );
}

function ClusterCard({ cluster, tiles }: { cluster: FleetCluster; tiles: boolean }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const summary = cluster.summary;
  const load = clusterLoad(summary?.nodes ?? []);
  const stale = cluster.state !== "fresh" && cluster.state !== "limited";
  return (
    <Card className={cn("h-full gap-3", stale && "border-dashed")}>
      <CardHeader className="gap-1">
        <CardTitle className="flex min-w-0 flex-wrap items-center gap-2">
          <Link
            to={clusterHref(cluster)}
            className="min-w-0 truncate text-base font-semibold hover:underline"
          >
            {cluster.name}
          </Link>
          {!cluster.remote && (
            <span className="rounded bg-muted px-1.5 py-0.5 text-xs font-normal text-muted-foreground">
              {t("fleet.self")}
            </span>
          )}
          <FreshChip cluster={cluster} />
          {summary?.upgrading && <StatusChip tone="info">{t("fleet.upgrading")}</StatusChip>}
        </CardTitle>
        <p className="text-xs text-muted-foreground">
          {[
            cluster.remote && cluster.remote !== cluster.name ? cluster.remote : null,
            summary ? t("fleet.version", { version: summary.cluster.version }) : t("fleet.never"),
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        {cluster.error && cluster.state !== "fresh" && (
          <p className="text-xs break-words text-danger-fg">{cluster.error}</p>
        )}
        {cluster.state === "limited" && (
          <p className="text-xs text-muted-foreground">{t("fleet.limitedHint")}</p>
        )}
        {summary && (
          <>
            <dl className="grid grid-cols-3 gap-2 text-sm">
              <Fact label={t("fleet.totals.nodes")}>
                {t("fleet.of", {
                  a: summary.nodes.filter((n) => n.online).length,
                  b: summary.nodes.length,
                })}
              </Fact>
              <Fact label={t("fleet.totals.vms")}>
                {t("fleet.of", { a: summary.vms.running, b: summary.vms.total })}
              </Fact>
              <Fact label={t("fleet.totals.alerts")}>
                <span className={cn(summary.alerts.critical > 0 && "text-danger-fg")}>
                  {summary.alerts.critical}
                </span>
                {" / "}
                <span className={cn(summary.alerts.warning > 0 && "text-warning-fg")}>
                  {summary.alerts.warning}
                </span>
              </Fact>
            </dl>
            <div className="grid grid-cols-[auto_1fr] items-center gap-x-3 gap-y-1.5 text-xs">
              <span className="text-muted-foreground">{t("fleet.cpu")}</span>
              <UsageBar
                label={`${cluster.name} ${t("fleet.cpu")}`}
                value={load.cpu ?? 0}
                total={load.cpu === null ? 0 : 100}
              />
              <span className="text-muted-foreground">{t("fleet.memory")}</span>
              <UsageBar
                label={`${cluster.name} ${t("fleet.memory")}`}
                value={load.memUsed}
                total={load.memTotal}
                text={
                  load.memTotal > 0
                    ? `${formatMib(load.memUsed)} / ${formatMib(load.memTotal)}`
                    : undefined
                }
              />
              <span className="text-muted-foreground">{t("fleet.storage")}</span>
              <UsageBar
                label={`${cluster.name} ${t("fleet.storage")}`}
                value={summary.capacity.storage_used_bytes}
                total={summary.capacity.storage_total_bytes}
                text={
                  summary.capacity.storage_total_bytes > 0
                    ? `${formatBytes(summary.capacity.storage_used_bytes)} / ${formatBytes(summary.capacity.storage_total_bytes)}`
                    : undefined
                }
              />
            </div>
            {tiles && summary.nodes.length > 0 && (
              <div className="flex flex-col gap-1.5">
                <Button
                  variant="ghost"
                  size="sm"
                  className="self-start md:hidden"
                  aria-expanded={open}
                  onClick={() => setOpen(!open)}
                >
                  {open
                    ? t("fleet.tilesHide")
                    : t("fleet.tilesShow", { count: summary.nodes.length })}
                </Button>
                <div className={cn(open ? "block" : "hidden", "md:block")}>
                  <NodeTiles
                    tiles={summary.nodes}
                    label={`${cluster.name} ${t("fleet.tiles")}`}
                    href={(tile) => clusterHref(cluster, `/nodes/${encodeURIComponent(tile.name)}`)}
                  />
                </div>
              </div>
            )}
          </>
        )}
        {cluster.inventory_truncated && (
          <p className="text-xs text-muted-foreground">{t("fleet.truncated")}</p>
        )}
        <Button asChild variant="outline" size="sm" className="self-start">
          <Link to={clusterHref(cluster)} aria-label={t("fleet.enterName", { name: cluster.name })}>
            {t("fleet.enter")}
          </Link>
        </Button>
      </CardContent>
    </Card>
  );
}

function Fact({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex min-w-0 flex-col">
      <dt className="text-xs text-muted-foreground">{label}</dt>
      <dd className="font-medium tabular-nums">{children}</dd>
    </div>
  );
}
