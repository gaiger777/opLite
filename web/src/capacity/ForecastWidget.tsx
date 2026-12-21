import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import {
  type ForecastResponse,
  isUpgrading,
  type Trend,
  useForecast,
  useHaReadiness,
} from "@/capacity/api";
import { amountText, firstFullPool, fullText, poolName, statusTone } from "@/capacity/model";
import { haVerdict } from "@/capacity/haVerdict";
import { ReadinessChip } from "@/capacity/ReadinessChip";
import { InfoButton } from "@/components/InfoButton";
import { StatusChip } from "@/components/StatusChip";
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
          name={t("capacityPlan.widget.pool", { pool: poolName(pool) })}
          meterName={t("meter.used")}
          trend={pool.used}
          generatedAt={at}
        />
      )}
      {/* 예측이 재는 것은 켜져 있는 VM의 vCPU다 — 홈의 "할당"(있는 모든 VM)과 헷갈리지 않게 "실행 중"이라 부른다 */}
      <Row
        name={t("capacityPlan.widget.vcpusRunning")}
        meterName={t("capacityPlan.widget.running")}
        trend={c.vcpus_alloc}
        generatedAt={at}
      />
    </ul>
  );
}

/**
 * 홈 위젯 "용량 여유"(계획 81, 설계 §4): 클러스터 CPU·메모리·가장 먼저 차는 풀·vCPU 할당 네 줄 — 줄마다 지금 막대와 언제 가득
 * 차는지(80 % 구간). 홈 오른쪽 기둥의 좁은 카드다(하루 값 차트는 "용량 계획 →"). 머리에 노드 장애 대비 판정(쉬운 말 칩 —
 * "노드 1대가 멈춰도 버팀", 그 아래 까닭 한 줄 "남는 메모리 n GiB", ⓘ가 무엇을 재는지 말한다 — 누르면 용량 계획의 HA 대비 탭).
 * 섞인 판 클러스터(409)면 업그레이드 안내 한 줄이다.
 */
export function ForecastWidget() {
  const { t } = useTranslation();
  const forecast = useForecast();
  const readiness = useHaReadiness();
  const ready = readiness.data?.readiness;
  const verdict = haVerdict(t, readiness);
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
      {/* 상태 띠의 타일과 같은 읽기(`haVerdict`): HA 꺼짐·아직 모름·지킬 VM 없음이면 초록 "버팀"이 아니라 중립 칩이다 */}
      {verdict.kind !== "upgrading" && verdict.kind !== "loading" && verdict.kind !== "error" && (
        <div data-ha-readiness={verdict.kind} className="flex flex-col gap-1">
          <span className="flex items-center gap-1">
            <Link
              to="/capacity-planning?tab=ha"
              className="w-fit rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              {ready && (verdict.kind === "degraded" || verdict.kind === "insufficient") ? (
                // 나쁜 판정은 어느 노드·몇 개인지까지 말하는 칩
                <ReadinessChip readiness={ready} />
              ) : (
                <StatusChip tone={verdict.tone} data-level={verdict.kind}>
                  {verdict.kind === "ok" ? t("capacityPlan.ha.chip.ok") : verdict.value}
                </StatusChip>
              )}
              <span className="sr-only"> — {t("capacityPlan.widget.haLink")}</span>
            </Link>
            <InfoButton
              topic="home.ha"
              label={t("home.health.ha")}
              line={t("home.health.haHelpLine")}
            />
          </span>
          {/* 까닭 한 줄(좋은 판정: 남는 메모리, 판정 없음: 왜 없는지 — 나쁜 판정의 까닭은 칩이 말한다) */}
          {verdict.line && verdict.kind !== "degraded" && verdict.kind !== "insufficient" && (
            <p className="text-xs text-muted-foreground tabular-nums">{verdict.line}</p>
          )}
        </div>
      )}
      {body}
    </WidgetCard>
  );
}
