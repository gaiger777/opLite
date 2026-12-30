import { useQuery } from "@tanstack/react-query";

import { ApiError, call, useApi } from "@/api/client";
import type {
  CephRecovery,
  CephReport,
  CephStatusView,
  CephView,
  NodeDisk,
  Node,
  OsdReport,
  PgReport,
  StoragePool,
} from "@/api/types";

/** `GET /ceph`의 캐시 키. Ceph 리소스는 watch로 나가지 않아(키가 있음) 이 화면들이 주기적으로 다시 읽는다. */
export const CEPH_KEY = ["ceph"] as const;
export const CEPH_STATUS_KEY = ["ceph", "status"] as const;
/** 상태를 다시 읽는 간격. 서버가 5초 캐시를 둔다. */
export const CEPH_REFRESH_MS = 10_000;
/** 서버의 `MAX_MONS` */
export const MAX_MONS = 5;

/** 부트스트랩 Task(`ceph-init`)의 진행 단계(서버의 진행률 stage 순서) */
export const INIT_STAGES = [
  "checking",
  "installing-packages",
  "opening-firewall",
  "writing-config",
  "creating-monitor",
  "starting-monitor",
  "waiting-for-quorum",
  "creating-manager",
] as const;

/** 관리 Ceph. 없으면(404) null이다. `poll`이면 Ceph 화면처럼 주기적으로 다시 읽는다. */
export function useCeph(poll = false) {
  const api = useApi();
  return useQuery({
    queryKey: CEPH_KEY,
    queryFn: async (): Promise<CephView | null> => {
      try {
        return await call(api.GET("/ceph"));
      } catch (err) {
        if (err instanceof ApiError && err.status === 404) {
          return null;
        }
        throw err;
      }
    },
    refetchInterval: poll ? CEPH_REFRESH_MS : false,
  });
}

/** Ceph 상태(mon 노드에서 읽음). 503 `ceph_unreachable`을 곧바로 보이도록 다시 시도하지 않는다. */
export function useCephStatus(enabled: boolean) {
  const api = useApi();
  return useQuery({
    queryKey: CEPH_STATUS_KEY,
    // openapi-fetch는 PG 상태의 짝(`[string, number]`)을 배열로 넓히므로 스키마 타입으로 되돌린다.
    queryFn: async () => (await call(api.GET("/ceph/status"))) as CephStatusView,
    refetchInterval: CEPH_REFRESH_MS,
    retry: false,
    enabled,
  });
}

/** health 배지의 모양 */
export type HealthTone = "ok" | "warn" | "err" | "unknown";

export function healthTone(status: string): HealthTone {
  switch (status) {
    case "HEALTH_OK":
      return "ok";
    case "HEALTH_WARN":
      return "warn";
    case "HEALTH_ERR":
      return "err";
    default:
      return "unknown";
  }
}

/** 호스트 하나의 OSD들 */
export interface OsdHost {
  host: string;
  osds: OsdReport[];
  up: number;
}

/** OSD를 호스트별로(호스트 이름 순, 그 안은 id 순) */
export function osdHosts(report: CephReport): OsdHost[] {
  const byHost = new Map<string, OsdReport[]>();
  for (const osd of report.osds) {
    byHost.set(osd.host, [...(byHost.get(osd.host) ?? []), osd]);
  }
  return [...byHost.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([host, osds]) => ({
      host,
      osds: [...osds].sort((a, b) => a.id - b.id),
      up: osds.filter((o) => o.up).length,
    }));
}

/** PG 상태 하나와 전체에서의 비율(%) */
export interface PgPart {
  state: string;
  count: number;
  percent: number;
  /** `active+clean`이면 참 */
  clean: boolean;
}

/** PG 상태 요약: 많은 상태부터. 전체가 0이면 빈 목록 */
export function pgSummary(pgs: PgReport): PgPart[] {
  if (pgs.total === 0) {
    return [];
  }
  return [...pgs.states]
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
    .map(([state, count]) => ({
      state,
      count,
      percent: (count * 100) / pgs.total,
      clean: state === "active+clean",
    }));
}

/** 복구 진행(계획 130-5): 사본 모자람·자리 옮김 비율(%), 잃은 객체, 속도, 지금 속도로 센 남은 시간(초) */
export interface RecoveryProgress {
  degraded: number;
  misplaced: number;
  unfound: number;
  bytesPerSec: number;
  etaSec: number | null;
}

/** 남은 것이 없으면 null */
export function recoveryProgress(r: CephRecovery | undefined): RecoveryProgress | null {
  if (!r || (r.degraded_objects === 0 && r.misplaced_objects === 0 && r.unfound_objects === 0)) {
    return null;
  }
  const pct = (n: number, total: number) => (total > 0 ? (n * 100) / total : 0);
  return {
    degraded: pct(r.degraded_objects, r.degraded_total),
    misplaced: pct(r.misplaced_objects, r.misplaced_total),
    unfound: r.unfound_objects,
    bytesPerSec: r.recovering_bytes_per_sec,
    etaSec:
      r.recovering_objects_per_sec > 0
        ? Math.ceil((r.degraded_objects + r.misplaced_objects) / r.recovering_objects_per_sec)
        : null,
  };
}

/** Ceph의 기본 가득 참 경고 비율(`mon_osd_nearfull_ratio`) */
export const NEARFULL = 0.85;

/**
 * 노드 하나를 잃으면(계획 130-5): 가장 큰 노드를 잃었을 때 다시 맞춘 뒤의 사용률과, 사본·조각 수(풀 size, EC는 k+m)가 남은
 * 노드 수보다 커서 다시 만들 자리가 없는 풀. OSD가 up인 호스트가 둘보다 적으면 null(한 노드뿐이면 따로 말하지 않는다).
 */
export interface NodeLoss {
  /** 잃으면 가장 아픈(원래 용량이 가장 큰) 호스트 */
  host: string;
  /** 다시 맞춘 뒤의 사용률(0~1, 남은 용량이 없으면 Infinity) */
  usedAfter: number;
  /** 남은 노드로는 사본을 다 둘 수 없는 Ceph 풀 */
  noRoom: string[];
}

export function nodeLoss(report: CephReport): NodeLoss | null {
  const totals = new Map<string, number>();
  for (const o of report.osds) {
    if (o.up && o.in && o.host) {
      totals.set(o.host, (totals.get(o.host) ?? 0) + o.total_bytes);
    }
  }
  if (totals.size < 2) {
    return null;
  }
  const [host, lost] = [...totals.entries()].sort(
    (a, b) => b[1] - a[1] || a[0].localeCompare(b[0]),
  )[0]!;
  const total = [...totals.values()].reduce((a, b) => a + b, 0);
  const left = total - lost;
  return {
    host,
    usedAfter: left > 0 ? report.usage.used_bytes / left : Infinity,
    noRoom: report.pools.filter((p) => (p.size ?? 0) > totals.size - 1).map((p) => p.name),
  };
}

/** 새 풀의 기본 복제 수: min(3, OSD가 up인 호스트 수). 호스트가 없으면 1(서버가 거절한다) */
export function defaultSize(hosts: number): number {
  return Math.max(1, Math.min(3, hosts));
}

/** 복제 수의 경고(번역 키): 1은 사본 하나, 2는 하나가 꺼지면 잃을 수 있음 */
export function sizeWarning(size: number): string | null {
  return size === 1 ? "ceph.pool.sizeOne" : size === 2 ? "ceph.pool.sizeTwo" : null;
}

/** mon 수의 경고(번역 키): 짝수면 홀수(3·5)가 정족수를 가장 잘 지킨다. */
export function monWarning(count: number): string | null {
  return count > 0 && count % 2 === 0 ? "ceph.mon.even" : null;
}

/** 디스크를 OSD로 고를 수 있는지: 그대로, 지우고, 못 씀(이유) */
export type DiskChoice =
  { kind: "available" } | { kind: "wipe"; reasons: string[] } | { kind: "blocked"; reason: string };

export function diskChoice(disk: NodeDisk): DiskChoice {
  switch (disk.state) {
    case "available":
      return { kind: "available" };
    case "wipeable":
      return { kind: "wipe", reasons: disk.reasons };
    case "in-use":
      return { kind: "blocked", reason: disk.reason };
  }
}

/** 지우기 확인의 입력이 그 디스크인지(CLI처럼 `/dev/sdb`·`sdb`·by-id 경로) */
export function confirmWipe(disk: NodeDisk, input: string): boolean {
  const text = input.trim();
  return (
    text !== "" &&
    (text === disk.path || disk.path.replace(/^\/dev\//, "") === text || disk.by_id === text)
  );
}

/** IPv4 주소를 32비트 수로. 아니면 null */
function ipv4(text: string): number | null {
  const parts = text.split(".");
  if (parts.length !== 4 || parts.some((p) => !/^\d{1,3}$/.test(p) || Number(p) > 255)) {
    return null;
  }
  return parts.reduce((n, p) => n * 256 + Number(p), 0);
}

/**
 * 서버의 `default_public_network`처럼: 노드 주소(`host:port`나 `host`)의 IP를 가진 인터페이스 주소의 망(CIDR).
 * 마법사가 미리 채우는 값이라 IPv4만 본다(그 밖에는 빈 문자열 — 비워 두면 서버가 같은 규칙으로 정한다).
 */
export function publicNetworkFor(node: Node): string {
  const parts = node.spec.address.split(":");
  const ip = ipv4(parts.length <= 2 ? (parts[0] ?? "") : "");
  if (ip === null) {
    return "";
  }
  for (const iface of node.status.interfaces ?? []) {
    for (const cidr of iface.addresses ?? []) {
      const [addr = "", prefixText = ""] = cidr.split("/");
      const prefix = Number(prefixText);
      if (ipv4(addr) !== ip || !/^\d+$/.test(prefixText) || prefix > 32) {
        continue;
      }
      const mask = prefix === 0 ? 0 : (0xffffffff << (32 - prefix)) >>> 0;
      const net = (ip & mask) >>> 0;
      return `${[24, 16, 8, 0].map((s) => (net >>> s) & 255).join(".")}/${prefix}`;
    }
  }
  return "";
}

/** 노드의 MDS 이름(서버의 `mds_name` — Ceph는 숫자로 시작하는 MDS 이름을 받지 않는다) */
export const mdsName = (node: string) => (/^[0-9]/.test(node) ? `mds-${node}` : node);

/** Ceph 역할이 있는 노드인지와 그 역할들(`mon`·`mgr`·`osd`·`mds`) */
export function cephRoles(ceph: CephView | null | undefined, node: string): string[] {
  if (!ceph) {
    return [];
  }
  return [
    ceph.mons.some((m) => m.node === node) && "mon",
    ceph.mgrs.includes(node) && "mgr",
    ceph.osd_nodes.includes(node) && "osd",
    (ceph.mds ?? []).includes(node) && "mds",
  ].filter((r): r is string => r !== false);
}

/** 노드 디렉터리의 옛 이름(`/etc/opl` 등)을 새 이름으로(계획 74 — 이름 바꾸기 앞에 저장된 풀의 conf) */
const NODE_DIRS: [string, string][] = [
  ["/etc/opl", "/etc/orbivisor"],
  ["/var/lib/opl", "/var/lib/orbivisor"],
  ["/run/opl", "/run/orbivisor"],
  ["/var/log/opl", "/var/log/orbivisor"],
];

function currentNodePath(path: string): string {
  for (const [old, now] of NODE_DIRS) {
    if (path === old || path.startsWith(`${old}/`)) return now + path.slice(old.length);
  }
  return path;
}

/** 두 노드 경로가 옛 이름·새 이름을 빼면 같은지 */
export function sameNodePath(a: string, b: string): boolean {
  return currentNodePath(a) === currentNodePath(b);
}

/** Orbivisor가 관리하는 Ceph의 RBD·CephFS 풀인지(관리 클라이언트 conf를 쓰는 풀) */
export function isManagedPool(pool: StoragePool, ceph: CephView | null | undefined): boolean {
  const b = pool.spec.backend;
  return (
    !!ceph &&
    (b.kind === "rbd" || b.kind === "cephfs") &&
    !!b.conf &&
    sameNodePath(b.conf, ceph.managed_conf)
  );
}

/** 풀 작성기의 저장 정책(계획 130-4): 이레이저 코딩(없으면 복제), 장치 종류(빈 값이면 모두), 장애 영역 */
export interface PoolPolicyForm {
  ec: { k: number; m: number } | null;
  deviceClass: string;
  domain: PoolDomain;
}

/** 장애 영역: 노드·OSD와 노드 레이블로 지은 CRUSH 층(계획 131-2) */
export type PoolDomain = "host" | "osd" | "rack" | "row" | "room";

/** 노드 레이블로 짓는 CRUSH 층(위에서 아래로) */
export const TOPOLOGY_DOMAINS = ["room", "row", "rack"] as const;

/** OSD가 놓인 장애 영역 `domain`의 이름(그 층 아래에 있지 않으면 없음) */
function placeOf(o: OsdReport, domain: PoolDomain): string | undefined {
  return domain === "host" || domain === "osd" ? o.host : o.crush?.[domain];
}

/** CRUSH에 지어진 층(랙·줄·방) 가운데 OSD가 있는 것 */
export function topologyDomains(osds: OsdReport[]): PoolDomain[] {
  return TOPOLOGY_DOMAINS.filter((d) => osds.some((o) => o.crush?.[d]));
}

export const DEFAULT_POLICY: PoolPolicyForm = { ec: null, deviceClass: "", domain: "host" };

/** 작성기가 고르게 하는 이레이저 코딩 */
export const EC_CHOICES = [
  { k: 2, m: 1 },
  { k: 2, m: 2 },
  { k: 4, m: 2 },
  { k: 8, m: 3 },
] as const;

/** 풀의 셈(계획 130-4): 정책에 맞는 up OSD로 본 자리 수, 쓸 수 있는 용량, 견디는 노드 장애 수 */
export interface PoolEstimate {
  /** 사본·조각을 둘 수 있는 자리 수(장애 영역 host면 호스트, osd면 OSD, 랙·줄·방이면 그 층 이름 수) */
  places: number;
  /** 필요한 자리 수(복제 수 또는 k+m) */
  needed: number;
  /** 정책에 맞는 OSD의 원래 용량 합 */
  rawBytes: number;
  /** 쓸 수 있는 용량(원래 용량 ÷ 복제 수, 이레이저 코딩이면 × k/(k+m) — Ceph의 가득 참 비율 전) */
  usableBytes: number;
  /** 장애 영역 몇 개가 꺼져도 읽고 쓰는지(Ceph 기본 min_size) — 장애 영역 osd면 0 */
  serving: number;
  /** 장애 영역 몇 개를 잃어도 데이터를 잃지 않는지 — 장애 영역 osd면 0 */
  durable: number;
}

export function poolEstimate(
  osds: OsdReport[],
  size: number,
  policy: PoolPolicyForm,
): PoolEstimate {
  const fit = osds.filter(
    (o) => o.up && o.in && (policy.deviceClass === "" || o.class === policy.deviceClass),
  );
  const places =
    policy.domain === "osd"
      ? fit.length
      : new Set(fit.map((o) => placeOf(o, policy.domain)).filter(Boolean)).size;
  const rawBytes = fit.reduce((sum, o) => sum + o.total_bytes, 0);
  const { ec } = policy;
  const needed = ec ? ec.k + ec.m : size;
  const usableBytes = ec ? (rawBytes * ec.k) / (ec.k + ec.m) : rawBytes / Math.max(1, size);
  // Ceph 기본 min_size: 복제는 size - ⌊size/2⌋, 이레이저 코딩은 k+1
  const [serving, durable] = ec ? [ec.m - 1, ec.m] : [Math.floor(size / 2), size - 1];
  return policy.domain === "osd"
    ? { places, needed, rawBytes, usableBytes, serving: 0, durable: 0 }
    : { places, needed, rawBytes, usableBytes, serving, durable };
}

/** OSD들의 장치 종류(차례대로, 겹침 없이) */
export function deviceClasses(osds: OsdReport[]): string[] {
  return [...new Set(osds.map((o) => o.class).filter((c): c is string => !!c))].sort();
}
