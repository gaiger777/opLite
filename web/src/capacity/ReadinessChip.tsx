import { useTranslation } from "react-i18next";

import type { HaReadiness, NodeFailureSummary, ReadinessLevel } from "@/capacity/api";
import { StatusChip, type StatusTone } from "@/components/StatusChip";

export const LEVEL_TONE: Record<ReadinessLevel, StatusTone> = {
  ok: "success",
  degraded: "warning",
  insufficient: "danger",
};

/** 못 켜는 HA VM 수(꺼진 채 두는 `state: stopped` VM은 세지 않는다 — 서버 판정과 같다) */
export function strandedCount(node: Pick<NodeFailureSummary, "stranded">): number {
  return (node.stranded ?? []).filter((s) => !s.stays_stopped).length;
}

/** 판정의 가장 나쁜 노드(부족이면 못 켜는 것이 가장 많은, 아니면 넘치는 노드가 있는 첫 노드) */
export function worstNode(readiness: HaReadiness): NodeFailureSummary | undefined {
  const bad = readiness.nodes.filter((n) => n.level === readiness.level);
  return [...bad].sort((a, b) => strandedCount(b) - strandedCount(a))[0];
}

/**
 * 노드 장애 대비 판정 한 줄(쉬운 말 — 대시보드 2차에서 "N+1"을 뺐다): "노드 1대가 멈춰도 버팀", "svc02가 멈추면 HA VM 3개를 못 켬",
 * "svc02가 멈추면 svc01 메모리 넘침".
 */
export function readinessText(
  t: (key: string, values?: Record<string, unknown>) => string,
  readiness: HaReadiness,
): string {
  const worst = worstNode(readiness);
  if (readiness.level === "ok" || !worst) return t("capacityPlan.ha.chip.ok");
  if (readiness.level === "insufficient") {
    return t("capacityPlan.ha.chip.insufficient", {
      node: worst.name,
      count: strandedCount(worst),
    });
  }
  const over = [...(worst.overcommitted_nodes ?? []), ...(worst.oom_risk_nodes ?? [])];
  return over.length > 0
    ? t("capacityPlan.ha.chip.degradedMemory", {
        node: worst.name,
        targets: [...new Set(over)].join(", "),
      })
    : t("capacityPlan.ha.chip.degradedRules", { node: worst.name });
}

/** 판정 칩(색 + 글) */
export function ReadinessChip({ readiness }: { readiness: HaReadiness }) {
  const { t } = useTranslation();
  return (
    // 긴 판정(노드 이름·대상)은 좁은 화면에서 줄을 바꾼다
    <StatusChip
      tone={LEVEL_TONE[readiness.level]}
      data-level={readiness.level}
      className="h-auto min-h-5 py-0.5 whitespace-normal"
    >
      {readinessText(t, readiness)}
    </StatusChip>
  );
}
