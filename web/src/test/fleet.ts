// 전체 클러스터(계획 90-4) 시험의 고정물: `GET /fleet`의 클러스터와 노드 칸
import type { FleetCluster, FleetNodeTile } from "@/fleet/model";

export function fleetTile(name: string, extra: Partial<FleetNodeTile> = {}): FleetNodeTile {
  return {
    id: `id-${name}`,
    name,
    online: true,
    maintenance: false,
    role: "voter",
    cpu_pct: 12,
    mem_used_mib: 4096,
    mem_total_mib: 16384,
    vms_running: 1,
    alerts: { critical: 0, warning: 0 },
    ...extra,
  };
}

/** 요약이 있는 클러스터. 노드 `nodes`대 가운데 앞의 `offline`대는 꺼졌다. */
export function fleetCluster(
  name: string,
  {
    remote,
    state = "fresh",
    nodes = 2,
    offline = 0,
    running = 1,
    vms = 2,
    critical = 0,
    warning = 0,
    incoming = 0,
    version = "0.90.0",
  }: {
    remote?: string;
    state?: FleetCluster["state"];
    nodes?: number;
    offline?: number;
    running?: number;
    vms?: number;
    critical?: number;
    warning?: number;
    incoming?: number;
    version?: string;
  } = {},
): FleetCluster {
  return {
    name,
    ...(remote && { remote }),
    state,
    fetched_at: Date.now() - 5_000,
    inventory_rows: vms + nodes,
    summary: {
      cluster: {
        name,
        id: "00000000-0000-0000-0000-000000000001",
        version,
        features: ["fleet-view"],
        fleet_protocol: 1,
      },
      revision: 10,
      inventory_etag: "v1-abc",
      generated_at: Date.now(),
      upgrading: false,
      nodes: Array.from({ length: nodes }, (_, i) =>
        fleetTile(`${name}-n${i + 1}`, { online: i >= offline }),
      ),
      vms: { total: vms, running, migrating: 0, incoming },
      alerts: { critical, warning, info: 0 },
      capacity: {
        vcpus_alloc: 4,
        vcpus_total: 16,
        mem_alloc_mib: 8192,
        mem_total_mib: 32768,
        storage_used_bytes: 100 * 2 ** 30,
        storage_total_bytes: 400 * 2 ** 30,
      },
      ha: { state: "off", protected_vms: 0 },
    },
  };
}
