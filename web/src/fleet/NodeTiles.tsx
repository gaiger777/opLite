import { cn } from "cn";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import {
  type FleetNodeTile,
  TILE_STATES,
  type TileState,
  tileLoad,
  tileState,
} from "@/fleet/model";

/** 칸 색(상태 토큰만 — 글·읽어 주기가 늘 함께 있다) */
const TILE_CLASS: Record<TileState, string> = {
  ok: "bg-success",
  warn: "bg-warning",
  critical: "bg-danger",
  maint: "bg-info",
  down: "bg-muted-foreground/40",
};

function percent(value: number | undefined | null) {
  return value === undefined || value === null ? "—" : `${Math.round(value)} %`;
}

/** 칸 하나의 읽어 주기·풍선 글 */
function tileText(t: TFunction, tile: FleetNodeTile) {
  const parts = [
    tile.name,
    t(
      !tile.online
        ? "fleet.tile.offline"
        : tile.maintenance
          ? "fleet.tile.maintenance"
          : "fleet.tile.online",
    ),
  ];
  if (tile.alerts.critical > 0)
    parts.push(t("fleet.tile.critical", { count: tile.alerts.critical }));
  if (tile.alerts.warning > 0) parts.push(t("fleet.tile.warning", { count: tile.alerts.warning }));
  parts.push(
    tileLoad(tile) === null
      ? t("fleet.tile.noLoad")
      : t("fleet.tile.load", {
          cpu: percent(tile.cpu_pct),
          mem: percent(
            tile.mem_used_mib !== undefined && tile.mem_total_mib > 0
              ? (tile.mem_used_mib / tile.mem_total_mib) * 100
              : null,
          ),
        }),
  );
  parts.push(t("fleet.tile.vms", { count: tile.vms_running }));
  return parts.join(" · ");
}

/**
 * 노드 건강 칸(설계 §7.2): 노드 하나 = 작은 칸, 색 = 상태·부하. 2D 격자(계획 70의 2D 방법 — 그림 라이브러리 없음)이고 칸을
 * 누르면 그 노드 화면(원격이면 들어가기 화면)으로 간다.
 */
export function NodeTiles({
  tiles,
  href,
  label,
}: {
  tiles: readonly FleetNodeTile[];
  href: (tile: FleetNodeTile) => string;
  label: string;
}) {
  const { t } = useTranslation();
  return (
    <ul aria-label={label} className="flex flex-wrap gap-1">
      {tiles.map((tile) => {
        const state = tileState(tile);
        const text = tileText(t, tile);
        return (
          <li key={tile.id}>
            <Link
              to={href(tile)}
              aria-label={text}
              title={text}
              data-state={state}
              className={cn(
                "block size-5 rounded-sm ring-offset-background hover:ring-2 hover:ring-ring focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none",
                TILE_CLASS[state],
              )}
            />
          </li>
        );
      })}
    </ul>
  );
}

/** 칸 색의 뜻 */
export function TileLegend() {
  const { t } = useTranslation();
  return (
    <ul
      aria-label={t("fleet.tiles")}
      className="flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-muted-foreground"
    >
      {TILE_STATES.map((state) => (
        <li key={state} className="flex items-center gap-1.5">
          <span aria-hidden className={cn("size-3 rounded-sm", TILE_CLASS[state])} />
          {t(`fleet.legend.${state}`)}
        </li>
      ))}
    </ul>
  );
}
