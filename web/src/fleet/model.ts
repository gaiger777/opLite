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

// ── 클러스터 사이 옮기기(계획 90-9 — 설계 §7.6) ──

export type FleetMoveRow = components["schemas"]["FleetMoveRow"];
export type FleetMigratePreview = components["schemas"]["FleetMigratePreview"];
export type FleetMigrateRequest = components["schemas"]["FleetMigrateRequest"];
export type L2 = components["schemas"]["L2"];

/** 클러스터 사이 옮기기 기능(설계 §10.1) — 이 클러스터의 모든 노드와 대상 클러스터가 알려야 한다 */
export const FLEET_MIGRATE = "fleet-migrate";

/** 옮기기 방식: 라이브(켜진 채) · 꺼서(같은 id) */
export type MoveMode = "live" | "cold";

/** 옮겨 갈 수 있는 원격 하나: 기능이 없거나(옛 판) 요약이 없으면(닿지 않음) 까닭과 함께 막는다 */
export interface MoveTarget {
  remote: string;
  name: string;
  blocked: "upgrade" | "unreachable" | null;
  nodes: FleetNodeTile[];
}

/** `GET /fleet`의 원격 가운데 옮겨 갈 곳(허브 자신은 뺌) */
export function moveTargets(clusters: readonly FleetCluster[]): MoveTarget[] {
  return clusters.flatMap((c) => {
    if (!c.remote) return [];
    const features = c.summary?.cluster.features;
    const blocked = !c.summary
      ? "unreachable"
      : (features ?? []).includes(FLEET_MIGRATE)
        ? null
        : "upgrade";
    return [{ remote: c.remote, name: c.name, blocked, nodes: c.summary?.nodes ?? [] }];
  });
}

/**
 * 맵의 기본값(설계 §8.5 — 없는 이름은 같은 이름): 대상에 같은 이름이 있으면 그 이름, 없으면 `""`(골라야 함). 이미 고른 값이
 * 대상에 있으면 그대로 둔다.
 */
export function defaultMap(
  sources: readonly string[],
  targets: readonly string[],
  chosen: Record<string, string> = {},
): Record<string, string> {
  return Object.fromEntries(
    sources.map((s) => {
      const picked = chosen[s];
      if (picked && targets.includes(picked)) return [s, picked];
      return [s, targets.includes(s) ? s : ""];
    }),
  );
}

/** 요청에 실을 맵: 같은 이름은 빼고(서버 기본), 고르지 않은 줄도 뺀다. 남은 것이 없으면 `undefined` */
export function mapBody(map: Record<string, string>): Record<string, string> | undefined {
  const entries = Object.entries(map).filter(([s, d]) => d !== "" && d !== s);
  return entries.length > 0 ? Object.fromEntries(entries) : undefined;
}

/** 막힌 까닭의 코드: 대상이 막았으면(`remote_rejected`) 대상의 코드 */
export function blockCode(error: unknown): string | null {
  if (typeof error !== "object" || error === null || !("code" in error)) return null;
  const { code, details } = error as { code: string; details?: unknown };
  if (code === "remote_rejected" && typeof details === "object" && details !== null) {
    const inner = (details as { code?: unknown }).code;
    if (typeof inner === "string") return inner;
  }
  return code;
}

/** 라이브가 이 까닭으로 막히면 꺼서 옮기기를 권한다(설계 §8.6 — QEMU 판·CPU·가속기가 달라도 꺼서는 된다) */
const COLD_WORKS = new Set(["migration_incompatible", "cpu_incompatible", "migration_unsupported"]);

/**
 * 라이브 미리 보기의 막힘이 꺼서 옮기기로 풀리는지. `migration_unsupported`는 대상이 막았을 때만(가속기 다름) — 원본의 같은
 * 코드는 스냅샷이라 꺼서도 막힌다.
 */
export function suggestCold(error: unknown): boolean {
  const code = blockCode(error);
  if (code === null || !COLD_WORKS.has(code)) return false;
  return code !== "migration_unsupported" || (error as { code: string }).code === "remote_rejected";
}

/** 진행 단계(설계 §8.13). 꺼서 옮기기는 메모리 단계가 없다. */
export const MOVE_STAGES = {
  live: ["reserving", "copying-disks", "migrating-memory", "committing", "finalizing"],
  cold: ["reserving", "copying-disks", "committing", "finalizing"],
} as const satisfies Record<MoveMode, readonly string[]>;

/** 옮기기 표시의 단계(`FleetMoveState`) → 진행 단계 이름 */
export function stageOf(state: string, progressStage?: string): string {
  if (progressStage && progressStage !== "") return progressStage;
  return state === "copying" ? "copying-disks" : state === "migrating" ? "migrating-memory" : state;
}

/** 진행 줄의 차례(0부터) — 모르는 단계는 -1 */
export function stageIndex(mode: MoveMode, stage: string): number {
  return (MOVE_STAGES[mode] as readonly string[]).indexOf(stage);
}

export const L2_TONE: Record<L2, StatusTone> = {
  same: "success",
  unknown: "warning",
  different: "danger",
};

/** `/fleet/moves` 줄이 `in_doubt`인지(손으로 풀어야 함) */
export function inDoubt(row: Pick<FleetMoveRow, "state" | "direction">): boolean {
  return row.direction === "out" && row.state === "in-doubt";
}

/** 진행 중인 줄(끝나지 않음) */
export function moveRunning(row: Pick<FleetMoveRow, "finished_at" | "state">): boolean {
  return row.finished_at === undefined && row.state !== "succeeded" && row.state !== "failed";
}

/** 줄의 상태 칩 색 */
export function moveTone(row: FleetMoveRow): StatusTone {
  if (row.state === "in-doubt" || row.state === "failed") return "danger";
  if (row.state === "succeeded") return "success";
  if (row.state === "aborting") return "warning";
  return "info";
}

/** "두 클러스터에 같은 VM이 실행 중"(설계 §8.9 — `force keep-source` 뒤 대상도 확정했을 때): 찾기 줄에서 같은 VM id가 둘 이상의
 * 클러스터에서 옮기는 중이 아닌 채 실행 중이면 그 VM과 클러스터들 */
export function duplicateVms(
  hits: readonly FleetSearchHit[],
): { id: string; name: string; clusters: string[] }[] {
  const running = new Map<string, { name: string; clusters: Set<string> }>();
  for (const hit of hits) {
    if (hit.row.k !== "vm" || hit.row.state !== "running" || hit.moving_between || hit.row.moving)
      continue;
    const seen = running.get(hit.row.id) ?? { name: hit.row.name, clusters: new Set<string>() };
    seen.clusters.add(hit.cluster.name);
    running.set(hit.row.id, seen);
  }
  return [...running.entries()]
    .filter(([, v]) => v.clusters.size > 1)
    .map(([id, v]) => ({ id, name: v.name, clusters: [...v.clusters].sort() }));
}
