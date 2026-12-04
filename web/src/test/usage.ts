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
