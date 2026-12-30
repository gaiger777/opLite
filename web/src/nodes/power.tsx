// 노드 상세의 전력 조각(계획 93-7, 설계 §14 — 늦게 읽는 조각, 문구 `energy.*`와 함께): 개요의 "전력" 구획(지금 W·원천 꼬리표·
// 유휴 W·24시간/7일 차트·kWh·탄소)과 머리 아래 대기 띠(단계·까닭·깨우기 단추).
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Moon } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import type { Node } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import { Sparkline } from "@/dashboard/Sparkline";
import { DPM_KEY, type EnergyRange, useEnergyHistory, useNodePower } from "@/energy/api";
import {
  type DpmNodeView,
  formatCo2,
  formatKwh,
  formatWatts,
  hoursMinutes,
  wakeable,
} from "@/energy/model";
import { errorMessage } from "@/i18n/errors";
import { useNow } from "@/lib/useNow";
import { stateHint } from "@/stateHints/stateHint";

/** 단계에 머문 길이("3시간 12분") */
export function useSinceText(since: number): string | null {
  const { t } = useTranslation();
  const now = useNow(60_000);
  if (!since) return null;
  const { h, m } = hoursMinutes(now / 1000 - since);
  return h > 0 ? t("energy.duration.hm", { h, m }) : t("energy.duration.m", { m });
}

/** 깨우기 요청(`POST /nodes/{key}/wake`) */
export function useWake(node: Node) {
  const api = useApi();
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => call(api.POST("/nodes/{key}/wake", { params: { path: { key: node.id } } })),
    onSuccess: () => {
      toast.success(t("energy.band.wakeSent", { name: node.name }));
      void queryClient.invalidateQueries({ queryKey: DPM_KEY });
    },
    onError: (err) => toast.error(errorMessage(t, err)),
  });
}

/**
 * 머리 아래 띠: 전원 관리가 이 노드를 비우는·끄는·대기·깨우는 중이거나 깨우기에 실패했다. 대기·실패면 깨우기 단추(`node.power`).
 * 대기 노드는 오프라인이 뜻한 바다 — 빨간 경고가 아니라 옅은 띠(달 모양).
 */
export function StandbyBand({ node, view }: { node: Node; view: DpmNodeView }) {
  const { t } = useTranslation();
  // 깨우기는 그 노드의 `node.power`(계획 101 — 호스트 폴더로 위임). 루트 admin은 모두 가진다.
  const admin = usePermissions().has("node.power", objectTarget("node", node));
  const wake = useWake(node);
  const since = useSinceText(view.since);
  const by = view.by ? t(`energy.by.${view.by}`) : null;
  const failed = view.phase === "wake_failed";
  return (
    <div
      role="status"
      data-standby-band={view.phase}
      className={
        failed
          ? "flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border border-danger/40 bg-danger-soft px-3 py-2 text-sm"
          : "flex flex-wrap items-center gap-x-3 gap-y-2 rounded-lg border bg-muted/60 px-3 py-2 text-sm"
      }
    >
      {view.phase === "standby" && <Moon aria-hidden className="size-4 text-muted-foreground" />}
      <p className="min-w-0 flex-1">
        <span className="font-medium">{t(`energy.band.${view.phase}`)}</span>
        {(by || since) && (
          <span className="text-muted-foreground"> ({[by, since].filter(Boolean).join(", ")})</span>
        )}
        {failed && view.last_error && (
          <span className="block text-xs text-muted-foreground">{view.last_error}</span>
        )}
      </p>
      {admin && wakeable(view.phase) && (
        <Button
          size="sm"
          variant={failed ? "default" : "outline"}
          disabled={wake.isPending}
          onClick={() => wake.mutate()}
        >
          {t(failed ? "energy.band.wakeAgain" : "energy.band.wake")}
        </Button>
      )}
    </div>
  );
}

/**
 * 개요의 "전력" 구획: 지금 W(원천 꼬리표 — RAPL·모델은 "추정")·유휴 W, 24시간/7일 전력 선과 그 기간의 kWh·탄소. 원천이 없는
 * 노드에는 그리지 않는다(부르는 쪽이 `status.power.source`로 거른다).
 */
export function NodePowerSection({ node }: { node: Node }) {
  const { t, i18n } = useTranslation();
  const lang = i18n.language;
  const [range, setRange] = useState<EnergyRange>("day");
  const reading = useNodePower(node.id, node.status.online);
  const history = useEnergyHistory(range, node.id, node.status.online);
  const live = reading.data?.live;
  const summary = reading.data?.summary ?? node.status.power;
  const source = live?.source ?? summary?.source;
  const idle = live?.idle_w ?? summary?.idle_w;
  const learned = live?.idle_learned ?? summary?.idle_learned;
  const h = history.data;
  const values = h?.power_w ?? [];
  const times = values.map((_, i) => (h?.start ?? 0) + i * (h?.step_ms ?? 0));
  const totals = h?.totals;
  const watts = live?.watts;
  const now = watts !== undefined ? formatWatts(watts, lang) : "—";
  return (
    <Section
      title={t("energy.node.title")}
      card
      actions={
        <ToggleGroup
          type="single"
          variant="outline"
          size="sm"
          spacing={0}
          value={range}
          onValueChange={(v) => v && setRange(v as EnergyRange)}
          aria-label={t("energy.node.range")}
        >
          {(["day", "week"] as const).map((r) => (
            <ToggleGroupItem key={r} value={r} className="px-2.5 text-xs">
              {t(`energy.range.${r}`)}
            </ToggleGroupItem>
          ))}
        </ToggleGroup>
      }
    >
      <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
        <span data-power-now className="text-[20px] leading-6 font-[650] tabular-nums">
          {now}
        </span>
        {source && (
          <StatusChip
            tone={live?.estimated ? "warning" : "neutral"}
            hint={live?.estimated && stateHint("energy.estimatedNode")}
          >
            {t(`energy.source.${source}`)}
            {live?.estimated && ` · ${t("energy.estimated")}`}
          </StatusChip>
        )}
        {idle !== undefined && (
          <span className="text-xs text-muted-foreground tabular-nums">
            {t(learned ? "energy.node.idleLearned" : "energy.node.idle", {
              w: formatWatts(idle, lang),
            })}
          </span>
        )}
        {reading.data?.live_missing && (
          <span className="text-xs text-muted-foreground">
            {t(`energy.node.missing.${reading.data.live_missing}`, {
              defaultValue: t("energy.node.missing.unreachable"),
            })}
          </span>
        )}
      </div>
      {!node.status.online ? (
        <p className="text-[13px] text-muted-foreground">{t("energy.node.offline")}</p>
      ) : h ? (
        <>
          <div className="flex h-16 min-w-0">
            <Sparkline
              values={values}
              times={times}
              resource="io"
              axis
              points={96}
              format={(v) => formatWatts(v, lang)}
              label={t("energy.node.chart", {
                name: node.name,
                range: t(`energy.range.${range}`),
                value: now,
              })}
            />
          </div>
          {totals && (
            <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-[13px] tabular-nums">
              <dt className="text-muted-foreground">{t("energy.kwh")}</dt>
              <dd data-power-kwh>{formatKwh(totals.kwh, lang)}</dd>
              <dt className="text-muted-foreground">{t("energy.co2")}</dt>
              <dd>
                {totals.co2_g == null ? t("energy.noIntensity") : formatCo2(totals.co2_g, lang)}
              </dd>
              {totals.coverage < 0.99 && (
                <>
                  <dt className="text-muted-foreground">{t("energy.coverage")}</dt>
                  <dd>{Math.round(totals.coverage * 100)} %</dd>
                </>
              )}
            </dl>
          )}
        </>
      ) : (
        <p className="text-[13px] text-muted-foreground">
          {history.isError ? errorMessage(t, history.error) : t("common.loading")}
        </p>
      )}
    </Section>
  );
}
