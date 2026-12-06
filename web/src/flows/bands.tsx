import { Eye } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { type FlowsResponse, responseBadges, type watchSummary } from "@/flows/model";

/** 관측 띠: "관측 중 3 — 가장 먼저 끝나는 것 7일 남음", 상한으로 놓친 기록이 있으면 경고 */
export function WatchBand({
  summary,
  loading,
  onWatch,
}: {
  summary: ReturnType<typeof watchSummary>;
  loading: boolean;
  onWatch?: () => void;
}) {
  const { t } = useTranslation();
  if (loading) {
    return null;
  }
  const { active, soonest, daysLeft, sampled } = summary;
  return (
    <div
      role="status"
      className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-md bg-muted/70 px-3 py-2 text-[13px] text-muted-foreground"
    >
      <Eye aria-hidden className="size-4 shrink-0" />
      <span className="min-w-0 flex-1">
        {active.length === 0
          ? t("flows.band.none")
          : t("flows.band.active", {
              count: active.length,
              name: soonest?.name ?? "",
              days: daysLeft,
            })}
        {sampled && <span className="ml-2 text-warning-fg">{t("flows.band.sampled")}</span>}
      </span>
      {active.length === 0 && onWatch && (
        <Button variant="link" size="sm" className="h-auto p-0" onClick={onWatch}>
          {t("flows.watch.open")}
        </Button>
      )}
    </div>
  );
}

/** 답의 배지: 잘림·답 없는 노드·지워진 앞 기간·놓친 기록·접힌 상대 */
export function Badges({ res }: { res: FlowsResponse }) {
  const { t } = useTranslation();
  const badges = responseBadges(res);
  if (badges.length === 0) {
    return null;
  }
  return (
    <ul className="flex flex-col gap-1 text-[13px] text-warning-fg">
      {badges.map((b) => (
        <li key={b}>
          {t(`flows.badge.${b}`, {
            nodes: res.incomplete_nodes.join(", "),
            count: res.rows.length,
            time: res.truncated_before_ms ? new Date(res.truncated_before_ms).toLocaleString() : "",
          })}
        </li>
      ))}
    </ul>
  );
}
