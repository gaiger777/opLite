// 시험용 용량 예측·HA 대비(계획 81). 오늘 = 2026-12-01(UTC), 창 28일. 노드 node-a(n1)·node-b(n2), 풀 ceph(p1)·local(p2).
import type {
  ForecastResponse,
  HaReadiness,
  HaReadinessReport,
  SimulateResponse,
  Trend,
} from "@/capacity/api";

export const DAY = 86_400_000;
export const TODAY = Date.UTC(2026, 11, 1);
/** 계산한 때: 오늘 09:00 UTC */
export const GENERATED_AT = TODAY + 9 * 3_600_000;

/** `days`일의 하루 값(오늘 앞, 날 순) `start + slope·i` */
export function line(days: number, start: number, slope: number) {
  return Array.from({ length: days }, (_, i) => ({
    t: TODAY - (days - i) * DAY,
    value: start + slope * i,
  }));
}

/** 자료가 모자란 예측(기록이 없음) */
export function insufficient(capacity: number, unit: Trend["unit"] = "mib"): Trend {
  return {
    status: "insufficient_data",
    unit,
    capacity,
    daily: Array.from({ length: 28 }, (_, i) => ({ t: TODAY - (28 - i) * DAY, value: null })),
    days_used: 0,
    days_missing: 28,
    days_needed: 7,
    horizon_days: 0,
  };
}

/** 하루 +100 MiB로 늘어 21일 뒤 가득 차는 메모리(기준 10000 MiB, 지금 7900) */
export const MEMORY_FILLS: Trend = {
  status: "ok",
  unit: "mib",
  capacity: 10000,
  current: 7900,
  daily: line(28, 5200, 100),
  days_used: 28,
  days_missing: 0,
  horizon_days: 84,
  intercept: 8000,
  slope_per_day: 100,
  r2: 0.97,
  warn_at: TODAY,
  full_at: TODAY + 20 * DAY,
  full_range: { early: TODAY + 14 * DAY, late: TODAY + 39 * DAY },
};

/** 늘지 않는 CPU(공유 16 스레드 중 4) */
export const CPU_FLAT: Trend = {
  status: "no_growth",
  unit: "cores",
  capacity: 16,
  current: 4,
  daily: line(28, 4, 0),
  days_used: 28,
  days_missing: 0,
  horizon_days: 84,
  intercept: 4,
  slope_per_day: 0,
  r2: 0,
};

/** 자료 9일, 낮은 신뢰로 60일 뒤 가득 차는 vCPU 할당(기준 64) */
export const VCPUS_LOW: Trend = {
  status: "low_confidence",
  unit: "vcpus",
  capacity: 64,
  current: 40,
  daily: [...line(19, 0, 0).map((d) => ({ ...d, value: null })), ...line(9, 36, 0.5)].map(
    (d, i) => ({ ...d, t: TODAY - (28 - i) * DAY }),
  ),
  days_used: 9,
  days_missing: 19,
  horizon_days: 27,
  intercept: 40.5,
  slope_per_day: 0.4,
  r2: 0.9,
  full_at: TODAY + 59 * DAY,
  full_range: { early: TODAY + 40 * DAY },
};

/** 기록이 없는 클러스터(시험 서버의 기본) */
export function emptyForecast(): ForecastResponse {
  return {
    generated_at: GENERATED_AT,
    window_days: 28,
    vcpu_ratio: 4,
    revision: 1,
    cluster: {
      cpu: insufficient(0, "cores"),
      memory: insufficient(0),
      vcpus_alloc: insufficient(0, "vcpus"),
      memory_alloc: insufficient(0),
    },
    nodes: [],
    pools: [],
    partial: { unreachable: [], unsupported: [], unknown_pools: [] },
  };
}

/** 두 노드·두 풀, 메모리가 21일 뒤 가득 차는 클러스터 */
export function forecast(): ForecastResponse {
  return {
    ...emptyForecast(),
    cluster: {
      cpu: CPU_FLAT,
      memory: MEMORY_FILLS,
      vcpus_alloc: VCPUS_LOW,
      memory_alloc: insufficient(10000),
    },
    nodes: [
      {
        id: "n1",
        node: "node-a",
        cpu: CPU_FLAT,
        memory: MEMORY_FILLS,
        vcpus_alloc: VCPUS_LOW,
        memory_alloc: insufficient(10000),
        data_fs: insufficient(50000),
      },
    ],
    pools: [
      {
        id: "p1",
        pool: "ceph",
        node: "node-a",
        shared: true,
        used: { ...MEMORY_FILLS, full_at: TODAY + 50 * DAY, full_range: undefined },
        provisioned: insufficient(100000),
      },
      {
        id: "p2",
        pool: "local",
        node: "node-b",
        shared: false,
        used: { ...MEMORY_FILLS, current: 9000 },
        provisioned: insufficient(100000),
      },
    ],
    partial: { unreachable: ["node-c"], unsupported: [], unknown_pools: [] },
  };
}

/** node-b가 죽으면 db1을 켤 곳이 없고, node-a가 죽으면 node-b 메모리가 넘친다 */
export const READINESS: HaReadiness = {
  level: "insufficient",
  spare_mib: 2048,
  worst: "node-b",
  nodes: [
    {
      node: "n1",
      name: "node-a",
      level: "degraded",
      ha_vms: 2,
      moves: 2,
      spare_mib: 4096,
      overcommitted_nodes: ["node-b"],
    },
    {
      node: "n2",
      name: "node-b",
      level: "insufficient",
      ha_vms: 3,
      moves: 2,
      spare_mib: 2048,
      stranded: [
        {
          vm: "v1",
          vm_name: "db1",
          from: "n2",
          from_name: "node-b",
          reason: "no node can run this VM: node-a: needs 4 dedicated CPUs, 2 free",
        },
      ],
    },
  ],
};

export const REPORT: HaReadinessReport = {
  readiness: READINESS,
  computed_at: 1_764_580_000,
  stale: false,
};

/** node-b가 죽었을 때 시뮬레이션 한 단계 */
export const FAIL_B: SimulateResponse = {
  revision: 1,
  scored: true,
  capacity_after: {
    nodes: [],
    shared_pools: [],
    totals: {
      nodes: 0,
      cpu: {
        threads: 0,
        reserved: 0,
        dedicated_total: 0,
        dedicated_used: 0,
        vcpus_allocated: 0,
        vcpus_running: 0,
        vcpus_shared: 0,
      },
      memory: { total_mib: 0, reserved_mib: 0, allocated_mib: 0 },
      storage: { total_bytes: 0, used_bytes: 0, provisioned_bytes: 0, volumes: 0 },
    },
  } as unknown as SimulateResponse["capacity_after"],
  steps: [
    {
      fail: {
        failed: ["node-b"],
        moves: [
          {
            vm: "v2",
            vm_name: "web1",
            from: "n2",
            from_name: "node-b",
            to: "n1",
            to_name: "node-a",
            broken_rules: ["web-spread"],
          },
        ],
        stranded: [READINESS.nodes[1]!.stranded![0]!],
        not_ha: [{ vm: "v9", vm_name: "scratch", from: "n2", from_name: "node-b" }],
        nodes_after: [
          {
            node: "n1",
            name: "node-a",
            received: 1,
            vcpus_alloc: 8,
            mem_alloc_mib: 9216,
            mem_usable_mib: 8192,
            dedicated_used: 0,
            hugepages_used_mib: 0,
            overcommitted: true,
            oom_risk: false,
          },
        ],
      },
    },
  ],
  readiness: READINESS,
};
