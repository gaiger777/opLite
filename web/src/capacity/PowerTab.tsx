// 용량 계획 › 전원(계획 93-7, 설계 §14 — DPM 상태): 모드와 클러스터 사용률, 추천 카드(적용 — 리더가 다시 확인한 뒤 실행),
// 끄기를 멈춘 까닭과 노드마다 후보 아닌 까닭, 최근 행동 시간줄, 노드별 단계(깨우기 방법·검증·대기 횟수·아낀 kWh). `GET /dpm`을
// 15초마다. 늦게 읽는 조각이다(문구 `energy.*`와 함께 — `CapacityPlanningPage`).
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { ListPending } from "@/components/ListPending";
import { useRows } from "@/components/Pager";
import { Section } from "@/components/Section";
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
import { DPM_KEY, useDpm } from "@/energy/api";
import { energyError } from "@/energy/errors";
import { formatKwh, moving, PHASE_TONE } from "@/energy/model";
import { OffLine, PlanView } from "@/energy/PlanView";
import { formatTime } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";

export function PowerTab() {
  const { t, i18n } = useTranslation();
  const lang = i18n.language;
  const api = useApi();
  const queryClient = useQueryClient();
  const admin = usePermissions().has("cluster.admin");
  const nodes = useList("node");
  const dpm = useDpm();
  const [applying, setApplying] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { rows, pager } = useRows("power-nodes", dpm.data?.nodes ?? []);
  if (!dpm.data) return <ListPending error={dpm.error} />;
  const d = dpm.data;
  const board = d.board;
  const names = new Map((nodes.data ?? []).map((n) => [n.id, n.name]));
  const recs = board?.recommendations ?? [];
  const actions = [...(board?.actions ?? [])].reverse();

  async function apply(id: string) {
    setApplying(id);
    setError(null);
    try {
      await call(api.POST("/dpm/recommendations/{id}/apply", { params: { path: { id } } }));
      toast.success(t("energy.tab.applied"));
      await queryClient.invalidateQueries({ queryKey: DPM_KEY });
    } catch (err) {
      setError(energyError(t, err));
    } finally {
      setApplying(null);
    }
  }

  return (
    <div className="flex flex-col gap-5">
      <p className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
        <span>
          <span className="text-muted-foreground">{t("energy.settings.dpm.mode")}</span>{" "}
          <span data-dpm-mode className="font-medium">
            {t(`energy.mode.${d.settings.mode ?? "off"}`)}
          </span>
        </span>
        {board?.cluster_u !== undefined && (
          <span className="text-muted-foreground tabular-nums">
            {t("energy.tab.clusterU", { u: Math.round(board.cluster_u) })}
          </span>
        )}
        <span className="text-muted-foreground tabular-nums">
          {t("energy.tab.saved", { kwh: formatKwh(d.saved_wh / 1000, lang) })}
        </span>
        {board?.computed_at && (
          <span className="text-muted-foreground">
            {t("energy.tab.computedAt", {
              time: formatTime(new Date(board.computed_at * 1000), lang),
            })}
          </span>
        )}
        {admin && (
          <Link to="/settings#card-energy-dpm" className="underline underline-offset-4">
            {t("energy.tab.settings")}
          </Link>
        )}
      </p>
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      <Section title={t("energy.tab.recommendations")} card>
        {recs.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            {d.settings.mode === "recommend"
              ? t("energy.tab.noRecs")
              : t("energy.tab.recsInRecommend")}
          </p>
        ) : (
          <ul className="flex flex-col gap-2">
            {recs.map((r) => (
              <li
                key={r.id}
                data-recommendation={r.action}
                className="flex flex-wrap items-center gap-3 rounded-md border px-3 py-2 text-sm"
              >
                <div className="min-w-0 flex-1">
                  {r.action === "standby" && r.off ? (
                    <OffLine off={r.off} name={r.name} />
                  ) : (
                    <p className="font-medium">
                      {t(`energy.tab.rec.${r.action}`, { node: r.name })}
                      {r.reason && (
                        <span className="font-normal text-muted-foreground">
                          {" "}
                          — {t(`energy.wakeReason.${r.reason}`)}
                        </span>
                      )}
                    </p>
                  )}
                </div>
                {admin && (
                  <Button size="sm" disabled={applying !== null} onClick={() => void apply(r.id)}>
                    {t("energy.tab.apply")}
                  </Button>
                )}
              </li>
            ))}
          </ul>
        )}
      </Section>
      {board && (
        <Section title={t("energy.tab.decision")} card>
          <PlanView plan={{ ...board, wake: [] }} names={names} />
        </Section>
      )}
      <Section title={t("energy.tab.nodes")} card>
        {d.nodes.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("energy.tab.noNodes")}</p>
        ) : (
          <div className="min-w-0 overflow-x-auto">
            <Table aria-label={t("energy.tab.nodes")}>
              <TableHeader>
                <TableRow>
                  <TableHead>{t("common.name")}</TableHead>
                  <TableHead>{t("energy.tab.phase")}</TableHead>
                  <TableHead>{t("energy.dialog.wake")}</TableHead>
                  <TableHead>{t("energy.tab.verified")}</TableHead>
                  <TableHead className="text-right">{t("energy.tab.cycles")}</TableHead>
                  <TableHead className="text-right">{t("energy.tab.savedCol")}</TableHead>
                </TableRow>
              </TableHeader>
              <TableBody>
                {rows.map((n) => (
                  <TableRow key={n.node} data-node-phase={n.phase}>
                    <TableCell className="font-medium whitespace-nowrap">
                      <Link
                        to={`/nodes/${encodeURIComponent(n.name)}`}
                        className="underline-offset-4 hover:underline"
                      >
                        {n.name}
                      </Link>
                      {n.dpm === "exclude" && (
                        <span className="ml-2 text-xs text-muted-foreground">
                          {t("energy.membership.exclude")}
                        </span>
                      )}
                    </TableCell>
                    <TableCell>
                      <StatusChip
                        tone={PHASE_TONE[n.phase]}
                        busy={moving(n.phase)}
                        hint={n.phase !== "active" && stateHint(`energy.${n.phase}`)}
                      >
                        {t(`energy.phase.${n.phase}`)}
                      </StatusChip>
                    </TableCell>
                    <TableCell className="whitespace-nowrap">
                      {n.wake.map((w) => t(`energy.wake.${w}`)).join(" → ")}
                    </TableCell>
                    <TableCell className="whitespace-nowrap">
                      {n.wake_verified
                        ? t("energy.tab.verifiedValue", {
                            method: t(`energy.wake.${n.wake_verified.method}`),
                            secs: n.wake_verified.secs,
                          })
                        : t("energy.tab.notVerified")}
                    </TableCell>
                    <TableCell className="text-right tabular-nums">{n.cycles}</TableCell>
                    <TableCell className="text-right tabular-nums whitespace-nowrap">
                      {formatKwh(n.saved_wh / 1000, lang)}
                    </TableCell>
                  </TableRow>
                ))}
              </TableBody>
            </Table>
          </div>
        )}
        {pager}
      </Section>
      <Section title={t("energy.tab.actions")} card>
        {actions.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("energy.tab.noActions")}</p>
        ) : (
          <ol className="flex flex-col gap-1.5 text-sm" aria-label={t("energy.tab.actions")}>
            {actions.map((a) => (
              <li key={`${a.at}-${a.node}-${a.action}`} className="flex flex-wrap gap-x-3">
                <time
                  dateTime={new Date(a.at * 1000).toISOString()}
                  className="text-muted-foreground tabular-nums"
                >
                  {formatTime(new Date(a.at * 1000), lang)}
                </time>
                <span className="font-medium">
                  {t(`energy.tab.rec.${a.action}`, { node: a.name })}
                </span>
                <span className="min-w-0 text-muted-foreground">{a.detail}</span>
              </li>
            ))}
          </ol>
        )}
      </Section>
    </div>
  );
}
