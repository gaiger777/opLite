import { useTranslation } from "react-i18next";

import { useClusterHistory } from "@/charts/metrics";
import { useTimeRange } from "@/charts/useTimeRange";
import { UsageMeter } from "@/components/UsageMeter";
import { WidgetCard } from "@/dashboard/WidgetCard";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";

/** 풀 사용률 막대(Raft의 지금 값) */
export function PoolUsageWidget() {
  const { t } = useTranslation();
  const [range] = useTimeRange();
  const history = useClusterHistory(range);
  const pools = history.data?.pools ?? [];
  let body: React.ReactNode;
  if (!history.data) {
    body = (
      <p className="text-sm text-muted-foreground">
        {history.isError ? errorMessage(t, history.error) : t("common.loading")}
      </p>
    );
  } else if (pools.length === 0) {
    body = <p className="text-sm text-muted-foreground">{t("metrics.noPools")}</p>;
  } else {
    body = (
      <ul className="flex flex-col gap-4">
        {pools.map((pool) => (
          <li key={pool.pool}>
            <UsageMeter
              label={pool.name}
              rows={[
                {
                  name: t("meter.used"),
                  value: pool.used_bytes,
                  total: pool.total_bytes,
                  text: `${formatBytes(pool.used_bytes)} / ${formatBytes(pool.total_bytes)}`,
                },
              ]}
            />
          </li>
        ))}
      </ul>
    );
  }
  return <WidgetCard title={t("metrics.poolUsage")}>{body}</WidgetCard>;
}
