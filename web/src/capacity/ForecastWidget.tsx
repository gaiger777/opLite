import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import {
  type ForecastResponse,
  isUpgrading,
  type Trend,
  useForecast,
  useHaReadiness,
} from "@/capacity/api";
import { amountText, firstFullPool, fullText, statusTone } from "@/capacity/model";
import { ReadinessChip } from "@/capacity/ReadinessChip";
import { UsageMeter } from "@/components/UsageMeter";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { errorMessage } from "@/i18n/errors";

const TONE_TEXT = {
  success: "text-muted-foreground",
  neutral: "text-muted-foreground",
  warning: "text-warning-fg",
  danger: "text-danger-fg",
} as const;

/** 위젯의 한 줄: 자원 이름·지금 막대·지금 양·언제 가득(하루 값 차트는 용량 계획 화면에 — 오른쪽 기둥은 좁다) */
function Row({
  name,
  meterName,
  trend,
  generatedAt,
}: {
  name: string;
  meterName: string;
  trend: Trend;
  generatedAt: number;
}) {
  const { t, i18n } = useTranslation();
  const text = fullText(t, trend, generatedAt, i18n.language);
  return (
    <li className="flex min-w-0 flex-col gap-1">
      {/* 줄 이름이 자원 이름이고, 그 아래 한 줄이 지금 양(이름표 "사용"·"할당"이 겹쳐 보이지 않게) */}
      <UsageMeter
        size="sm"
        hideLabel
        label={t("capacityPlan.widget.now")}
        rows={[
          {
            name,
            value: trend.current ?? 0,
            total: trend.current == null ? 0 : trend.capacity,
          },
        ]}
        note={`${meterName} ${amountText(trend)}`}
      />
      <p
        data-status={trend.status}
        className={`text-xs ${TONE_TEXT[statusTone(trend, generatedAt)]}`}
      >
        {text}
        {trend.status === "low_confidence" && ` · ${t("capacityPlan.status.low_confidence")}`}
      </p>
    </li>
  );
}

function Rows({ forecast }: { forecast: ForecastResponse }) {
  const { t } = useTranslation();
  const c = forecast.cluster;
  const pool = firstFullPool(forecast.pools);
  const at = forecast.generated_at;
  return (
    <ul className="flex flex-col gap-3.5">
      <Row
        name={t("capacityPlan.res.cpu")}
        meterName={t("meter.used")}
        trend={c.cpu}
        generatedAt={at}
      />
      <Row
        name={t("capacityPlan.res.memory")}
        meterName={t("meter.used")}
        trend={c.memory}
        generatedAt={at}
      />
      {pool && (
        <Row
          name={t("capacityPlan.widget.pool", { pool: pool.pool })}
          meterName={t("meter.used")}
          trend={pool.used}
          generatedAt={at}
        />
      )}
      <Row
        name={t("capacityPlan.res.vcpus_alloc")}
        meterName={t("capacityPlan.allocated")}
        trend={c.vcpus_alloc}
        generatedAt={at}
      />
    </ul>
  );
}

/**
 * 홈 위젯 "용량 여유"(계획 81, 설계 §4): 클러스터 CPU·메모리·가장 먼저 차는 풀·vCPU 할당 네 줄 — 줄마다 지금 막대와 언제 가득
 * 차는지(80 % 구간). 홈 오른쪽 기둥의 좁은 카드다(하루 값 차트는 "용량 계획 →"). 머리에 N+1 판정 칩(누르면 용량 계획의 HA
 * 대비 탭). 섞인 판 클러스터(409)면 업그레이드 안내 한 줄이다.
 */
export function ForecastWidget() {
  const { t } = useTranslation();
  const forecast = useForecast();
  const readiness = useHaReadiness();
  const ready = readiness.data?.readiness;
  let body: React.ReactNode;
  if (isUpgrading(forecast.error)) {
    body = <p className="text-sm text-muted-foreground">{t("capacityPlan.upgrading")}</p>;
  } else if (!forecast.data) {
    body = (
      <p className="text-sm text-muted-foreground">
        {forecast.isError ? errorMessage(t, forecast.error) : t("common.loading")}
      </p>
    );
  } else {
    body = <Rows forecast={forecast.data} />;
  }
  return (
    <WidgetCard
      title={t("home.widget.capacity")}
      action={
        <Link to="/capacity-planning" className="text-sm underline-offset-4 hover:underline">
          {t("capacityPlan.widget.open")}
        </Link>
      }
    >
      {ready && (
        <Link
          to="/capacity-planning?tab=ha"
          className="w-fit rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <ReadinessChip readiness={ready} />
          <span className="sr-only"> — {t("capacityPlan.widget.haLink")}</span>
        </Link>
      )}
      {body}
    </WidgetCard>
  );
}
