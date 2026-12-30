// 노드 화면 안의 용량 조각(계획 81 설계 §4): 노드 상세의 "이 노드가 죽으면" 칸(리더의 미리 고르기 결과에서 그 노드 줄)과
// 유지보수(비우기) 대화상자의 "비우기 미리 보기"(시뮬레이션 `drain` 한 단계). 섞인 판(409)·권한 없음(403)이면 아무것도 보이지
// 않는다 — 노드 화면은 그대로 쓸 수 있어야 한다.
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { ApiError } from "@/api/client";
import type { Node } from "@/api/types";
import { useHaReadiness, useStepPreview } from "@/capacity/api";
import { drainBlockedReason, HiddenVms, SimError, StrandedReason } from "@/capacity/parts";
import { LEVEL_TONE, strandedCount } from "@/capacity/ReadinessChip";
import { StatusChip } from "@/components/StatusChip";
import { stateHint } from "@/stateHints/stateHint";

const hidden = (error: unknown) =>
  error instanceof ApiError && (error.status === 403 || error.status === 409);

/** 노드 상세 "이 노드가 죽으면": 판정·HA VM·옮김·못 켜는 VM(까닭)·넘치는 노드, 용량 계획 HA 대비 탭으로 */
export function NodeFailurePanel({ node }: { node: Node }) {
  const { t } = useTranslation();
  const report = useHaReadiness(!node.spec.witness);
  if (node.spec.witness || hidden(report.error)) return null;
  if (!report.data && report.isError) {
    return (
      <section
        aria-labelledby="node-if-fails"
        className="flex flex-col gap-2 rounded-lg border px-4 py-3"
        data-node-failure=""
      >
        <h2 id="node-if-fails" className="font-medium">
          {t("capacityPlan.node.title")}
        </h2>
        <SimError error={report.error} onRetry={() => void report.refetch()} />
      </section>
    );
  }
  if (!report.data?.readiness) return null;
  const row = report.data.readiness.nodes.find((n) => n.node === node.id);
  const stranded = row ? (row.stranded ?? []).filter((s) => !s.stays_stopped) : [];
  const over = row
    ? [...new Set([...(row.overcommitted_nodes ?? []), ...(row.oom_risk_nodes ?? [])])]
    : [];
  return (
    <section
      aria-labelledby="node-if-fails"
      className="flex flex-col gap-2 rounded-lg border px-4 py-3"
      data-node-failure=""
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="node-if-fails" className="font-medium">
          {t("capacityPlan.node.title")}
        </h2>
        {row && (
          <StatusChip
            tone={LEVEL_TONE[row.level]}
            hint={
              row.level === "degraded"
                ? stateHint("capacity.haDegraded")
                : row.level === "insufficient" && stateHint("capacity.haInsufficient")
            }
          >
            {t(`capacityPlan.ha.level.${row.level}`)}
          </StatusChip>
        )}
      </div>
      {!row ? (
        <p className="text-sm text-muted-foreground">{t("capacityPlan.node.notHa")}</p>
      ) : (
        <>
          <p className="text-sm">
            {row.ha_vms === 0
              ? t("capacityPlan.node.noHaVms")
              : t("capacityPlan.node.summary", {
                  count: row.ha_vms,
                  moves: row.moves,
                  stranded: strandedCount(row),
                })}
          </p>
          {stranded.length > 0 && (
            <ul className="list-disc pl-5 text-sm text-danger-fg">
              {stranded.map((s) => (
                <li key={s.vm}>
                  <span className="font-medium">{s.vm_name}</span>
                  <span className="text-muted-foreground">
                    {" — "}
                    <StrandedReason reason={s.reason} />
                  </span>
                </li>
              ))}
            </ul>
          )}
          <HiddenVms count={row.hidden_vms} />
          {over.length > 0 && (
            <p className="text-sm text-warning-fg">
              {t("capacityPlan.node.over", { nodes: over.join(", ") })}
            </p>
          )}
          <Link
            to={`/capacity-planning?tab=ha&node=${encodeURIComponent(node.name)}`}
            className="w-fit text-sm underline-offset-4 hover:underline"
          >
            {t("capacityPlan.node.more")}
          </Link>
        </>
      )}
    </section>
  );
}

/** 비우기 미리 보기에서 이름을 늘어놓는 수(옮기는 VM·남는 VM) — 대화상자가 VM 수백 개로 길어지지 않게 */
const PREVIEW_NAMES = 20;

/**
 * 비우기 미리 보기: 비우기 Task와 같은 차례·대상 고르기로 어디로 옮기고 무엇이 남는지. 옮기는 VM은 받는 노드마다 수 + 앞 20개
 * 이름("외 n개"), 남는 VM도 20개까지.
 */
export function DrainPreview({ node }: { node: Node }) {
  const { t } = useTranslation();
  const preview = useStepPreview({ drain: { node: node.name } });
  if (hidden(preview.error)) return null;
  const result = preview.data?.steps[0];
  const more = (total: number) =>
    total > PREVIEW_NAMES ? t("capacityPlan.result.more", { count: total - PREVIEW_NAMES }) : "";
  let body: React.ReactNode;
  if (preview.isError) {
    body = <SimError alert={false} error={preview.error} onRetry={() => void preview.refetch()} />;
  } else if (!result || !("drain" in result)) {
    body = <p className="text-muted-foreground">{t("capacityPlan.drain.loading")}</p>;
  } else {
    const { moved, blocked = [] } = result.drain;
    const byNode = new Map<string, number>();
    for (const m of moved) byNode.set(m.to_name, (byNode.get(m.to_name) ?? 0) + 1);
    const names = moved.slice(0, PREVIEW_NAMES).map((m) => `${m.vm_name} → ${m.to_name}`);
    body = (
      <>
        {(moved.length > 0 || !result.drain.hidden_vms) && (
          <p>
            {moved.length === 0
              ? t("capacityPlan.result.nothingToMove")
              : t("capacityPlan.drain.moves", {
                  count: moved.length,
                  list: [...byNode]
                    .map(([to, count]) => t("capacityPlan.result.onNode", { node: to, count }))
                    .join(", "),
                })}
          </p>
        )}
        <HiddenVms count={result.drain.hidden_vms} className="text-muted-foreground" />
        {moved.length > 0 && (
          <p className="text-muted-foreground">
            {t("capacityPlan.drain.list", {
              list: [...names, more(moved.length)].filter(Boolean).join(", "),
            })}
          </p>
        )}
        {blocked.length > 0 && (
          <ul className="list-disc pl-5 text-danger-fg">
            {blocked.slice(0, PREVIEW_NAMES).map((b) => (
              <li key={b.vm_name}>
                <span className="font-medium">{b.vm_name}</span>
                <span className="text-muted-foreground"> — {drainBlockedReason(t, b)}</span>
              </li>
            ))}
            {blocked.length > PREVIEW_NAMES && <li>{more(blocked.length)}</li>}
          </ul>
        )}
      </>
    );
  }
  return (
    <div className="flex flex-col gap-1 rounded-md border px-3 py-2 text-sm" data-drain-preview="">
      <p className="font-medium">{t("capacityPlan.drain.title")}</p>
      {body}
    </div>
  );
}
