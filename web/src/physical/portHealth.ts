// 포트 건강(계획 82-6 §7.6): 실시간 표본의 오류율과 "속도 낮아짐"(노드가 기억한 가장 높은 속도 `KnownPort.speed_mbps`보다 낮게
// 붙음). 물리 관계 포트 표(`ChainDiagram`)와 노드 인터페이스 대화상자가 같이 쓴다.
import type { components } from "@/api/schema";
import type { Node } from "@/api/types";

type IfaceSample = components["schemas"]["IfaceSample"];

/** 노드 실시간 표본의 간격(초) — `rx_errors`·`tx_errors`는 직전 표본 뒤 늘어난 수다. */
export const SAMPLE_SECS = 5;

/** 포트 이름 → 노드가 기억한 가장 높은 속도(Mb/s). 서버가 아직 알리지 않으면(옛 노드) 비어 있다. */
export function knownSpeeds(node: Pick<Node, "status"> | undefined): Map<string, number> {
  const out = new Map<string, number>();
  for (const p of node?.status.known_ports ?? []) {
    if (p.speed_mbps && p.speed_mbps > 0) out.set(p.name, p.speed_mbps);
  }
  return out;
}

/** 지금 속도가 기억한 속도보다 낮으면 둘(아니면 `null`) */
export function speedDrop(
  known: ReadonlyMap<string, number> | undefined,
  name: string,
  now: number | null | undefined,
): { from: number; to: number } | null {
  const from = known?.get(name);
  return from && now && now > 0 && now < from ? { from, to: now } : null;
}

/** "10G", "2.5G", "100M" */
export function shortSpeed(mbps: number): string {
  return mbps >= 1000 ? `${Math.round(mbps / 100) / 10}G` : `${mbps}M`;
}

/** 초당 오류·버림(직전 표본 뒤 늘어난 수 / 표본 간격) */
export function portRates(s: IfaceSample | undefined): { errors: number; drops: number } {
  const per = (n: number) => Math.round((n / SAMPLE_SECS) * 10) / 10;
  return {
    errors: per((s?.rx_errors ?? 0) + (s?.tx_errors ?? 0)),
    drops: per((s?.rx_dropped ?? 0) + (s?.tx_dropped ?? 0)),
  };
}
