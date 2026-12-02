// 자원의 값 묶음(계획 75, 대시보드 2차 리뷰 1에서 다시 짬): 자세히 판·클러스터 정보·노드 자세히가 같은 묶음을 쓴다. 규칙은 홈
// 전체와 같다 — **고정 값은 숫자**(`facts`: "할당"·"실행 중"·"전체 용량"), **막대는 지금 쓰는 양만**(`rows`: "사용").
// "할당"은 어디서나 있는 모든 VM의 몫(꺼진 것도, 템플릿 빼고 — 서버가 알려 줄 때만 보인다)이고, 켜져 있는 VM의 몫은 "실행
// 중"이다(오버커밋 주의·위험은 이 값에만 붙는다). 문구는 늦게 읽는 `physical.*`(physical/i18n)와 공용 `meter.*`·`home.*`다.
import type { TFunction } from "i18next";

import type { MeterRow } from "@/components/UsageMeter";
import { formatBytes, formatCapacity } from "@/lib/format";
import { CPU_OVERCOMMIT_LIMIT, type CapacityRow, type Measure } from "@/physical/capacity";

/** 숫자 사실 하나. `ratio`는 값 ÷ 전체("×1.6"으로 덧붙인다): `risk`면 한도에 가까울 때 주의·위험 색과 글 */
export interface Fact {
  name: string;
  text: string;
  ratio?: { value: number; total: number; limit?: number; risk: boolean };
}

export interface MeterParts {
  facts: Fact[];
  /** 지금 쓰는 양(막대) */
  rows: MeterRow[];
  note?: string;
}

const of = (format: (n: number) => string, value: number, total: number) =>
  `${format(value)} / ${format(total)}`;

/**
 * CPU: 할당(있는 모든 VM ÷ 논리 CPU 전체 — 넘쳐도 위험이 아니다), 실행 중(공유 vCPU ÷ 공유 스레드, ×4까지는 정상 — 넘침 주의는
 * 여기에만), 사용(지난 1분 노드 전체 사용률 — 막대). 전용은 덧붙임 글.
 */
export function cpuMeter(
  t: TFunction,
  row: Pick<CapacityRow, "cpu" | "cpuThreads" | "cpuUsePct" | "cpuDedicated">,
): MeterParts {
  const facts: Fact[] = [];
  if (row.cpu.defined !== undefined) {
    facts.push({
      name: t("meter.allocated"),
      text: t("home.cpuAllocShort", { vcpus: row.cpu.defined, threads: row.cpuThreads }),
      ratio: { value: row.cpu.defined, total: row.cpuThreads, risk: false },
    });
  }
  facts.push({
    name: t("home.running"),
    text: t("physical.bar.cpu", { allocated: row.cpu.allocated ?? 0, total: row.cpu.total }),
    ratio: {
      value: row.cpu.allocated ?? 0,
      total: row.cpu.total,
      limit: CPU_OVERCOMMIT_LIMIT,
      risk: true,
    },
  });
  const rows: MeterRow[] = [];
  if (row.cpuUsePct !== undefined) {
    rows.push({
      name: t("meter.used"),
      value: row.cpuUsePct,
      total: 100,
      text: t("physical.bar.nodeWide"),
    });
  }
  return {
    facts,
    rows,
    note: row.cpuDedicated ? t("physical.bar.dedicated", row.cpuDedicated) : undefined,
  };
}

/** 메모리(MiB): 할당(있는 모든 VM), 실행 중(켜진 VM — 넘치면 주의), 사용(막대) — 모두 노드 전체 메모리에 대해 */
export function memoryMeter(t: TFunction, m: Measure): MeterParts {
  const facts: Fact[] = [];
  if (m.defined !== undefined) {
    facts.push({
      name: t("meter.allocated"),
      text: of(formatCapacity, m.defined, m.total),
      ratio: { value: m.defined, total: m.total, risk: false },
    });
  }
  facts.push({
    name: t("home.running"),
    text: of(formatCapacity, m.allocated ?? 0, m.total),
    ratio: { value: m.allocated ?? 0, total: m.total, risk: true },
  });
  const rows: MeterRow[] = [];
  if (m.used !== undefined) {
    rows.push({
      name: t("meter.used"),
      value: m.used,
      total: m.total,
      text: of(formatCapacity, m.used, m.total),
    });
  }
  return { facts, rows };
}

/** 스토리지(바이트): 전체 용량, 할당(만든 디스크 크기의 합), 사용(막대). 풀이 없으면 글만 */
export function storageMeter(t: TFunction, m: Measure): MeterParts {
  if (m.total <= 0 && !m.allocated) {
    return { facts: [], rows: [], note: t("physical.bar.noStorage") };
  }
  const facts: Fact[] = [
    { name: t("home.capacityTotal"), text: formatBytes(m.total) },
    {
      name: t("meter.allocated"),
      text: formatBytes(m.allocated ?? 0),
      ratio: { value: m.allocated ?? 0, total: m.total, risk: false },
    },
  ];
  const rows: MeterRow[] = [];
  if (m.used !== undefined) {
    rows.push({
      name: t("meter.used"),
      value: m.used,
      total: m.total,
      text: of(formatBytes, m.used, m.total),
    });
  }
  return { facts, rows };
}
