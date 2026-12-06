// 전체 클러스터 화면(계획 90-4)의 셈: 합 띠·신선함 칩·노드 칸 색·칸 상한. 화면 밖에서 시험한다.
import type { components } from "@/api/schema";
import type { StatusTone } from "@/components/StatusChip";
import { remotePrefix } from "@/fleet/paths";

export type FleetCluster = components["schemas"]["FleetCluster"];
export type FleetFreshness = components["schemas"]["FleetFreshness"];
export type FleetNodeTile = components["schemas"]["FleetNodeTile"];
export type FleetSearchHit = components["schemas"]["FleetSearchHit"];

/** 노드 칸을 그리는 상한(설계 §7.2 — 노드 64 × 클러스터 64). 넘으면 클러스터 카드만 */
export const TILE_LIMIT = 4096;
/** `GET /fleet`을 다시 읽는 간격(허브 요약 간격과 같다) */
export const FLEET_REFRESH_MS = 15_000;
/** 주의로 볼 CPU·메모리 사용률(%) */
const BUSY_PCT = 90;

export const FRESH_TONE: Record<FleetFreshness, StatusTone> = {
  fresh: "success",
  stale: "warning",
  unreachable: "danger",
  limited: "info",
  unauthorized: "danger",
  other: "neutral",
};

export type TileState = "ok" | "warn" | "critical" | "maint" | "down";
export const TILE_STATES: readonly TileState[] = ["ok", "warn", "critical", "maint", "down"];

/** 노드 칸의 사용률(%): CPU와 메모리 가운데 큰 것. 부하 요약이 없으면 `null` */
export function tileLoad(tile: FleetNodeTile): number | null {
  const mem =
    tile.mem_used_mib !== undefined && tile.mem_total_mib > 0
      ? (tile.mem_used_mib / tile.mem_total_mib) * 100
      : undefined;
  const values = [tile.cpu_pct, mem].filter((v): v is number => v !== undefined);
  return values.length > 0 ? Math.max(...values) : null;
}

/** 노드 칸 색: 오프라인 > 유지 보수 > 위험 경보 > 주의 경보·바쁨 > 정상 */
export function tileState(tile: FleetNodeTile): TileState {
  if (!tile.online) return "down";
  if (tile.maintenance) return "maint";
  if (tile.alerts.critical > 0) return "critical";
  const load = tileLoad(tile);
  if (tile.alerts.warning > 0 || (load !== null && load >= BUSY_PCT)) return "warn";
  return "ok";
}

/** 전체 합 띠(설계 §7.2): 요약이 있는 클러스터만 센다 */
export function fleetTotals(clusters: readonly FleetCluster[]) {
  const totals = {
    clusters: clusters.length,
    nodesOnline: 0,
    nodes: 0,
    vmsRunning: 0,
    vms: 0,
    critical: 0,
    warning: 0,
    moving: 0,
  };
  for (const { summary } of clusters) {
    if (!summary) continue;
    totals.nodes += summary.nodes.length;
    totals.nodesOnline += summary.nodes.filter((n) => n.online).length;
    totals.vms += summary.vms.total;
    totals.vmsRunning += summary.vms.running;
    totals.critical += summary.alerts.critical;
    totals.warning += summary.alerts.warning;
    totals.moving += summary.vms.incoming;
  }
  return totals;
}

/** 노드 칸을 그릴지: 모든 클러스터의 칸 수가 상한 안일 때만 */
export function tilesShown(clusters: readonly FleetCluster[]) {
  const count = clusters.reduce((sum, c) => sum + (c.summary?.nodes.length ?? 0), 0);
  return { count, shown: count <= TILE_LIMIT };
}

/** 카드의 CPU(부하 요약이 있는 노드의 평균 %)·메모리(사용/전체 MiB) */
export function clusterLoad(tiles: readonly FleetNodeTile[]) {
  const cpus = tiles.flatMap((t) => (t.online && t.cpu_pct !== undefined ? [t.cpu_pct] : []));
  const mem = tiles.filter((t) => t.online && t.mem_used_mib !== undefined);
  return {
    cpu: cpus.length > 0 ? cpus.reduce((a, b) => a + b, 0) / cpus.length : null,
    memUsed: mem.reduce((sum, t) => sum + (t.mem_used_mib ?? 0), 0),
    memTotal: mem.reduce((sum, t) => sum + t.mem_total_mib, 0),
  };
}

/** 클러스터의 들어가기 주소(허브 자신은 이 클러스터의 화면) */
export function clusterHref(cluster: Pick<FleetCluster, "remote">, path = "") {
  return cluster.remote ? remotePrefix(cluster.remote) + path : path || "/";
}

/** 찾기 줄이 가는 화면(원격이면 들어가기 주소) */
export function hitHref(hit: FleetSearchHit): string {
  const name = encodeURIComponent(hit.row.name);
  const path = {
    vm: `/vms/${name}`,
    node: `/nodes/${name}`,
    network: "/networks",
    pool: "/storage-pools",
    other: "",
  }[hit.row.k];
  return clusterHref(hit.cluster, path);
}
