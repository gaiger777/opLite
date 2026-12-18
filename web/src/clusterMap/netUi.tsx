// 네트워크 층(계획 75 §4.2)의 늦게 받는 조각: 바닥 높이의 합친 경로(레일 띠·선·본딩 테두리·포트 면·빗금·×·장애 표시)와
// 글(레일 이름·"+n"), 포트·레일 카드(지도 화면 서랍의 몸통도). 네트워크 레이어를 켤 때만 받는다(지도 조각을 가볍게). 지도
// 조각의 모듈(`layout`·`paths`·`colors`·`MapScene`)을 실행 때 읽지 않는다 — `netPaths.ts` 머리 설명.
import { memo, type ReactNode, useMemo } from "react";
import { useTranslation } from "react-i18next";

import { iso, type Point, round, shade } from "@/components/iso/iso";
import { StatusChip } from "@/components/StatusChip";
import type { MapScene, PortItem, RailItem } from "@/clusterMap/layout";
import type { Lod } from "@/clusterMap/lod";
import type { MapNode } from "@/clusterMap/model";
import {
  litPieces,
  NET_COLOR as PORT_COLOR,
  NET_RAILS as RAIL_COLORS,
  type NetPiece,
  netPaths,
} from "@/clusterMap/netPaths";
import type { MapRail, RailTone } from "@/clusterMap/network";
import { ForgetPort } from "@/physical/ForgetPort";

/** 오른쪽 면 그늘(`paths.ts`의 `SHADE_OPACITY`와 같은 값) */
const SHADE_OPACITY = 0.28;

/** 글 하나(`MapScene`의 `Text`와 같은 꼴 — 바탕색 테두리) */
function Text({
  at,
  text,
  size,
  muted = false,
  end = false,
}: {
  at: Point;
  text: string;
  size: number;
  muted?: boolean;
  /** 끝을 `at`에 맞춤(레일 이름 — 판 왼쪽 밖으로) */
  end?: boolean;
}) {
  return (
    <text
      x={round(at.x)}
      y={round(at.y)}
      textAnchor={end ? "end" : "start"}
      fontSize={size}
      style={{ fill: muted ? "var(--muted-foreground)" : "var(--foreground)" }}
      stroke="var(--background)"
      strokeWidth={3}
      paintOrder="stroke"
      strokeLinejoin="round"
    >
      {text}
    </text>
  );
}

/** 상태별 토막 점선(저하는 점선, 모름은 잔 점선 — 색만으로 알리지 않음) */
const DASH = { up: undefined, down: undefined, degraded: "4 3", unknown: "1 3" } as const;

/** 네트워크 층 경로 하나(계획 75·134 — 레일 띠·선·본딩 테두리·포트 면·줄무늬·빗금·×·장애 표시). `bold`는 밝힌 선. */
const NetShape = memo(function NetShape({
  piece,
  defs,
  bold = false,
}: {
  piece: NetPiece;
  defs: string;
  bold?: boolean;
}) {
  const rail = RAIL_COLORS[piece.color ?? 0]!;
  const color = piece.tone ? PORT_COLOR[piece.tone] : rail;
  const width = bold ? 2.6 : 1.6;
  switch (piece.kind) {
    case "rail":
      return <path d={piece.d} style={{ fill: rail }} aria-hidden />;
    case "casing":
      return (
        <path
          d={piece.d}
          fill="none"
          style={{ stroke: "var(--background)" }}
          strokeWidth={width + 2.4}
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden
        />
      );
    case "bus":
    case "stub":
      return (
        <path
          d={piece.d}
          fill="none"
          style={{ stroke: rail }}
          strokeWidth={width}
          strokeDasharray={piece.kind === "stub" && piece.tone ? DASH[piece.tone] : undefined}
          strokeLinejoin="round"
          aria-hidden
        />
      );
    case "joint":
      return (
        <path
          d={piece.d}
          style={{ fill: rail, stroke: "var(--background)" }}
          strokeWidth={0.8}
          aria-hidden
        />
      );
    case "ring":
      return (
        <path
          d={piece.d}
          fill="none"
          style={{ stroke: "var(--foreground)" }}
          strokeWidth={1.6}
          strokeLinejoin="round"
          aria-hidden
        />
      );
    case "wireCross":
    case "cross":
      return (
        <path
          d={piece.d}
          fill="none"
          style={{ stroke: piece.kind === "cross" ? "var(--background)" : color }}
          strokeWidth={1.6}
          strokeLinecap="round"
          aria-hidden
        />
      );
    case "bond":
      return (
        <path
          d={piece.d}
          fill="none"
          style={{ stroke: color }}
          strokeWidth={1.4}
          strokeDasharray={piece.tone === "degraded" ? "3 2" : undefined}
          aria-hidden
        />
      );
    case "side":
      return <path d={piece.d} style={{ fill: shade(color, "left") }} aria-hidden />;
    case "shade":
      return <path d={piece.d} fill="black" fillOpacity={SHADE_OPACITY} aria-hidden />;
    case "top":
      return <path d={piece.d} style={{ fill: shade(color, "top") }} aria-hidden />;
    case "stripe":
      return <path d={piece.d} style={{ fill: rail }} aria-hidden />;
    case "hatch":
      return <path d={piece.d} fill={`url(#${defs}-bad)`} aria-hidden />;
    case "fault":
      return (
        <path
          d={piece.d}
          style={{ fill: "var(--danger)", stroke: "var(--background)" }}
          strokeWidth={1}
          aria-hidden
        />
      );
  }
});

/**
 * 네트워크 층 그림(원소 수는 아무것도 밝히지 않았을 때 `netElements`와 같다): 경로 조각마다 하나, 레일마다 이름 글, 판마다
 * "+n 레일", 포트 줄을 그린 노드마다 "+n". `part`가 `"shape"`면 경로만(바닥 높이 — 바닥 조각 묶음과 밝힌 선 묶음), `"label"`이면
 * 글만(지도의 글 층 — 노드 블록이 레일 이름을 가리지 않게). 밝힌 것(`lit` — 레일·포트·노드)이 선을 가지면 나머지 바닥 조각을
 * 흐리게 하고 그 선과 포트 둘레를 굵게 그린다(바닥 조각은 장면·단계가 바뀔 때만 다시 그린다).
 */
export const NetLayer = memo(function NetLayer({
  scene,
  lod,
  defs,
  railName: name,
  part,
  lit = null,
}: {
  scene: MapScene;
  lod: Lod;
  defs: string;
  railName?(rail: RailItem): string;
  part: "shape" | "label";
  /** 밝힌 것(가리킴·초점·고름)의 열쇠 */
  lit?: string | null;
}) {
  const { t } = useTranslation();
  const pieces = useMemo(() => (part === "shape" ? netPaths(scene, lod) : []), [scene, lod, part]);
  const lits = useMemo(
    () => (part === "shape" ? litPieces(scene, lit, lod) : []),
    [scene, lit, lod, part],
  );
  if (part === "shape") {
    return pieces.length === 0 ? null : (
      <>
        <g opacity={lits.length > 0 ? 0.35 : undefined}>
          {pieces.map((p) => (
            <NetShape key={p.key} piece={p} defs={defs} />
          ))}
        </g>
        <g>
          {lits.map((p) => (
            <NetShape key={p.key} piece={p} defs={defs} bold />
          ))}
        </g>
      </>
    );
  }
  // 레일 이름은 레일 왼쪽 끝 바깥(판 왼쪽 밖 — 선·포트와 겹치지 않음), 끝을 맞춰 왼쪽으로
  const railAt = (b: RailItem["box"], dy = 0) => {
    const a = iso(b.x - 6, b.y + b.d / 2 + dy, b.z);
    return { x: a.x, y: a.y + 3.5 };
  };
  return (
    <>
      {[...scene.rails.values()].map((r) => {
        const text = name ? name(r) : r.carrier;
        return <Text key={r.key} at={railAt(r.box)} text={text} size={10} end />;
      })}
      {scene.slabs
        .filter((s) => s.railMore > 0)
        .map((s) => (
          <Text
            key={`more:${s.key}`}
            at={railAt(s.rails[s.rails.length - 1]!.box, 24)}
            text={t("clusterMap.net.moreRails", { count: s.railMore })}
            size={10}
            muted
            end
          />
        ))}
      {scene.nodes
        .filter((n) => lod !== "summary" && (n.net?.ports.length ?? 0) > 0 && n.net!.more > 0)
        .map((n) => {
          const last = n.net!.ports[n.net!.ports.length - 1]!.box;
          const a = iso(last.x + last.w + 4, last.y + last.d, last.z);
          return (
            <Text
              key={`pmore:${n.key}`}
              at={{ x: a.x + 2, y: a.y + 4 }}
              text={`+${n.net!.more}`}
              size={9}
              muted
            />
          );
        })}
    </>
  );
});

const LINK_CHIP = {
  up: "success",
  degraded: "warning",
  down: "danger",
  absent: "neutral",
  unknown: "neutral",
} as const;

/**
 * 포트(계획 75): 이름·상태·속도·MTU·LLDP 이웃(없으면 lldpd 안내)·본딩, 장애면 영향(브리지·네트워크·VM 수). 서랍(쪽 보기)도
 * 같은 몸통을 쓴다.
 */
export function PortCard({
  port,
  node,
  speed,
  networkName,
  rails = [],
}: {
  port: PortItem;
  node: MapNode;
  /** 이 포트가 실은 레일(이름·색·네트워크) */
  rails?: readonly NetRailLine[];
  /** 속도 글(`labels.ts`의 `speedText` — 이 조각은 지도 조각의 모듈을 읽지 않는다) */
  speed: string | null;
  networkName(id: string): string;
}) {
  const { t } = useTranslation();
  const raw = node.net?.raw.ports.find((p) => p.name === port.name);
  const bond = port.bond ? node.net?.raw.ports.find((p) => p.name === port.bond) : undefined;
  const impact =
    node.net?.raw.impact?.find((i) => i.port === port.name) ??
    (port.bond ? node.net?.raw.impact?.find((i) => i.port === port.bond) : undefined);
  const lldp = raw?.lldp;
  return (
    <div className="flex flex-col gap-1.5">
      <p className="text-sm font-semibold">
        {t("clusterMap.net.portTitle", { name: port.name, node: node.name })}
      </p>
      <div className="flex flex-wrap gap-1">
        <StatusChip tone={LINK_CHIP[port.tone]}>
          {t(`clusterMap.net.health.${raw?.state === "missing" ? "missing" : port.tone}`)}
        </StatusChip>
        {node.net?.legacy && <StatusChip tone="neutral">{t("clusterMap.net.legacy")}</StatusChip>}
      </div>
      {(speed || raw?.mtu) && (
        <p>
          {[
            speed && `${t("clusterMap.net.speed")} ${speed}`,
            raw?.mtu && `${t("clusterMap.net.mtu")} ${raw.mtu}`,
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
      )}
      {raw?.state === "missing" && <ForgetPort node={node.name} port={port.name} />}
      {raw?.addresses?.length ? <p>{raw.addresses.join(", ")}</p> : null}
      {rails.length > 0 && <RailLines rails={rails} />}
      {bond && (
        <p>
          {t("clusterMap.net.bond", { name: bond.name, mode: bond.bond?.mode ?? "—" })} ·{" "}
          {t(`clusterMap.net.health.${bond.health}`)}
        </p>
      )}
      {/* 본딩의 이상한 구성 포트(사라짐·LACP 어긋남 — 리뷰 2: 왜 저하인지) */}
      {bond?.bond?.members.some((m) => m.state !== "up") && (
        <p>
          {t("clusterMap.net.members", {
            list: bond.bond.members
              .filter((m) => m.state !== "up")
              .map((m) => `${m.name} ${t(`nodes.interfaces.portState.${m.state}`)}`)
              .join(", "),
          })}
        </p>
      )}
      <p className={lldp ? undefined : "text-muted-foreground"}>
        {lldp
          ? `${t("clusterMap.net.switch")}: ${lldp.chassis_name ?? lldp.chassis_id ?? "?"} · ${lldp.port_id ?? "?"}`
          : t("clusterMap.net.noLldp")}
      </p>
      {impact && (
        <div className="font-medium text-danger-fg">
          <p>
            {t("clusterMap.net.impact")}:{" "}
            {t(`clusterMap.label.impact.${impact.severity}`, {
              networks: impact.networks.length,
              vms: impact.vms,
            })}
          </p>
          {impact.bridges.length > 0 && (
            <p>{t("clusterMap.net.bridges", { names: impact.bridges.join(", ") })}</p>
          )}
          {impact.networks.length > 0 && <p>{impact.networks.map(networkName).join(", ")}</p>}
        </div>
      )}
    </div>
  );
}

/** 레일 한 줄(포트 카드): 레일 색 견본 · 이름: 네트워크들(VLAN) */
export interface NetRailLine {
  key: string;
  title: string;
  color: number;
  nets: MapRail["networks"];
}

const netText = (nets: MapRail["networks"]) =>
  nets.map((n) => (n.vlan !== null ? `${n.name} (VLAN ${n.vlan})` : n.name)).join(", ") || "—";

function Swatch({ color }: { color: number }) {
  return (
    <span
      aria-hidden
      className="mr-1 inline-block size-2.5 rounded-sm align-baseline"
      style={{ background: RAIL_COLORS[color] }}
    />
  );
}

function RailLines({ rails }: { rails: readonly NetRailLine[] }) {
  return (
    <ul className="flex flex-col gap-0.5">
      {rails.map((r) => (
        <li key={r.key}>
          <Swatch color={r.color} />
          {r.title}: {netText(r.nets)}
        </li>
      ))}
    </ul>
  );
}

/** 레일(계획 75·134): 이름·네트워크들·이 판에서 이 레일을 쓰는 노드(포트)와 상태 */
export function RailCard({
  title,
  data,
  nodeTone,
  color,
}: {
  /** 머리글(레일 이름 — `labels.ts`의 `railName`) */
  title: string;
  data: MapRail | undefined;
  /** 이 판에서 이 레일을 쓰는 노드·포트와 상태 */
  nodeTone: readonly [string, RailTone, string | null][];
  color: number;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-1.5">
      <p className="text-sm font-semibold">
        <Swatch color={color} />
        {title}
      </p>
      <p>
        {t("clusterMap.net.networksOn")}: {netText(data?.networks ?? [])}
      </p>
      <div className="flex flex-wrap gap-1">
        {nodeTone.map(([name, tone, port]) => (
          <StatusChip key={name} tone={LINK_CHIP[tone]}>
            {port ? `${name} ${port}` : name} · {t(`clusterMap.net.health.${tone}`)}
          </StatusChip>
        ))}
      </div>
    </div>
  );
}

/** 지도의 포트·레일 카드(서랍 몸통도)에 쓰는 것 — 지도 조각의 함수는 넘겨받는다(머리 설명) */
interface NetCardCtx {
  scene: MapScene;
  nodesByKey: ReadonlyMap<string, MapNode>;
  rails: readonly MapRail[] | null | undefined;
  networkName(id: string): string;
  /** `labels.ts`의 `speedText` */
  speedText(mbps: number | null | undefined): string | null;
  /** 레일 머리글(`labels.ts`의 `railName`) */
  railTitle(rail: { carrier: string; kind: string }): string;
}

/** 열쇠가 포트·레일이면 그 카드, 아니면 null */
export function netCard(key: string, ctx: NetCardCtx): ReactNode {
  const { scene } = ctx;
  const port = scene.ports.get(key);
  const portNode = port ? ctx.nodesByKey.get(port.node) : undefined;
  if (port && portNode) {
    const speed = portNode.net?.raw.ports.find((p) => p.name === port.name)?.speed_mbps;
    return (
      <PortCard
        port={port}
        node={portNode}
        speed={ctx.speedText(speed)}
        networkName={ctx.networkName}
        rails={port.rails.flatMap((k) => {
          const r = scene.rails.get(k);
          return r ? [{ key: k, title: ctx.railTitle(r), color: r.color, nets: r.nets }] : [];
        })}
      />
    );
  }
  const rail = scene.rails.get(key);
  if (rail) {
    const tones = scene.wires
      .filter((w) => w.rail === key)
      .map((w): [string, RailTone, string | null] => [
        scene.byKey.get(w.node)?.name ?? w.node,
        w.tone,
        w.port ? (scene.ports.get(w.port)?.name ?? null) : null,
      ]);
    return (
      <RailCard
        color={rail.color}
        title={ctx.railTitle(rail)}
        data={ctx.rails?.find((r) => r.carrier === rail.carrier)}
        nodeTone={tones}
      />
    );
  }
  return null;
}
