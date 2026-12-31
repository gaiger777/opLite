// 지도의 범례(계획 70 §7): 타일 상태 색, 블록 윗면의 부하 문턱(70·90% — 부하 레이어를 끄면 메모리 할당률), 모양(빗금·줄무늬·테두리)과 켠 레이어의 색.
// 색만으로 알리지 않는다 — 모양마다 글이 붙는다.
import type { CSSProperties } from "react";
import { useTranslation } from "react-i18next";

import {
  HEAT_COLOR,
  NEUTRAL,
  POOL_COLOR,
  PORT_COLOR,
  RAIL_COLORS,
  TILE_COLOR,
  TILE_STROKE,
  UPLINK_COLOR,
} from "@/clusterMap/colors";
import type { MapLayer } from "@/clusterMap/paths";

const hatch = (base: string, line: string): CSSProperties => ({
  background: `repeating-linear-gradient(45deg, ${line} 0 2px, ${base} 2px 6px)`,
});

/**
 * `ports`: 물리 관계를 읽어 네트워크 층이 포트 줄·레일을 그린다(계획 75). 지도 밑 "범례" 단추로 펼칠 때 늦게 받는다(계획 77-8).
 */
export function Legend({
  layers,
  ports = false,
  rails = [],
}: {
  layers: readonly MapLayer[];
  ports?: boolean;
  /** 레일 이름 글(모델 차례 — 색 번호와 같은 차례, 계획 134) */
  rails?: readonly string[];
}) {
  const { t } = useTranslation();
  const k = (key: string, values?: Record<string, unknown>) =>
    t(`clusterMap.legend.${key}`, values);
  const rows: [CSSProperties, string][] = [
    [{ background: TILE_COLOR.running }, t("vms.phase.running")],
    [{ background: TILE_COLOR.stopped }, t("vms.phase.stopped")],
    [{ background: TILE_COLOR.busy }, k("busy")],
    [{ background: TILE_COLOR.failed }, `${t("vms.phase.failed")} (×)`],
    [{ background: TILE_COLOR.migrating, borderColor: "var(--info)" }, t("vms.phase.migrating")],
    [{ borderColor: "var(--info)", borderStyle: "dashed" }, k("ghost")],
    [
      { background: TILE_COLOR.copy, borderColor: TILE_STROKE.copy, borderStyle: "dashed" },
      k("copy"),
    ],
    [{ background: TILE_COLOR.fold }, k("fold")],
    [
      {
        background: `linear-gradient(90deg, ${TILE_COLOR.running} 0 60%, ${TILE_COLOR.failed} 60%)`,
      },
      k("aggregate"),
    ],
  ];
  if (layers.includes("load")) {
    rows.push(
      [{ background: HEAT_COLOR.cool }, k("cool")],
      [{ background: HEAT_COLOR.warm }, k("warm")],
      [{ background: HEAT_COLOR.hot }, k("hot")],
      [hatch(NEUTRAL, "var(--muted-foreground)"), k("unknown")],
    );
  } else {
    rows.push([
      { background: `linear-gradient(90deg, ${HEAT_COLOR.cool} 0 50%, ${HEAT_COLOR.warm} 50%)` },
      k("alloc"),
    ]);
  }
  // 장애 꼬리표(알약)는 레이어와 상관없이 늘 단다
  const pill = (tone: string): CSSProperties => ({
    background: `var(--${tone}-soft)`,
    borderColor: `var(--${tone})`,
    borderRadius: 999,
  });
  rows.push(
    [pill("warning"), k("tagHardware")],
    [pill("danger"), k("tagFence")],
    [pill("danger"), k("tagPool")],
    [hatch("var(--warning)", "var(--foreground)"), t("dashboard.maintenance")],
    [
      { background: NEUTRAL, borderColor: "var(--danger)", borderWidth: 2 },
      t("dashboard.nodeOffline"),
    ],
  );
  // 실시간 작업의 옮기기 화살표(HA 복구·검사 대응·최적 배치 — 계획 133)는 레이어와 상관없이 그린다
  rows.push(
    [{ background: "var(--warning)" }, k("opRunning")],
    [{ background: "var(--success)" }, k("opDone")],
    [{ background: "var(--danger)" }, k("opFailed")],
  );
  if (layers.includes("storage")) {
    rows.push(
      [{ background: POOL_COLOR.cool }, k("pool")],
      [hatch("var(--danger-soft)", "var(--danger)"), k("poolBad")],
    );
  }
  if (layers.includes("network")) {
    rows.push(
      [{ background: UPLINK_COLOR.up }, k("uplinkUp")],
      [{ background: UPLINK_COLOR.degraded }, k("uplinkDegraded")],
      [{ background: UPLINK_COLOR.down }, k("uplinkDown")],
    );
    if (ports) {
      rows.push(
        [{ background: PORT_COLOR.up }, k("portUp")],
        [hatch("var(--danger-soft)", PORT_COLOR.degraded), k("portDegraded")],
        [{ background: PORT_COLOR.down }, k("portDown")],
        [{ borderColor: PORT_COLOR.up, borderWidth: 2 }, k("bond")],
        ...rails.map((name, i): [CSSProperties, string] => [
          { background: RAIL_COLORS[i % RAIL_COLORS.length] },
          k("railOf", { name }),
        ]),
        [{ background: "var(--muted-foreground)", borderRadius: 999 }, k("joint")],
        [{ borderColor: PORT_COLOR.down, borderWidth: 2 }, k("wireDown")],
        [
          { borderColor: "var(--muted-foreground)", borderStyle: "dotted", borderWidth: 2 },
          k("wireUnknown"),
        ],
        [{ background: "var(--danger)", borderRadius: 0 }, k("fault")],
      );
    }
  }
  if (layers.includes("ha")) {
    rows.push(
      [{ borderColor: "var(--muted-foreground)", borderStyle: "dashed" }, k("noFencing")],
      [{ borderColor: "var(--brand)", borderWidth: 2 }, k("haVm")],
    );
  }
  if (layers.includes("recommendations")) {
    rows.push([
      { borderColor: "var(--muted-foreground)", borderStyle: "dotted" },
      k("recommendation"),
    ]);
  }
  return (
    <ul aria-label={t("clusterMap.legendLabel")} className="flex flex-wrap gap-x-4 gap-y-1 text-xs">
      {rows.map(([style, label]) => (
        <li key={label} className="flex items-center gap-1.5">
          <span aria-hidden className="size-3 rounded-sm border" style={style} />
          {label}
        </li>
      ))}
    </ul>
  );
}
