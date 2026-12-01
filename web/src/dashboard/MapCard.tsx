// 인프라 맵 축소판(계획 80-5, 설계 §3 오른쪽 기둥): 노드마다 블록 하나(상태 색 + 높이 = 도는 VM 수)를 비스듬히 본 2.5D 그림(CSS
// 변환만 — 2.5D 맵 조각을 읽지 않는다)과 "열기"(`/cluster/map`). 큰 맵은 노드별 현황의 "맵" 보기와 그 화면이다.
import { cn } from "cn";
import { Layers } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { usage } from "@/dashboard/CapacityWidget";
import { WidgetCard } from "@/dashboard/WidgetCard";

/** 축소판에 그리는 노드 수(더 많으면 앞에서 자르고 "+n") */
const SHOWN = 24;

export function MapCard() {
  const { t } = useTranslation();
  const nodes = useList("node");
  const vms = useList("vm");
  const all = (nodes.data ?? []).filter((n) => !n.spec.witness);
  const shown = all.slice(0, SHOWN);
  const counts = shown.map((n) => usage(n, vms.data ?? []).vms);
  const most = Math.max(1, ...counts);
  const cols = Math.max(2, Math.ceil(Math.sqrt(shown.length)));
  return (
    <WidgetCard
      title={t("home.widget.map")}
      action={
        <Link
          to="/cluster/map"
          className="inline-flex items-center gap-1 text-sm underline-offset-4 hover:underline"
        >
          <Layers aria-hidden className="size-3.5" />
          {t("home.open")}
        </Link>
      }
    >
      <div
        role="img"
        aria-label={t("home.mapThumb", { nodes: all.length, vms: vms.data?.length ?? 0 })}
        className="flex h-32 items-center justify-center overflow-hidden rounded-md bg-muted/50"
      >
        <div
          className="grid gap-2 [transform:rotateX(55deg)_rotateZ(-45deg)]"
          style={{ gridTemplateColumns: `repeat(${cols}, 1.75rem)` }}
        >
          {shown.map((n, i) => {
            const tone = !n.status.online
              ? "bg-danger"
              : n.spec.maintenance
                ? "bg-warning"
                : "bg-chart-cpu";
            return (
              <span
                key={n.id}
                className={cn("size-7 rounded-[3px] opacity-85", tone)}
                style={{
                  boxShadow: `${2 + Math.round((counts[i]! / most) * 6)}px ${2 + Math.round((counts[i]! / most) * 6)}px 0 var(--alloc)`,
                }}
              />
            );
          })}
        </div>
      </div>
      <p className="text-xs text-muted-foreground">
        {t("home.mapThumbHint")}
        {all.length > SHOWN && ` · +${all.length - SHOWN}`}
      </p>
    </WidgetCard>
  );
}
