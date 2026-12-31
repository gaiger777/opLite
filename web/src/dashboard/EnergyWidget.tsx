import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { InfoButton } from "@/components/InfoButton";
import { StatusChip } from "@/components/StatusChip";
import { Sparkline } from "@/dashboard/Sparkline";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { useDpm, useEnergy, useEnergyHistory } from "@/energy/api";
import {
  clusterHas,
  DPM_FEATURE,
  type EnergyTotals,
  formatCo2,
  formatKwh,
  formatWatts,
} from "@/energy/model";
import { useList } from "@/api/live";
import { errorMessage } from "@/i18n/errors";
import { stateHint } from "@/stateHints/stateHint";

/** 기간 한 줄: kWh · 탄소(강도 설정이 없으면 관리자에게 "강도 설정" 고리, 다른 역할에는 왜 없는지) */
function Period({ name, totals, lang }: { name: string; totals: EnergyTotals; lang: string }) {
  const { t } = useTranslation();
  const admin = usePermissions().has("cluster.admin");
  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <dt className="text-xs text-muted-foreground">{name}</dt>
      <dd className="flex flex-col text-[13px] tabular-nums">
        <span className="font-medium">{formatKwh(totals.kwh, lang)}</span>
        {totals.co2_g == null ? (
          admin ? (
            <Link
              to="/settings#card-energy-carbon"
              className="text-xs underline underline-offset-2"
            >
              {t("energy.widget.setIntensity")}
            </Link>
          ) : (
            <span className="text-xs text-muted-foreground">{t("energy.widget.noIntensity")}</span>
          )
        ) : (
          <span className="text-xs text-muted-foreground">{formatCo2(totals.co2_g, lang)}</span>
        )}
      </dd>
    </div>
  );
}

/**
 * 홈 위젯 "에너지"(계획 93-7, 설계 §14): 지금 클러스터 W(원천이 추정인 노드가 섞이면 "일부 추정"), 오늘·이번 달 kWh·탄소,
 * DPM 한 줄("노드 2대 대기 · 이번 달 아낀 약 42 kWh" / "DPM 꺼짐"), 24시간 작은 선. 전력 원천이 있는 노드가 있을 때만 홈에
 * 나온다(`DashboardPage`). 오른쪽 기둥의 좁은 카드다.
 */
export function EnergyWidget() {
  const { t, i18n } = useTranslation();
  const lang = i18n.language;
  const nodes = useList("node");
  const energy = useEnergy();
  const history = useEnergyHistory("day", undefined);
  const dpm = useDpm(clusterHas(nodes.data, DPM_FEATURE));
  const e = energy.data;
  let body: React.ReactNode;
  if (!e) {
    body = (
      <p className="text-sm text-muted-foreground">
        {energy.isError ? errorMessage(t, energy.error) : t("common.loading")}
      </p>
    );
  } else {
    const mixed = e.nodes.some((n) => n.estimated && n.power_w != null);
    const now = e.power_w == null ? "—" : formatWatts(e.power_w, lang);
    const h = history.data;
    const values = h?.power_w ?? [];
    const times = values.map((_, i) => (h?.start ?? 0) + i * (h?.step_ms ?? 0));
    const mode = dpm.data?.settings.mode ?? "off";
    const standby = dpm.data?.standby ?? e.standby_nodes;
    const savedKwh = (dpm.data?.saved_wh ?? 0) / 1000;
    body = (
      <>
        <div className="flex flex-wrap items-baseline gap-2">
          <span data-energy-now className="text-[22px] leading-7 font-[650] tabular-nums">
            {now}
          </span>
          {mixed && (
            <StatusChip tone="warning" hint={stateHint("energy.estimated")}>
              {t("energy.widget.partlyEstimated")}
            </StatusChip>
          )}
          {e.pue > 1 && (
            <span className="text-xs text-muted-foreground">
              {t("energy.widget.pue", { pue: e.pue })}
            </span>
          )}
        </div>
        {values.length > 0 && (
          <Sparkline
            values={values}
            times={times}
            resource="io"
            className="h-8 w-full"
            format={(v) => formatWatts(v, lang)}
            label={t("energy.widget.spark", { value: now })}
          />
        )}
        <dl className="grid grid-cols-2 gap-3">
          <Period name={t("energy.today")} totals={e.today} lang={lang} />
          <Period name={t("energy.month")} totals={e.month} lang={lang} />
        </dl>
        <p data-dpm-line className="text-xs text-muted-foreground">
          {standby > 0
            ? t("energy.widget.standby", { count: standby, kwh: formatKwh(savedKwh, lang) })
            : !dpm.data
              ? null
              : mode === "off"
                ? t("energy.widget.dpmOff")
                : t("energy.widget.dpmOn", { mode: t(`energy.mode.${mode}`) })}
        </p>
        {(e.unsupported.length > 0 || e.unreachable.length > 0) && (
          <p className="text-xs text-muted-foreground">
            {t("energy.widget.missing", {
              nodes: [...e.unsupported, ...e.unreachable].join(", "),
            })}
          </p>
        )}
      </>
    );
  }
  return (
    <WidgetCard
      title={t("home.widget.energy")}
      action={
        <span className="flex items-center gap-1">
          <InfoButton
            topic="energy.widget"
            label={t("home.widget.energy")}
            line={t("energy.widget.help")}
          />
          {clusterHas(nodes.data, DPM_FEATURE) && (
            <Link
              to="/capacity-planning?tab=power"
              className="text-sm underline-offset-4 hover:underline"
            >
              {t("energy.widget.open")}
            </Link>
          )}
        </span>
      }
    >
      {body}
    </WidgetCard>
  );
}
