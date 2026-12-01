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
import { Sparkline, type Resource } from "@/dashboard/Sparkline";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { errorMessage } from "@/i18n/errors";

const TONE_TEXT = {
  success: "text-muted-foreground",
  neutral: "text-muted-foreground",
  warning: "text-warning-fg",
  danger: "text-danger-fg",
} as const;

/** 위젯의 한 줄: 자원 이름·지금 막대·언제 가득·창의 하루 값 스파크라인 */
function Row({
  name,
  meterName,
  trend,
  resource,
  generatedAt,
}: {
  name: string;
  meterName: string;
  trend: Trend;
  resource: Resource;
  generatedAt: number;
}) {
  const { t, i18n } = useTranslation();
  const text = fullText(t, trend, generatedAt, i18n.language);
  const values = trend.daily.map((d) => d.value ?? null);
  return (
    <li className="grid grid-cols-[minmax(0,1fr)_5.5rem] items-center gap-x-3 gap-y-1 sm:grid-cols-[minmax(0,1fr)_7rem]">
      <div className="min-w-0">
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
      </div>
      {/* 하루 값이 둘 미만이면 선이 아니라 점 하나라 경고처럼 보인다 — 빈 칸에 "기록 모으는 중" */}
      {values.filter((v) => v !== null).length < 2 ? (
        <p className="flex h-6 items-center justify-center rounded-[3px] bg-muted/60 text-[11px] text-muted-foreground">
          {t("capacityPlan.widget.sparkEmpty")}
        </p>
      ) : (
        <Sparkline
          values={values}
          resource={resource}
          max={trend.capacity}
          label={t("capacityPlan.widget.spark", { name, days: trend.daily.length })}
        />
      )}
      <p
        data-status={trend.status}
        className={`col-span-2 text-xs ${TONE_TEXT[statusTone(trend, generatedAt)]}`}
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
    <ul className="flex flex-col gap-4">
      <Row
        name={t("capacityPlan.res.cpu")}
        meterName={t("meter.used")}
        trend={c.cpu}
        resource="cpu"
        generatedAt={at}
      />
      <Row
        name={t("capacityPlan.res.memory")}
        meterName={t("meter.used")}
        trend={c.memory}
        resource="mem"
        generatedAt={at}
      />
      {pool && (
        <Row
          name={t("capacityPlan.widget.pool", { pool: pool.pool })}
          meterName={t("meter.used")}
          trend={pool.used}
          resource="io"
          generatedAt={at}
        />
      )}
      <Row
        name={t("capacityPlan.res.vcpus_alloc")}
        meterName={t("capacityPlan.allocated")}
        trend={c.vcpus_alloc}
        resource="cpu"
        generatedAt={at}
      />
    </ul>
  );
}

/**
 * 홈 위젯 "용량 여유"(계획 81, 설계 §4): 클러스터 CPU·메모리·가장 먼저 차는 풀·vCPU 할당 네 줄 — 줄마다 지금 막대와 언제 가득
 * 차는지(80 % 구간), 창(28일)의 하루 값 스파크라인. 머리에 N+1 판정 칩(누르면 용량 계획의 HA 대비 탭). 섞인 판 클러스터(409)면
 * 업그레이드 안내 한 줄이다.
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
