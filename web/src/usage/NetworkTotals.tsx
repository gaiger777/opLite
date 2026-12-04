import { useTranslation } from "react-i18next";

import { formatBytes } from "@/lib/format";
import type { UsageVmDetail } from "@/usage/api";
import { formatCompact, formatMinute } from "@/usage/format";

/**
 * VM 지표 보기의 네트워크 차트 머리 한 줄(설계 §10.5): "이 기간 받음 12.4 M 패킷 · 3.2 GiB / 보냄 …". 값은 사용량 장부의 합계이고
 * 사용 카운터는 정시 칸이라 실제 창을 풍선에 적는다. 계량이 없거나 시작 전이면 부르는 쪽이 그리지 않는다.
 */
export function NetworkTotals({ data }: { data: UsageVmDetail }) {
  const { t, i18n } = useTranslation();
  const a = data.totals;
  return (
    <p
      data-slot="network-period-totals"
      className="text-xs text-muted-foreground tabular-nums"
      title={t("metrics.periodWindow", {
        from: formatMinute(data.window.from_ms),
        until: formatMinute(data.window.until_ms),
      })}
    >
      {t("metrics.periodTotals", {
        rxPackets: formatCompact(a.net_rx_packets, i18n.language),
        rxBytes: formatBytes(a.net_rx_bytes),
        txPackets: formatCompact(a.net_tx_packets, i18n.language),
        txBytes: formatBytes(a.net_tx_bytes),
      })}
    </p>
  );
}
