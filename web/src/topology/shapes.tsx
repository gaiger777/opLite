// 세로 토폴로지의 원소 그림(SVG): 버스·라우터 카드·VM 카드·LB 카드·접기 카드. 원소마다 `memo` — 가리키기·초점은 원소를
// 다시 그리지 않는다(밝히기는 장면의 `<style>` 한 줄).
import { Cable, ChevronDown, ChevronRight, Globe, Network, Router, Scale } from "lucide-react";
import { memo } from "react";
import { useTranslation } from "react-i18next";

import {
  clip,
  type Direction,
  networkDetail,
  textWidth,
  type Tone,
  type VItem,
} from "@/topology/vertical";

/** 뜻 → 디자인 토큰 색(밝음·어둠 테마가 같은 이름) */
export const TONE_COLOR: Record<Tone, string> = {
  provider: "var(--chart-2)",
  overlay: "var(--brand)",
  simple: "var(--muted-foreground)",
  router: "color-mix(in oklab, var(--brand) 70%, var(--foreground))",
  running: "var(--success)",
  stopped: "color-mix(in oklab, var(--muted-foreground) 60%, var(--card))",
  failed: "var(--danger)",
  busy: "var(--info)",
  online: "var(--success)",
  offline: "var(--danger)",
  unchecked: "color-mix(in oklab, var(--muted-foreground) 70%, var(--card))",
  missing: "var(--warning)",
  warning: "var(--warning)",
  lb: "var(--chart-4)",
  fip: "var(--info)",
  link: "var(--muted-foreground)",
};

/** 원소의 손잡이(열쇠를 받는 한 벌 — 원소마다 새 함수를 만들지 않는다) */
export interface ShapeHandlers {
  open(key: string): void;
  light(key: string, on: boolean): void;
  focus(key: string): void;
  move(key: string, dir: Direction, el: SVGGElement): void;
  /** 이 항목 중심으로(계획 132) */
  center(key: string): void;
  /** 초점 보기에서 전체로 */
  back(): void;
}

/** 초점 보기로 볼 수 있는 원소(라우터·네트워크 버스·VM) */
const CENTERED = new Set<VItem["kind"]>(["router", "network", "simple", "provider", "vm"]);

const KEYS: Record<string, Direction> = {
  ArrowLeft: "left",
  ArrowRight: "right",
  ArrowUp: "up",
  ArrowDown: "down",
};

/** 한 줄에 이어 쓰는 글 조각(뜻 색 하나씩) — 폭을 넘는 조각부터 자른다 */
interface Part {
  text: string;
  className?: string;
}

function Parts({
  x,
  y,
  parts,
  px,
  size,
}: {
  x: number;
  y: number;
  parts: Part[];
  px: number;
  size: number;
}) {
  let room = px;
  const out: Part[] = [];
  for (const [i, p] of parts.entries()) {
    const text = (i > 0 ? " · " : "") + p.text;
    const fitted = clip(text, room, size);
    if (!fitted) {
      break;
    }
    out.push({ ...p, text: fitted });
    room -= textWidth(fitted, size);
    if (fitted !== text) {
      break;
    }
  }
  return (
    <text x={x} y={y} className="fill-muted-foreground" style={{ fontSize: size }}>
      {out.map((p, i) => (
        <tspan key={i} className={p.className}>
          {p.text}
        </tspan>
      ))}
    </text>
  );
}

export const Shape = memo(function Shape({
  item,
  label,
  active,
  handlers: h,
  center = false,
}: {
  item: VItem;
  label: string;
  active: boolean;
  handlers: ShapeHandlers;
  /** 과녁 표시와 F 키(초점 보기) */
  center?: boolean;
}) {
  const centered = center && CENTERED.has(item.kind);
  const ring =
    item.busY === undefined
      ? { x: item.x - 3, y: item.y - 3, w: item.w + 6, h: item.h + 6, r: 10 }
      : { x: item.x, y: item.y - 2, w: item.w, h: item.h + 4, r: 6 };
  return (
    <g
      data-key={item.key}
      role="button"
      tabIndex={active ? 0 : -1}
      aria-label={label}
      aria-keyshortcuts={centered ? "F" : undefined}
      aria-expanded={item.kind === "group" ? !item.folded : undefined}
      className="group cursor-pointer outline-none motion-safe:transition-opacity"
      onClick={() => h.open(item.key)}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          h.open(item.key);
        } else if (KEYS[e.key]) {
          e.preventDefault();
          h.move(item.key, KEYS[e.key]!, e.currentTarget);
        } else if (centered && (e.key === "f" || e.key === "F") && !e.ctrlKey && !e.metaKey) {
          e.preventDefault();
          h.center(item.key);
        } else if (e.key === "Escape") {
          h.back();
        }
      }}
      onFocus={() => {
        h.focus(item.key);
        h.light(item.key, true);
      }}
      onBlur={() => h.light(item.key, false)}
      onPointerEnter={() => h.light(item.key, true)}
      onPointerLeave={() => h.light(item.key, false)}
    >
      <title>{label}</title>
      <Body item={item} />
      {centered && <CenterMark item={item} onCenter={() => h.center(item.key)} />}
      <rect
        x={ring.x}
        y={ring.y}
        width={ring.w}
        height={ring.h}
        rx={ring.r}
        fill="none"
        stroke="var(--ring)"
        strokeWidth={2}
        className="opacity-0 group-focus-visible:opacity-100"
      />
    </g>
  );
});

function Body({ item }: { item: VItem }) {
  switch (item.kind) {
    case "provider":
    case "network":
    case "simple":
      return <Bus item={item} />;
    case "router":
      return <RouterCard item={item} />;
    case "vm":
      return <VmCard item={item} />;
    case "lb":
      return <LbCard item={item} />;
    case "more":
    case "fold":
      return <FoldCard item={item} />;
    case "group":
      return <GroupToggle item={item} />;
  }
}

/**
 * 과녁 표시(가리키거나 초점이 가면 보임): 누르면 그 항목 중심으로. 원소 안의 둘째 단추가 되지 않게 읽어 주기에서 빼고(키보드는
 * F 키 — `aria-keyshortcuts`), 누름이 원소의 "열기"로 번지지 않게 막는다.
 */
function CenterMark({ item, onCenter }: { item: VItem; onCenter(): void }) {
  const { t } = useTranslation();
  const size = item.kind === "router" ? 24 : 22;
  const x = item.x + item.w - size - (item.kind === "router" ? 6 : 2);
  const y = item.y + (item.kind === "router" ? 6 : item.busY !== undefined ? 0 : 3);
  const c = size / 2;
  return (
    <g
      aria-hidden
      className="opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100"
      onClick={(e) => {
        e.stopPropagation();
        onCenter();
      }}
    >
      <title>
        {t(
          `topology.center.${item.kind === "vm" ? "vm" : item.kind === "router" ? "router" : "network"}`,
        )}
      </title>
      <rect
        x={x}
        y={y}
        width={size}
        height={size}
        rx={6}
        fill="var(--card)"
        stroke="var(--border)"
        className="hover:stroke-ring"
      />
      <circle
        cx={x + c}
        cy={y + c}
        r={c - 6}
        fill="none"
        stroke="var(--foreground)"
        strokeWidth={1.5}
      />
      <path
        d={`M${x + c},${y + 3}V${y + 7}M${x + c},${y + size - 7}V${y + size - 3}M${x + 3},${y + c}H${x + 7}M${x + size - 7},${y + c}H${x + size - 3}`}
        stroke="var(--foreground)"
        strokeWidth={1.5}
        strokeLinecap="round"
      />
    </g>
  );
}

/** 라우터 묶음 펼치기·접기 단추 */
function GroupToggle({ item }: { item: VItem }) {
  const { t } = useTranslation();
  const Icon = item.folded ? ChevronRight : ChevronDown;
  const text = t(item.folded ? "topology.v.expand" : "topology.v.collapse");
  return (
    <>
      <rect
        x={item.x}
        y={item.y}
        width={item.w}
        height={item.h}
        rx={8}
        fill="var(--card)"
        stroke="var(--border)"
        className="transition-colors group-hover:stroke-ring"
      />
      <Icon x={item.x + 8} y={item.y + 7} width={14} height={14} aria-hidden />
      <text
        x={item.x + 26}
        y={item.y + 18}
        className="fill-foreground font-medium"
        style={{ fontSize: 12 }}
      >
        {clip(text, item.w - 32, 12)}
      </text>
    </>
  );
}

function Bus({ item }: { item: VItem }) {
  const { t } = useTranslation();
  const n = item.net!;
  const color = TONE_COLOR[item.tone];
  const right = item.x + item.w;
  const tx = item.textX!;
  const bx = item.busX!;
  const by = item.busY!;
  const Icon = item.kind === "provider" ? Globe : item.kind === "simple" ? Cable : Network;
  const name = clip(item.label, Math.max(right - tx - 40, 40), 13);
  const badge = item.shared ? t("topology.v.routers", { count: item.shared.count }) : "";
  const badgeX = tx + 20 + textWidth(name, 13) + 8;
  const badgeW = badge ? textWidth(badge, 10) + 12 : 0;
  const nameEnd = badge ? badgeX + badgeW + 8 : tx + 20 + textWidth(name, 13) + 10;
  const detail = networkDetail(n);
  const parts: Part[] = [
    { text: t(`topology.kind.${n.kind}`) },
    ...(detail ? [{ text: detail }] : []),
    ...(n.kind === "sdn" && n.vlan != null ? [{ text: `VLAN ${n.vlan}` }] : []),
    ...(n.mtu ? [{ text: `MTU ${n.mtu}` }] : []),
    ...(item.kind === "simple" ? [{ text: t("topology.v.hostBridge") }] : []),
    ...(item.fips ? [{ text: t("topology.v.fips", { count: item.fips }) }] : []),
    ...(n.migration
      ? [
          {
            text: t("topology.migrating", { moved: n.migration.moved, total: n.migration.total }),
            className: "fill-warning-fg",
          },
        ]
      : []),
  ];
  return (
    <>
      <rect x={item.x} y={item.y} width={item.w} height={item.h} fill="transparent" />
      <Icon x={tx} y={item.y + 4} width={15} height={15} color={color} aria-hidden />
      <text
        x={tx + 20}
        y={item.y + 16}
        className="fill-foreground font-semibold"
        style={{ fontSize: 13 }}
      >
        {name}
      </text>
      {badge && (
        // "라우터 N개": 이 버스는 처음(펼친) 라우터 밑에만 — 가리키면 다른 라우터 이름(볼 수 있는 것만)
        <g>
          <title>{t("topology.v.otherRouters", { names: item.shared!.others.join(", ") })}</title>
          <rect
            x={badgeX}
            y={item.y + 4}
            width={badgeW}
            height={16}
            rx={8}
            fill={`color-mix(in oklab, ${TONE_COLOR.router} 14%, var(--card))`}
            stroke={TONE_COLOR.router}
            strokeWidth={1}
          />
          <text
            x={badgeX + 6}
            y={item.y + 15.5}
            className="fill-foreground font-medium"
            style={{ fontSize: 10 }}
          >
            {badge}
          </text>
        </g>
      )}
      <Parts x={nameEnd} y={item.y + 16} parts={parts} px={right - nameEnd - 28} size={11} />
      <line
        x1={bx}
        y1={by}
        x2={right}
        y2={by}
        stroke={color}
        strokeWidth={3}
        strokeLinecap="round"
      />
      {item.kind === "simple" ? (
        // 호스트 브리지 업링크
        <rect x={bx - 5} y={by - 5} width={10} height={10} rx={2} fill={color} />
      ) : (
        <circle cx={bx} cy={by} r={4} fill={color} />
      )}
    </>
  );
}

function RouterCard({ item }: { item: VItem }) {
  const { t } = useTranslation();
  const r = item.router!;
  const color = TONE_COLOR[item.tone];
  const g = r.gateway;
  const parts: Part[] = [
    ...(r.folded
      ? [
          {
            text: t("topology.v.nets", { count: r.folded.networks }),
            className: "fill-foreground",
          },
          { text: t("topology.v.vms", { count: r.folded.vms }), className: "fill-foreground" },
        ]
      : []),
    g.state === "active"
      ? { text: g.node ? t("topology.gatewayOn", { node: g.node }) : t("topology.gatewayActive") }
      : g.state === "no-candidate"
        ? { text: t("topology.noGateway"), className: "fill-warning-fg font-medium" }
        : { text: t("topology.gatewayUnknown") },
    ...(r.nat.length > 0 ? [{ text: t("topology.v.nat", { ip: r.nat.join(", ") }) }] : []),
    ...(r.fips > 0 ? [{ text: t("topology.v.fips", { count: r.fips }) }] : []),
    ...(r.lbs > 0 ? [{ text: t("topology.v.lbs", { count: r.lbs }) }] : []),
  ];
  return (
    <>
      <rect
        x={item.x}
        y={item.y}
        width={item.w}
        height={item.h}
        rx={10}
        fill="var(--card)"
        stroke={color}
        strokeWidth={item.warn ? 2 : 1.5}
        className="transition-colors group-hover:stroke-ring"
      />
      <rect
        x={item.x + 10}
        y={item.y + 12}
        width={32}
        height={32}
        rx={8}
        fill={`color-mix(in oklab, ${color} 16%, var(--card))`}
      />
      <Router x={item.x + 17} y={item.y + 19} width={18} height={18} color={color} aria-hidden />
      <text
        x={item.x + 52}
        y={item.y + 24}
        className="fill-foreground font-semibold"
        style={{ fontSize: 13 }}
      >
        {clip(item.label, item.w - 62 - 28, 13)}
      </text>
      <Parts x={item.x + 52} y={item.y + 42} parts={parts} px={item.w - 62} size={11} />
    </>
  );
}

/** 카드 테두리와 왼쪽 상태 띠 */
function Frame({ item, stroke, faded = false }: { item: VItem; stroke: string; faded?: boolean }) {
  return (
    <>
      <rect
        x={item.x}
        y={item.y}
        width={item.w}
        height={item.h}
        rx={8}
        fill={faded ? "var(--muted)" : "var(--card)"}
        stroke={stroke}
        className="transition-colors group-hover:stroke-ring"
      />
      <rect
        x={item.x + 4}
        y={item.y + 7}
        width={3}
        height={item.h - 14}
        rx={1.5}
        fill={TONE_COLOR[item.tone]}
      />
    </>
  );
}

function VmCard({ item }: { item: VItem }) {
  const { t } = useTranslation();
  const vm = item.vm!;
  const badge = vm.nics > 1 ? t("topology.v.nics", { count: vm.nics }) : "";
  const badgeW = badge ? textWidth(badge, 10) + 8 : 0;
  const parts: Part[] = [
    { text: vm.ips.length > 0 ? vm.ips.join(", ") : t(`vms.phase.${vm.power}`) },
    ...(vm.fip
      ? [
          {
            text: `↗ ${vm.fip.address}`,
            className: vm.fip.tone === "warning" ? "fill-warning-fg" : "fill-info-fg",
          },
        ]
      : []),
  ];
  return (
    <>
      <Frame
        item={item}
        stroke={item.tone === "failed" ? "var(--danger)" : "var(--border)"}
        faded={item.tone === "stopped"}
      />
      <text
        x={item.x + 14}
        y={item.y + 18}
        className="fill-foreground font-semibold"
        style={{ fontSize: 12 }}
      >
        {clip(item.label, item.w - 22 - badgeW, 12)}
      </text>
      {badge && (
        <text
          x={item.x + item.w - 8}
          y={item.y + 17}
          textAnchor="end"
          className="fill-muted-foreground"
          style={{ fontSize: 10 }}
        >
          {badge}
        </text>
      )}
      <Parts x={item.x + 14} y={item.y + 34} parts={parts} px={item.w - 22} size={11} />
    </>
  );
}

function LbCard({ item }: { item: VItem }) {
  const { t } = useTranslation();
  const lb = item.lb!;
  const parts: Part[] = [
    ...(lb.vip ? [{ text: t("topology.v.vip", { vip: lb.vip }) }] : []),
    ...(lb.external ? [{ text: `↗ ${lb.external}`, className: "fill-info-fg" }] : []),
    {
      text: t("topology.v.members", { online: lb.online, total: lb.total }),
      className: item.tone === "offline" ? "fill-danger-fg" : undefined,
    },
  ];
  return (
    <>
      <Frame item={item} stroke={TONE_COLOR.lb} />
      <Scale
        x={item.x + 13}
        y={item.y + 7}
        width={13}
        height={13}
        color={TONE_COLOR.lb}
        aria-hidden
      />
      <text
        x={item.x + 31}
        y={item.y + 18}
        className="fill-foreground font-semibold"
        style={{ fontSize: 12 }}
      >
        {clip(item.label, item.w - 40, 12)}
      </text>
      <Parts x={item.x + 14} y={item.y + 34} parts={parts} px={item.w - 22} size={11} />
    </>
  );
}

function FoldCard({ item }: { item: VItem }) {
  const { t } = useTranslation();
  const text =
    item.kind === "more" ? t("topology.v.more", { count: item.count ?? 0 }) : t("topology.v.fold");
  return (
    <>
      <rect
        x={item.x}
        y={item.y}
        width={item.w}
        height={item.h}
        rx={8}
        fill="transparent"
        stroke="var(--muted-foreground)"
        strokeDasharray="4 3"
        className="transition-colors group-hover:stroke-ring"
      />
      <text
        x={item.x + item.w / 2}
        y={item.y + item.h / 2 + 4}
        textAnchor="middle"
        className="fill-foreground font-medium"
        style={{ fontSize: 12 }}
      >
        {clip(text, item.w - 16, 12)}
      </text>
    </>
  );
}
