import { ChevronDown, ChevronRight } from "lucide-react";
import { Fragment, useId } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";

import { type NodeFailureSummary, useHaReadiness, useStepPreview } from "@/capacity/api";
import { ComputedAt, FailureResult, Pending, ReadinessBand, SimError } from "@/capacity/parts";
import { LEVEL_TONE, strandedCount } from "@/capacity/ReadinessChip";
import { useRows } from "@/components/Pager";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatCapacity } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";

/**
 * 펼친 노드: 그 노드의 장애를 한 단계 시뮬레이션해 VM → 대상 표와 받는 노드의 전·후 막대를 보인다. 판정이 새로 나오면
 * (`computedAt`) 다시 묻는다 — 따로 폴링하지 않는다.
 */
function FailureDetail({ node, computedAt }: { node: NodeFailureSummary; computedAt?: number }) {
  const preview = useStepPreview({ fail: { nodes: [node.name] } }, computedAt);
  const failure = preview.data?.steps[0];
  if (!failure || !("fail" in failure)) {
    return preview.isError ? (
      <SimError error={preview.error} onRetry={() => void preview.refetch()} />
    ) : (
      <Pending error={null} />
    );
  }
  return <FailureResult failure={failure.fail} />;
}

const COLS = 8;

/**
 * HA 대비 탭(계획 81 설계 §4): 리더가 10초마다 미리 고르는 "노드마다 그 노드가 죽으면"의 결과 — N+1 판정 띠, 노드마다 한 줄
 * (HA VM 수·옮김·못 켬·넘치는 노드·남는 메모리), 줄을 펼치면 VM → 대상 표와 받는 노드의 전·후. 펼친 노드는 주소(`?node=`)에 둔다
 * (노드 상세의 "자세히"가 그 줄을 펼쳐 연다).
 */
export function HaTab() {
  const { t } = useTranslation();
  const report = useHaReadiness();
  const [params, setParams] = useSearchParams();
  const open = params.get("node");
  const tableId = useId();
  const toggle = (name: string) =>
    setParams(
      (p) => {
        if (open === name) p.delete("node");
        else p.set("node", name);
        return p;
      },
      { replace: true },
    );
  const { rows, pager } = useRows("ha-readiness", report.data?.readiness?.nodes ?? []);
  if (!report.data) {
    return <Pending error={report.error} />;
  }
  const { readiness, computed_at, stale } = report.data;
  if (!readiness) {
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("capacityPlan.ha.notYet")}
      </p>
    );
  }
  return (
    <div className="flex flex-col gap-5">
      <ReadinessBand readiness={readiness} />
      <ComputedAt at={computed_at} stale={stale} />
      <section className="flex flex-col gap-2">
        <h2 id={tableId} className="font-medium">
          {t("capacityPlan.ha.nodesTitle")}
        </h2>
        <Table aria-labelledby={tableId}>
          <TableHeader>
            <TableRow>
              <TableHead className="w-10">
                <span className="sr-only">{t("capacityPlan.ha.expand")}</span>
              </TableHead>
              <TableHead>{t("capacityPlan.ha.col.node")}</TableHead>
              <TableHead>{t("capacityPlan.ha.col.level")}</TableHead>
              <TableHead>{t("capacityPlan.ha.col.haVms")}</TableHead>
              <TableHead>{t("capacityPlan.ha.col.moves")}</TableHead>
              <TableHead>{t("capacityPlan.ha.col.stranded")}</TableHead>
              <TableHead>{t("capacityPlan.ha.col.over")}</TableHead>
              <TableHead>{t("capacityPlan.ha.col.spare")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {readiness.nodes.length === 0 && (
              <TableRow>
                <TableCell colSpan={COLS} className="text-muted-foreground">
                  {t("capacityPlan.ha.noNodes")}
                </TableCell>
              </TableRow>
            )}
            {rows.map((n) => {
              const expanded = open === n.name;
              const stranded = strandedCount(n);
              const over = [
                ...new Set([...(n.overcommitted_nodes ?? []), ...(n.oom_risk_nodes ?? [])]),
              ];
              const detailId = `ha-detail-${n.node}`;
              return (
                <Fragment key={n.node}>
                  <TableRow data-node={n.name}>
                    <TableCell>
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        aria-expanded={expanded}
                        aria-controls={expanded ? detailId : undefined}
                        aria-label={t("capacityPlan.ha.expandNode", { node: n.name })}
                        onClick={() => toggle(n.name)}
                      >
                        {expanded ? <ChevronDown /> : <ChevronRight />}
                      </Button>
                    </TableCell>
                    <TableCell className="font-medium">{n.name}</TableCell>
                    <TableCell>
                      <StatusChip
                        tone={LEVEL_TONE[n.level]}
                        hint={
                          n.level === "degraded"
                            ? stateHint("capacity.haDegraded")
                            : n.level === "insufficient" && stateHint("capacity.haInsufficient")
                        }
                      >
                        {t(`capacityPlan.ha.level.${n.level}`)}
                      </StatusChip>
                    </TableCell>
                    <TableCell className="tabular-nums">{n.ha_vms}</TableCell>
                    <TableCell className="tabular-nums">{n.moves}</TableCell>
                    <TableCell
                      className={
                        stranded > 0 ? "font-medium text-danger-fg tabular-nums" : "tabular-nums"
                      }
                    >
                      {stranded}
                    </TableCell>
                    <TableCell>{over.length > 0 ? over.join(", ") : "—"}</TableCell>
                    <TableCell className="tabular-nums whitespace-nowrap">
                      {formatCapacity(n.spare_mib)}
                    </TableCell>
                  </TableRow>
                  {expanded && (
                    <TableRow className="hover:bg-transparent">
                      <TableCell
                        colSpan={COLS}
                        id={detailId}
                        className="bg-muted/30 whitespace-normal"
                      >
                        <div className="flex flex-col gap-3 py-2">
                          <p className="text-sm font-medium">
                            {t("capacityPlan.ha.ifFails", { node: n.name })}
                          </p>
                          {(n.broken_rules ?? []).length > 0 && (
                            <p className="text-sm text-warning-fg">
                              {t("capacityPlan.result.broken", {
                                rules: n.broken_rules!.join(", "),
                              })}
                            </p>
                          )}
                          <FailureDetail node={n} computedAt={computed_at} />
                        </div>
                      </TableCell>
                    </TableRow>
                  )}
                </Fragment>
              );
            })}
          </TableBody>
        </Table>
        {pager}
        <p className="text-xs text-muted-foreground">{t("capacityPlan.ha.note")}</p>
      </section>
    </div>
  );
}
