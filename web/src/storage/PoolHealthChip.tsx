import { useTranslation } from "react-i18next";

import { ChipSlot, StatusChip, type StatusTone } from "@/components/StatusChip";
import { stateHint } from "@/stateHints/stateHint";
import { POOL_HEALTHS, type PoolHealth, poolHealth, type poolNodes } from "@/storage/pools";

const TONE: Record<PoolHealth, StatusTone> = {
  ready: "success",
  partial: "warning",
  notReady: "danger",
  offline: "neutral",
  unknown: "neutral",
};

/**
 * 풀 줄의 상태 칩(노드마다의 상태를 하나로 — 노드마다는 서랍 개요에). 일부만 준비됐으면 "n/m"을 붙인다. 자리 폭은 가장 긴 상태
 * 글의 폭으로 고정한다(실시간 상태가 바뀌어도 열이 움직이지 않게 — 계획 85 틀 T1 규칙 8).
 */
export function PoolHealthChip({ nodes }: { nodes: ReturnType<typeof poolNodes> }) {
  const { t } = useTranslation();
  const { health, ready, total } = poolHealth(nodes);
  // 못 쓰는 노드와 까닭: "svc02 (오프라인), svc03 (mount failed)"
  const bad = nodes
    .filter((n) => n.offline || !n.state?.ready)
    .map((n) => {
      const why = n.offline ? t("dashboard.nodeOffline") : n.state?.error;
      return why ? `${n.name} (${why})` : n.name;
    })
    .join(", ");
  const label = (h: PoolHealth) =>
    h === "partial" ? t("pools.health.partial", { ready, total }) : t(`pools.health.${h}`);
  return (
    <ChipSlot labels={POOL_HEALTHS.map(label)}>
      <StatusChip
        tone={TONE[health]}
        hint={health !== "ready" && stateHint(`pool.${health}`, { nodes: bad })}
      >
        {label(health)}
      </StatusChip>
    </ChipSlot>
  );
}
