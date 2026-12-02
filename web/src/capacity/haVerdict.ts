// 노드 장애 대비 판정의 한 가지 읽기(대시보드 2차 리뷰 1): 홈 상태 띠의 타일과 용량 여유 카드의 칩이 같은 함수를 쓴다 — 한쪽은
// "HA 꺼짐"·"아직 모름"인데 다른 쪽은 초록 "버팀"인 일이 없게. 판정이 "충족"이어도 지킬 HA VM이 하나도 없으면 "버팀"이 아니라
// 중립 "지킬 HA VM 없음"이다(지킨 것이 없다).
import type { TFunction } from "i18next";

import { type HaReadinessReport, isUpgrading } from "@/capacity/api";
import { strandedCount, worstNode } from "@/capacity/ReadinessChip";
import { errorMessage } from "@/i18n/errors";
import { formatCapacity } from "@/lib/format";

export interface HaVerdict {
  /**
   * `upgrading`: 섞인 판(409) — 보이지 않는다. `loading`·`error`: 아직·못 읽음. `unknown`: 판정 전·오래된 판정. `off`: HA를
   * 받을 노드가 없다(펜싱 없음). `none`: 지킬 HA VM이 없다. 나머지는 판정 그대로.
   */
  kind:
    | "upgrading"
    | "loading"
    | "error"
    | "unknown"
    | "off"
    | "none"
    | "ok"
    | "degraded"
    | "insufficient";
  tone: "success" | "warning" | "danger" | "neutral";
  /** 큰 글("1대 멈춰도 버팀", "HA 꺼짐", "아직 모름") */
  value: string;
  /** 까닭 한 줄 */
  line?: string;
}

export function haVerdict(
  t: TFunction,
  query: { data?: HaReadinessReport; isError: boolean; error: unknown },
): HaVerdict {
  if (isUpgrading(query.error)) {
    return { kind: "upgrading", tone: "neutral", value: "" };
  }
  // 다시 읽기가 실패하면 옛 판정을 지금 것으로 보이지 않는다
  if (!query.data || query.isError) {
    return query.isError
      ? { kind: "error", tone: "neutral", value: errorMessage(t, query.error) }
      : { kind: "loading", tone: "neutral", value: t("common.loading") };
  }
  const ready = query.data.readiness;
  if (!ready || query.data.stale) {
    return {
      kind: "unknown",
      tone: "neutral",
      value: t("home.health.haUnknown"),
      line: t(ready ? "home.health.haStale" : "home.health.haPending"),
    };
  }
  if (ready.nodes.length === 0) {
    // HA를 받을 노드가 없다(펜싱 없음) — 판정할 것이 없다: 충족도 모름도 아닌 중립
    return {
      kind: "off",
      tone: "neutral",
      value: t("home.health.haOff"),
      line: t("home.health.haOffLine"),
    };
  }
  const worst = worstNode(ready);
  if (ready.level === "ok" || !worst) {
    if (ready.nodes.every((n) => n.ha_vms === 0)) {
      return {
        kind: "none",
        tone: "neutral",
        value: t("home.health.haNone"),
        line: t("home.health.haNoneLine"),
      };
    }
    return {
      kind: "ok",
      tone: "success",
      value: t("home.health.haLevel.ok"),
      line: t("home.health.haSpare", { memory: formatCapacity(Math.max(0, ready.spare_mib)) }),
    };
  }
  if (ready.level === "insufficient") {
    return {
      kind: "insufficient",
      tone: "danger",
      value: t("home.health.haLevel.insufficient"),
      line: t("home.health.haStranded", { node: worst.name, count: strandedCount(worst) }),
    };
  }
  const over = (worst.overcommitted_nodes ?? []).length + (worst.oom_risk_nodes ?? []).length;
  return {
    kind: "degraded",
    tone: "warning",
    value: t("home.health.haLevel.degraded"),
    line: t(over > 0 ? "home.health.haMemory" : "home.health.haRules", { node: worst.name }),
  };
}
