// 막대의 줄(계획 75, 사용량 막대 다시 그림): 표·자세히 판·클러스터 정보가 같은 줄을 쓴다. 줄마다 "할당"·"사용" 하나와 그 값만의
// 막대다(한 막대에 겹치지 않는다). 문구는 늦게 읽는 `physical.*`(physical/i18n)와 공용 `meter.*`다.
import type { TFunction } from "i18next";

import type { MeterRow } from "@/components/UsageMeter";
import { formatBytes, formatCapacity } from "@/lib/format";
import { CPU_OVERCOMMIT_LIMIT, type CapacityRow, type Measure } from "@/physical/capacity";

export interface MeterParts {
  rows: MeterRow[];
  note?: string;
}

const of = (format: (n: number) => string, value: number, total: number) =>
  `${format(value)} / ${format(total)}`;

/**
 * CPU: 할당(공유 vCPU ÷ 공유 스레드, ×4까지는 넘쳐도 정상)과 사용(지난 1분 노드 전체 사용률 — 분모가 달라 따로 줄). 전용은
 * 덧붙임 글.
 */
export function cpuMeter(
  t: TFunction,
  row: Pick<CapacityRow, "cpu" | "cpuUsePct" | "cpuDedicated">,
): MeterParts {
  const rows: MeterRow[] = [
    {
      name: t("meter.allocated"),
      value: row.cpu.allocated ?? 0,
      total: row.cpu.total,
      text: t("physical.bar.cpu", { allocated: row.cpu.allocated ?? 0, total: row.cpu.total }),
      limit: CPU_OVERCOMMIT_LIMIT,
    },
  ];
  if (row.cpuUsePct !== undefined) {
    rows.push({
      name: t("meter.used"),
      value: row.cpuUsePct,
      total: 100,
      text: t("physical.bar.nodeWide"),
    });
  }
  return {
    rows,
    note: row.cpuDedicated ? t("physical.bar.dedicated", row.cpuDedicated) : undefined,
  };
}

/** 메모리(MiB): 할당, 사용 — 둘 다 노드 전체 메모리에 대해 */
export function memoryMeter(t: TFunction, m: Measure): MeterParts {
  const rows: MeterRow[] = [
    {
      name: t("meter.allocated"),
      value: m.allocated ?? 0,
      total: m.total,
      text: of(formatCapacity, m.allocated ?? 0, m.total),
    },
  ];
  if (m.used !== undefined) {
    rows.push({
      name: t("meter.used"),
      value: m.used,
      total: m.total,
      text: of(formatCapacity, m.used, m.total),
    });
  }
  return { rows };
}

/** 스토리지(바이트): 프로비전, 사용. 풀이 없으면 줄 없이 글만 */
export function storageMeter(t: TFunction, m: Measure): MeterParts {
  if (m.total <= 0 && !m.allocated) {
    return { rows: [], note: t("physical.bar.noStorage") };
  }
  const rows: MeterRow[] = [
    {
      name: t("meter.provisioned"),
      value: m.allocated ?? 0,
      total: m.total,
      text: of(formatBytes, m.allocated ?? 0, m.total),
    },
  ];
  if (m.used !== undefined) {
    rows.push({
      name: t("meter.used"),
      value: m.used,
      total: m.total,
      text: of(formatBytes, m.used, m.total),
    });
  }
  return { rows };
}
