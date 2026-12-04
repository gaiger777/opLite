// 사용량(계획 87) 시험의 응답 조각(서버 `UsageAmounts`·`UsagePeriod`와 같은 모양)
import type { components } from "@/api/schema";

type S = components["schemas"];

export function amounts(over: Partial<S["UsageAmounts"]> = {}): S["UsageAmounts"] {
  return {
    coverage: 1,
    cpu_ns: 0,
    cpu_seconds: 0,
    disk_byte_ms: "0",
    disk_gib_hours: 0,
    disk_read_bytes: 0,
    disk_read_ops: 0,
    disk_write_bytes: 0,
    disk_write_ops: 0,
    measured_ms: 0,
    memory_gib_hours_allocated: 0,
    memory_gib_hours_running: 0,
    memory_mib_ms_allocated: "0",
    memory_mib_ms_running: "0",
    net_rx_bytes: 0,
    net_rx_packets: 0,
    net_tx_bytes: 0,
    net_tx_packets: 0,
    present_ms: 0,
    quality: [],
    running_hours: 0,
    running_ms: 0,
    vcpu_hours_allocated: 0,
    vcpu_hours_running: 0,
    vcpu_ms_allocated: "0",
    vcpu_ms_running: "0",
    ...over,
  };
}

/** 기간 머리: 2026-12-01 00:00 ~ 2026-12-03 14:27(이 시험 시간대) */
export const FROM = new Date(2026, 11, 1, 0, 0).getTime();
export const UNTIL = new Date(2026, 11, 3, 14, 27).getTime();

export function head(over: Partial<S["UsagePeriod"]> = {}): S["UsagePeriod"] {
  return {
    final: false,
    from_ms: FROM,
    until_ms: UNTIL,
    hidden_segments: 0,
    hour_aligned: true,
    open: false,
    started_ms: FROM - 86_400_000,
    tz: "Asia/Seoul",
    window: { from_ms: FROM, until_ms: UNTIL },
    ...over,
  };
}

export function vmRow(name: string, over: Partial<S["UsageVmRow"]> = {}): S["UsageVmRow"] {
  return {
    ...amounts(),
    deleted: false,
    folder_path: "/",
    name,
    template: false,
    vm: `019a0f3c-0000-7000-8009-${name
      .padStart(12, "0")
      .slice(-12)
      .replace(/[^0-9a-f]/g, "a")}`,
    ...over,
  };
}

export function vmList(
  rows: S["UsageVmRow"][],
  over: Partial<S["UsageVmList"]> = {},
): S["UsageVmList"] {
  return { ...head(), rows, total_rows: rows.length, totals: amounts(), ...over };
}

const DAY = 86_400_000;

/** 할당 구간(기본: 켜진 1 vCPU·2 GiB) */
export function segment(
  from: number,
  until: number,
  over: Partial<S["UsageSegment"]> = {},
): S["UsageSegment"] {
  return {
    from_ms: from,
    until_ms: until,
    raft_index: from,
    folder_path: "/",
    name: "web-01",
    power: "running",
    vcpus: 1,
    memory_mib: 2048,
    nics: 1,
    nics_tap: 1,
    ...over,
  };
}

/** 단계 막대 하나(`label`은 그 조각이 시작한 지역 날짜) */
export function bar(from: number, label: string, over: Partial<S["UsageAmounts"]> = {}) {
  return { ...amounts(over), from_ms: from, until_ms: from + DAY, label };
}

/**
 * VM 하나의 답: 1 vCPU로 켬 → 3일째 kim이 웹에서 2 vCPU로(핫플러그) → 5일째부터 꺼짐, 그 동안 메모리 4 GiB 보류(다음 재시작 때).
 * 창은 2026-11-01 00:00부터 7일.
 */
export function vmDetail(over: Partial<S["UsageVmDetail"]> = {}): S["UsageVmDetail"] {
  const d0 = new Date(2026, 10, 1).getTime();
  return {
    ...head({
      from_ms: d0,
      until_ms: d0 + 7 * DAY,
      window: { from_ms: d0, until_ms: d0 + 7 * DAY },
    }),
    vm: "019a0f3c-0000-7000-8009-000000000001",
    name: "web-01",
    deleted: false,
    step: "day",
    segments: [
      segment(d0, d0 + 2 * DAY),
      segment(d0 + 2 * DAY, d0 + 4 * DAY, {
        vcpus: 2,
        changed_by: {
          actor: "kim",
          source: "web",
          request: "019a0f3c-0000-7000-800a-000000000001",
        },
      }),
      segment(d0 + 4 * DAY, d0 + 7 * DAY, {
        vcpus: 2,
        power: "stopped",
        configured_memory_mib: 4096,
      }),
    ],
    disks: [
      {
        volume: "019a0f3c-0000-7000-8002-000000000001",
        name: "web-01-root",
        pool: { name: "local" },
        power: "running",
        size_bytes: 20 * 1024 ** 3,
        from_ms: d0,
        until_ms: d0 + 7 * DAY,
      },
    ],
    bars: Array.from({ length: 7 }, (_, i) =>
      bar(d0 + i * DAY, `2026-11-0${i + 1}`, {
        net_rx_packets: 1000 * (i + 1),
        net_tx_packets: 500 * (i + 1),
        net_rx_bytes: 1024 ** 2 * (i + 1),
        net_tx_bytes: 1024 * (i + 1),
      }),
    ),
    totals: amounts({
      running_hours: 96,
      running_ms: 96 * 3_600_000,
      vcpu_hours_running: 144,
      net_rx_packets: 28_000,
      net_tx_packets: 14_000,
      net_rx_bytes: 28 * 1024 ** 2,
      net_tx_bytes: 28 * 1024,
    }),
    ...over,
  };
}
