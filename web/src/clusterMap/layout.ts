// 클러스터 지도 배치(계획 70 §6): 순수 함수 `layoutCluster(model, opts) → MapScene`. 노드 레이블(zone·rack·고른 키)
// 값마다 바닥 판, 판 안은 격자(랙이 있으면 랙마다 한 줄), 노드 블록 위에 VM 타일을 이름 순으로 쌓는다. 같은 입력이면 같은
// 그림이고 VM 상태가 바뀌어도 자리는 그대로다(색만 바뀜).
//
// 그리기 차례(§6.3): 판(바닥) 모두 → 노드 "띠"(band) 차례 → 화살표. 띠는 한 판 안에서 `col + row`가 같은 노드다 — 이런
// 노드끼리는 화면에서 겹치지 않으므로(가로로 노드 하나 반 넘게 떨어짐) 띠 하나의 타일을 경로 하나로 합칠 수 있다(`paths.ts`).
//
// 네트워크 층(계획 75 §4.2): 포트 줄은 블록 앞 바닥(노드 사이 간격 안 — 배치를 바꾸지 않음), 레일은 판 앞쪽에 가로 띠로
// 깔고(`rails`를 켜면 판 깊이에 레일 띠를 더함 — 존·랙 격자와 겹치지 않음) 노드의 포트에서 레일로 바닥 위 선을 긋는다.
// 모두 바닥 높이의 낮은 것이라 판 바로 뒤에 그리면 앞의 블록·타일이 바르게 가린다.
import { type Box, boxBounds, iso, type Point, topCenter } from "@/components/iso/iso";
import type { Lod } from "@/clusterMap/lod";
import type { LinkTone, MapRail, RailTone } from "@/clusterMap/network";
import { isHardwareBad } from "@/hardware/model";
import {
  type ClusterModel,
  heatTone,
  type Heat,
  type MapMove,
  type MapNode,
  type MapVm,
  naturalCompare,
} from "@/clusterMap/model";

/** 노드 블록 바닥 한 변과 높이(§6.2) */
export const NODE = 120;
export const NODE_H = 44;
/** 노드 사이 간격 */
export const GAP = 64;
export const PITCH = NODE + GAP;
/**
 * VM 타일 한 변·간격·높이. 한 층 안 이웃 타일은 높이가 간격보다 클 때만 화면에서 겹친다(앞 타일의 윗면·옆면이 뒤 타일의
 * 옆면을 가림) — 그러면 층·색·면마다 합친 경로로는 그리는 차례를 맞출 수 없다. 높이 ≤ 간격이면 한 층 안 타일은 서로 겹치지
 * 않아(경계만 닿음) 층 차례만 지키면 된다(§18 스테이지 1 — 설계의 22·4·8에서 20·6·6으로).
 */
export const TILE = 20;
export const TILE_GAP = 6;
export const TILE_H = 6;
export const TILE_STEP = TILE + TILE_GAP;
/** 노드 윗면의 타일 격자: 4 × 4 = 16칸, 많아야 4층 */
export const PER_ROW = 4;
export const PER_LAYER = PER_ROW * PER_ROW;
export const MAX_LAYERS = 4;
export const MAX_CELLS = PER_LAYER * MAX_LAYERS;
const TILE_MARGIN = (NODE - (PER_ROW * TILE + (PER_ROW - 1) * TILE_GAP)) / 2;
/** 판: 노드 격자 둘레 여백·두께, 판 사이 */
export const SLAB_PAD = 40;
export const SLAB_H = 6;
const SLAB_GAP = 96;
/** 앞 줄의 쌓인 층마다 줄 사이를 늘리는 양(앞 줄의 타일이 뒤 줄 블록의 옆면을 덜 가리게) */
export const ROW_EXTRA = 10;
/** 증인 노드 기둥(판 뒤 가장자리) */
const WITNESS = 28;
const WITNESS_H = 30;
const WITNESS_STEP = 48;
/** 증인 기둥 띠 번호를 노드 띠(0부터) 앞에 두는 양 */
const WITNESS_BANDS = 1_000_000;
/** "배치 안 됨" 판: 한 층, 노드 블록보다 크지 않게(칸이 많으면 작아진다) */
const TRAY_PAD = 8;
/**
 * VM이 많은 노드(칸이 `MAX_CELLS`를 넘음 — 계획 77-8): 꺼진 VM은 윗면 앞쪽 띠 한 칸("꺼짐 n")으로 접고, 나머지는 한 층의
 * 촘촘한 격자(칸이 작아짐, 많아야 `DENSE_MAX`칸 — 넘으면 "+N"). 배치 안 됨 판은 `PER_LAYER`를 넘으면 접는다.
 */
export const DENSE_MAX = 1024;
const FOLD_D = 18;
const INSET = 8;
/** 요약 단계의 상태 비율 막대: 윗면 가운데 띠를 상태마다 VM 수 비율로 나눈다(높이 ≤ 틈 — 서로 겹치지 않음) */
const BAR_PAD = 20;
const BAR_GAP = 4;
/** 노드 위 꼬리표가 솟는 높이(범위 셈) */
const TAG_RISE = 30;
/** 한 판 줄의 노드 수 한도(묶지 않을 때 `min(8, ⌈√n⌉)`) */
const MAX_COLS = 8;
/** 판을 가로로 늘어놓는 한도(노드 24개 폭) */
const ROW_LIMIT = 24 * PITCH;
/**
 * 포트 줄(블록 앞 바닥): 많아야 8개(넘으면 "+n"), 포트 10 × 8 × 높이 4, 간격 4. 블록 앞면에서 26 떨어져 스토리지 받침
 * (앞 6~16) 뒤에 온다. 높이가 앞 거리보다 낮아 자기 블록과 화면에서 겹치지 않는다.
 */
export const PORT_MAX = 8;
export const PORT_W = 10;
export const PORT_D = 8;
export const PORT_H = 4;
export const PORT_STEP = 14;
export const PORT_Y = 26;
const PORT_X = 4;
/**
 * 레일(판 앞쪽 가로 띠): 판마다 많아야 8개(넘으면 "+n"), 마지막 줄 블록 앞면에서 64 뒤부터 24마다, 두께 8. 판 좌우
 * 가장자리에서 16 안쪽.
 */
export const RAIL_MAX = 8;
export const RAIL_TOP = 64;
export const RAIL_STEP = 24;
export const RAIL_D = 8;
const RAIL_INSET = 16;
/**
 * 포트 → 레일 선의 길(계획 134): 줄이 둘 이상인 판에서 뒷줄 포트는 블록 아래를 지나지 않게 줄 앞 틈의 레일 길(포트 앞
 * `LANE_Y`부터 레일마다 `LANE_S`)로 내려가 판 오른쪽 여백의 줄기(마지막 열 오른쪽 `TRUNK_PAD`부터 레일마다 `LANE_S`)를 타고
 * 레일 오른쪽 끝으로 간다. 앞줄 포트는 레일로 곧장. 레일 색은 모델 레일 차례(`RAIL_COLORS`개를 돌지 않음 — 판에 많아야 8).
 */
export const LANE_Y = PORT_Y + PORT_D + 8;
export const LANE_S = 6;
export const TRUNK_PAD = 14;
export const RAIL_COLORS = 8;
/** 그림 범위에 두는 레일 이름 글 너비(화면) */
const RAIL_LABEL = 190;

export type GroupBy =
  { kind: "zone" } | { kind: "rack" } | { kind: "label"; key: string } | { kind: "none" };

export interface LayoutOptions {
  group?: GroupBy;
  /** 꺼진 VM 덩어리를 펼친 노드 열쇠(`node:<id>`·`unplaced`) */
  open?: ReadonlySet<string>;
  /** 판 앞쪽에 네트워크 레일을 깐다(네트워크 레이어를 켰고 모델에 레일이 있을 때) */
  rails?: boolean;
}

export type TileTone =
  | "running"
  | "stopped"
  | "busy"
  | "failed"
  | "migrating"
  | "more"
  | "hidden"
  | "copy"
  | "ghost"
  | "fold";

export type BarTone = "running" | "busy" | "failed" | "stopped";

/**
 * 노드 꼬리표. 하드웨어 이상(주의·위험)·펜스 확인 실패·준비 안 된 풀은 레이어와 상관없이 늘 단다(화면 고도화 1 — 레이어를 꺼도
 * 장애가 보이게. 레이어를 켜면 빗금·둘레 같은 자세한 모양이 더해진다).
 */
export type NodeTag =
  | "offline"
  | "standby"
  | "maintenance"
  | "draining"
  | "frozen"
  | "leader"
  | "alerts"
  | "overcommit"
  | "hardware"
  | "fence"
  | "storage"
  | "op";

export interface TileCell {
  /**
   * `vm:<id>` · `more:<노드 열쇠>` · `hidden:<노드 열쇠>` · `ghost:<VM id>`(옮겨 오는 VM의 미리 보기) · `copy:<VM id>`
   * (무중단 이중화의 대기 VM) · `fold:<노드 열쇠>`(꺼진 VM 덩어리 — 누르면 펼치고 접음)
   */
  key: string;
  kind: "vm" | "more" | "hidden" | "copy" | "ghost" | "fold";
  vm: string | null;
  /** 칸 번호(이름 순 자리) — 층 = ⌊index / 칸 수⌋ */
  index: number;
  layer: number;
  col: number;
  row: number;
  box: Box;
  tone: TileTone;
  ha: boolean;
  /** 배치 규칙 어김 */
  warn: boolean;
  /** 노드가 오프라인 — 마지막으로 알려진 자리(빗금) */
  stale: boolean;
  /** "+N"의 N(꺼진 VM 덩어리는 꺼진 VM 수) */
  count: number;
  /** 꺼진 VM 덩어리가 펼쳐졌는가 */
  open?: boolean;
}

export interface TileGrid {
  /** 타일 바닥(첫 층 아래) 앞 왼쪽 모서리의 세계 좌표 */
  origin: { x: number; y: number; z: number };
  cols: number;
  perLayer: number;
  layers: number;
  /** 칸 간격·한 변·높이(보통 `TILE_STEP`·`TILE`·`TILE_H`, 촘촘한 격자는 작다) */
  step: number;
  size: number;
  h: number;
  /** 칸 번호 순 */
  cells: TileCell[];
}

export interface Bar {
  tone: BarTone;
  count: number;
  box: Box;
}

export interface Counts {
  running: number;
  stopped: number;
  failed: number;
  busy: number;
}

/** 레이어가 그리는 노드 자료(§7.3 — 모델의 노드에서 그대로) */
export type NodeLayers = Pick<
  MapNode,
  "pools" | "sharedDown" | "uplink" | "gateway" | "fencing" | "fenceError" | "net"
>;

/** 포트 줄의 포트 하나(계획 75) */
export interface PortItem {
  /** `port:<노드 id>/<포트 이름>` */
  key: string;
  name: string;
  /** 노드 열쇠 */
  node: string;
  index: number;
  box: Box;
  /** 오프라인 노드의 포트는 `unknown`(마지막 색을 지금처럼 보이지 않게) */
  tone: LinkTone | "unknown";
  bond: string | null;
  /** 이 포트의 장애 무게(위에 작은 표시) */
  fault: "down" | "degraded" | null;
  /** 이 포트가 실어 나르는 레일 열쇠(판의 레일 차례 — 윗면 줄무늬) */
  rails: string[];
}

/** 본딩 묶음 테두리(구성 포트를 두름) */
export interface BondFrame {
  name: string;
  /** 바닥 높이의 납작한 상자(윗면 = 테두리) */
  box: Box;
  tone: LinkTone | "unknown";
  fault: "down" | "degraded" | null;
}

export interface NodePorts {
  /** 그리는 포트(많아야 `PORT_MAX`) */
  ports: PortItem[];
  bonds: BondFrame[];
  /** 줄에 못 그린 포트 수("+n") */
  more: number;
}

/** 판 앞쪽의 레일 하나 */
export interface RailItem {
  /** `rail:<판 열쇠>|<carrier>` */
  key: string;
  carrier: string;
  kind: MapRail["kind"];
  /** 이 레일 위 네트워크 수와 그 이름 */
  networks: number;
  nets: MapRail["networks"];
  /** 색 번호(0부터 — 모델의 레일 차례) */
  color: number;
  slab: string;
  index: number;
  box: Box;
  /** 이 판에서 이 레일을 쓰는 노드 수와 그중 끊김·저하 */
  nodes: number;
  down: number;
  degraded: number;
  /** 모름(노드 오프라인·underlay 주인을 못 찾음) */
  unknown: number;
}

/**
 * 노드 포트 → 레일의 바닥 선(계획 134): 포트 앞 가장자리(`x`·`y`)에서 세계 y를 따라 레일 길(`lane`)까지 내려가 그 길로
 * 줄기(`trunk`)까지, 줄기를 따라 레일(`to` — 레일 뒤 가장자리)로. 앞줄이면 `lane`이 `null`이고 포트에서 레일로 곧장.
 */
export interface RailWire {
  rail: string;
  node: string;
  /** 출발 포트 열쇠(줄에 없으면 `null` — 블록 앞 가운데에서) */
  port: string | null;
  tone: Exclude<RailTone, "absent">;
  color: number;
  x: number;
  y: number;
  lane: number | null;
  trunk: number;
  to: number;
  z: number;
}

export interface NodeItem {
  /** `node:<id>`, "배치 안 됨" 판은 `unplaced` */
  key: string;
  kind: "node" | "witness" | "unplaced";
  /** 노드 id(배치 안 됨은 빈 글) */
  id: string;
  name: string;
  /** 판 열쇠 */
  slab: string;
  /** 판 안 줄(증인은 −1)·열 */
  row: number;
  col: number;
  /** 그리기 띠(작은 것부터) */
  band: number;
  box: Box;
  heat: Heat;
  tags: NodeTag[];
  /** VM 수 — 무중단 이중화의 대기 VM은 세지 않는다(`copies`) */
  counts: Counts;
  copies: number;
  grid: TileGrid | null;
  /** 요약 단계의 상태 막대(수가 있는 것만) */
  bars: Bar[];
  /** 블록 윗면에서 쌓인 타일 높이 */
  stack: number;
  /** 스토리지·네트워크·HA 레이어의 자료(배치 안 됨 판은 `null`) */
  layers: NodeLayers | null;
  /** 네트워크 층의 포트 줄(물리 관계를 읽은 노드만) */
  net: NodePorts | null;
}

export interface SlabItem {
  key: string;
  kind: "group" | "nogroup" | "all" | "unplaced";
  /** 값(묶음 이름) — "영역 없음"·클러스터 이름 없음·배치 안 됨은 `null`(그리는 쪽이 번역) */
  name: string | null;
  box: Box;
  /** 판 위 노드 수(증인 포함, 배치 안 됨은 VM 수) */
  count: number;
  /** 판 앞쪽 레일(`rails`를 켰을 때)과 못 그린 레일 수 */
  rails: RailItem[];
  railMore: number;
}

export interface MapLink {
  key: string;
  kind: MapMove["kind"];
  vm: string;
  vmName: string;
  /** 두 끝의 노드 열쇠 */
  ends: [string, string];
  from: Point;
  to: Point;
  lift: number;
  progress: number | null;
  stage: string | null;
  task: string | null;
  recommendation: string | null;
}

export interface MapScene {
  slabs: SlabItem[];
  /** 그리기 차례(띠 순, 띠 안 열 순) */
  nodes: NodeItem[];
  links: MapLink[];
  bounds: { minX: number; minY: number; maxX: number; maxY: number };
  bands: number;
  /** 열쇠 → 노드 원소 */
  byKey: Map<string, NodeItem>;
  /** 타일 열쇠 → 그 노드와 칸 */
  tiles: Map<string, { node: NodeItem; cell: TileCell }>;
  /** 공유 풀 이름(스토리지 레이어 — 판마다 앞 가장자리의 띠) */
  shared: string[];
  /** 포트 열쇠 → 포트, 레일 열쇠 → 레일, 포트 → 레일 선(계획 75) */
  ports: Map<string, PortItem>;
  rails: Map<string, RailItem>;
  wires: RailWire[];
}

/** VM 상태 → 타일 색 */
export function tileTone(vm: MapVm): TileTone {
  if (vm.migration) {
    return "migrating";
  }
  switch (vm.phase) {
    case "running":
      return "running";
    case "stopped":
      return "stopped";
    case "failed":
      return "failed";
    case "migrating":
      return "migrating";
    default:
      return "busy";
  }
}

const BAR_TONES: readonly BarTone[] = ["running", "busy", "failed", "stopped"];

function barTone(tone: TileTone): BarTone {
  return tone === "migrating"
    ? "busy"
    : tone === "running" || tone === "failed" || tone === "stopped"
      ? tone
      : "busy";
}

interface Bucket {
  key: string;
  kind: SlabItem["kind"];
  name: string | null;
  members: MapNode[];
}

/** 묶기 열쇠의 레이블 키(묶지 않으면 `null`) */
function groupLabel(by: GroupBy): string | null {
  switch (by.kind) {
    case "zone":
      return "zone";
    case "rack":
      return "rack";
    case "label":
      return by.key;
    case "none":
      return null;
  }
}

/** 노드를 판으로 나눈다: 값마다 하나(자연 차례), 값 없는 노드는 맨 끝 "영역 없음". 어느 노드에도 없으면 판 하나. */
function buckets(nodes: readonly MapNode[], by: GroupBy, clusterName: string | null): Bucket[] {
  const label = groupLabel(by);
  if (label === null || !nodes.some((n) => n.labels[label] !== undefined)) {
    return nodes.length > 0
      ? [{ key: "slab:~all", kind: "all", name: clusterName, members: [...nodes] }]
      : [];
  }
  const groups = new Map<string, MapNode[]>();
  const none: MapNode[] = [];
  for (const n of nodes) {
    const v = n.labels[label];
    if (v === undefined) {
      none.push(n);
    } else {
      groups.set(v, [...(groups.get(v) ?? []), n]);
    }
  }
  const out: Bucket[] = [...groups.keys()]
    .sort(naturalCompare)
    .map((v) => ({ key: `slab:=${v}`, kind: "group", name: v, members: groups.get(v)! }));
  if (none.length > 0) {
    out.push({ key: "slab:~none", kind: "nogroup", name: null, members: none });
  }
  return out;
}

/** 판 안의 줄(노드 이름 순). zone으로 묶으면 랙마다 한 줄(랙 이름 순, 랙 없는 노드는 끝 줄들). */
function gridRows(members: readonly MapNode[], by: GroupBy): { rows: MapNode[][]; cols: number } {
  const hosts = members.filter((n) => !n.witness);
  if (hosts.length === 0) {
    return { rows: [], cols: 1 };
  }
  if (by.kind === "zone" && hosts.some((n) => n.labels.rack !== undefined)) {
    const racks = new Map<string, MapNode[]>();
    const loose: MapNode[] = [];
    for (const n of hosts) {
      const r = n.labels.rack;
      if (r === undefined) {
        loose.push(n);
      } else {
        racks.set(r, [...(racks.get(r) ?? []), n]);
      }
    }
    const rows = [...racks.keys()].sort(naturalCompare).map((r) => racks.get(r)!);
    const cols = Math.max(...rows.map((r) => r.length));
    for (let i = 0; i < loose.length; i += cols) {
      rows.push(loose.slice(i, i + cols));
    }
    return { rows, cols };
  }
  const cols = Math.min(MAX_COLS, Math.ceil(Math.sqrt(hosts.length)));
  const rows: MapNode[][] = [];
  for (let i = 0; i < hosts.length; i += cols) {
    rows.push(hosts.slice(i, i + cols));
  }
  return { rows, cols };
}

/** 격자 모양: 칸 간격·한 변·높이 */
interface Pitch {
  step: number;
  size: number;
  h: number;
}

const NORMAL: Pitch = { step: TILE_STEP, size: TILE, h: TILE_H };

/** `n`칸을 `w × d` 안에 한 층으로: 열 수와 칸 크기(보통 타일보다 크지 않게) */
function fit(n: number, w: number, d: number): Pitch & { cols: number } {
  const cols = Math.max(1, Math.ceil(Math.sqrt((n * w) / d)));
  const step = Math.min(TILE_STEP, w / cols, d / Math.ceil(n / cols));
  const size = (step * TILE) / TILE_STEP;
  return { cols, step, size, h: Math.min(TILE_H, size * 0.3) };
}

/** 칸 `index`(층마다 `perLayer`칸, 열 `cols`)의 상자 */
function cellBox(
  grid: TileGrid["origin"],
  cols: number,
  perLayer: number,
  index: number,
  p: Pitch,
): Box & {
  layer: number;
  col: number;
  row: number;
} {
  const layer = Math.floor(index / perLayer);
  const k = index % perLayer;
  const col = k % cols;
  const row = Math.floor(k / cols);
  return {
    x: grid.x + col * p.step,
    y: grid.y + row * p.step,
    z: grid.z + layer * p.h,
    w: p.size,
    d: p.size,
    h: p.h,
    layer,
    col,
    row,
  };
}

interface CellPlan {
  kind: TileCell["kind"];
  vm: MapVm | null;
  count: number;
}

/**
 * 칸 계획: 이름 순 VM, 넘치면 마지막 칸 앞까지 VM과 "+N", 읽을 수 없는 VM이 있으면 "+N 볼 수 없음", 무중단 이중화의 대기
 * VM(늘 보인다), 남는 칸에 옮겨 오는 VM의 유령 타일. 앞의 것의 자리는 뒤의 것이 바뀌어도 그대로다.
 */
function planCells(
  vms: readonly MapVm[],
  hidden: number,
  copies: readonly MapVm[],
  incoming: readonly MapVm[],
  max: number,
): CellPlan[] {
  const extra = (hidden > 0 ? 1 : 0) + copies.length;
  const fits = vms.length + extra <= max;
  const shown = fits ? vms.length : max - 1 - extra;
  const plan: CellPlan[] = vms.slice(0, shown).map((vm) => ({ kind: "vm", vm, count: 1 }));
  if (!fits) {
    plan.push({ kind: "more", vm: null, count: vms.length - shown });
  }
  if (hidden > 0) {
    plan.push({ kind: "hidden", vm: null, count: hidden });
  }
  for (const vm of copies) {
    plan.push({ kind: "copy", vm, count: 1 });
  }
  for (const vm of incoming) {
    if (plan.length >= max) {
      break;
    }
    plan.push({ kind: "ghost", vm, count: 1 });
  }
  return plan;
}

/** 노드(배치 안 됨 판)의 칸 계획과 꺼진 VM 덩어리: 칸이 `limit`을 넘으면 꺼진 VM을 접고(펼쳤으면 그대로) 촘촘한 격자 */
interface NodePlan {
  plan: CellPlan[];
  dense: boolean;
  fold: { count: number; open: boolean } | null;
}

function nodePlan(
  vms: readonly MapVm[],
  hidden: number,
  copies: readonly MapVm[],
  incoming: readonly MapVm[],
  limit: number,
  open: boolean,
): NodePlan {
  if (vms.length + copies.length + (hidden > 0 ? 1 : 0) <= limit) {
    return { plan: planCells(vms, hidden, copies, incoming, limit), dense: false, fold: null };
  }
  const on = vms.filter((vm) => tileTone(vm) !== "stopped");
  const off = vms.length - on.length;
  return {
    plan: planCells(open ? vms : on, hidden, copies, incoming, DENSE_MAX),
    dense: true,
    fold: off > 0 ? { count: off, open } : null,
  };
}

/**
 * 촘촘한 격자: `x·y·w·d` 안(앞쪽에 꺼진 VM 띠가 있으면 그만큼 뺌)에 한 층으로. 꺼진 VM 띠는 맨 뒤 칸이다. `w`를 다 쓰지
 * 않으면(배치 안 됨 판의 적은 VM) 쓴 너비·깊이를 돌려준다.
 */
function denseGrid(
  owner: string,
  area: { x: number; y: number; z: number; w: number; d: number },
  np: NodePlan,
  stale: boolean,
): { grid: TileGrid; w: number; d: number } {
  const band = np.fold ? FOLD_D + (np.plan.length > 0 ? TILE_GAP : 0) : 0;
  const p = fit(Math.max(1, np.plan.length), area.w, area.d - band);
  const rows = Math.ceil(np.plan.length / p.cols);
  const w = np.fold ? area.w : p.cols * p.step - p.step + p.size;
  const d = (rows > 0 ? rows * p.step - p.step + p.size : 0) + band;
  const grid = makeGrid(owner, area, p.cols, np.plan.length + 1, np.plan, stale, p);
  if (np.fold) {
    grid.cells.push({
      key: `fold:${owner}`,
      kind: "fold",
      vm: null,
      index: grid.cells.length,
      layer: 0,
      col: 0,
      row: rows,
      box: { x: area.x, y: area.y + d - FOLD_D, z: area.z, w, d: FOLD_D, h: p.h },
      tone: "fold",
      ha: false,
      warn: false,
      stale,
      count: np.fold.count,
      open: np.fold.open,
    });
  }
  return { grid, w, d };
}

function makeGrid(
  owner: string,
  origin: TileGrid["origin"],
  cols: number,
  perLayer: number,
  plan: readonly CellPlan[],
  stale: boolean,
  pitch: Pitch = NORMAL,
): TileGrid {
  const cells = plan.map((p, index): TileCell => {
    const { layer, col, row, ...box } = cellBox(origin, cols, perLayer, index, pitch);
    const vm = p.vm;
    return {
      key:
        p.kind === "vm"
          ? `vm:${vm!.id}`
          : p.kind === "ghost" || p.kind === "copy"
            ? `${p.kind}:${vm!.id}`
            : `${p.kind}:${owner}`,
      kind: p.kind,
      vm: vm?.id ?? null,
      index,
      layer,
      col,
      row,
      box,
      tone: p.kind === "vm" ? tileTone(vm!) : p.kind,
      ha: p.kind === "vm" && vm!.ha,
      warn: p.kind === "vm" && vm!.violations > 0,
      stale,
      count: p.count,
    };
  });
  return {
    origin,
    cols,
    perLayer,
    layers: Math.ceil(cells.length / perLayer),
    cells,
    ...pitch,
  };
}

function counts(vms: readonly MapVm[]): Counts {
  const c: Counts = { running: 0, stopped: 0, failed: 0, busy: 0 };
  for (const vm of vms) {
    c[barTone(tileTone(vm))] += 1;
  }
  return c;
}

/**
 * 요약 단계 막대: 윗면 가운데 띠를 왼쪽부터 켜짐·바뀌는 중·실패·꺼짐의 VM 수 비율로 나눈다(조각마다 적어도 3 — VM 1000개
 * 가운데 실패 하나도 보이게). VM 100·1000개에서도 같은 크기라 비율로 읽힌다.
 */
function bars(box: Box, c: Counts): Bar[] {
  const tones = BAR_TONES.filter((tone) => c[tone] > 0);
  const total = tones.reduce((a, tone) => a + c[tone], 0);
  const room = box.w - 2 * BAR_PAD - (tones.length - 1) * BAR_GAP - 3 * tones.length;
  let x = box.x + BAR_PAD;
  return tones.map((tone) => {
    const w = 3 + (room * c[tone]) / total;
    const bar = {
      tone,
      count: c[tone],
      box: { x, y: box.y + BAR_PAD, z: box.z + box.h, w, d: box.d - 2 * BAR_PAD, h: BAR_GAP },
    };
    x += w + BAR_GAP;
    return bar;
  });
}

/** 포트 줄: 블록 앞 바닥에 왼쪽부터, 본딩은 구성 포트를 두르는 테두리 */
function portRow(n: MapNode, key: string, b: Box): NodePorts | null {
  const net = n.net;
  if (!net) {
    return null;
  }
  const ports = net.ports.slice(0, PORT_MAX).map((p, i): PortItem => ({
    key: `port:${n.id}/${p.name}`,
    name: p.name,
    node: key,
    index: i,
    box: {
      x: b.x + PORT_X + i * PORT_STEP,
      y: b.y + b.d + PORT_Y,
      z: b.z,
      w: PORT_W,
      d: PORT_D,
      h: PORT_H,
    },
    tone: p.health,
    bond: p.bond,
    fault: p.fault?.severity ?? null,
    rails: [],
  }));
  const bonds: BondFrame[] = [];
  for (const bond of net.bonds) {
    const members = ports.filter((p) => p.bond === bond.name);
    if (members.length === 0) {
      continue;
    }
    const first = members[0]!.box;
    const last = members[members.length - 1]!.box;
    bonds.push({
      name: bond.name,
      box: {
        x: first.x - 2,
        y: first.y - 2,
        z: b.z,
        w: last.x + PORT_W - first.x + 4,
        d: PORT_D + 4,
        h: 0,
      },
      tone: bond.health,
      fault: bond.fault?.severity ?? null,
    });
  }
  return { ports, bonds, more: Math.max(0, net.ports.length - PORT_MAX) };
}

/** 이 판 노드들이 쓰는 레일(모델 차례 — 어느 노드도 `absent`가 아닌 것) */
function slabRails(rails: readonly MapRail[], members: readonly MapNode[]): MapRail[] {
  const hosts = members.filter((m) => !m.witness);
  return rails.filter((r) => hosts.some((m) => (r.states.get(m.name) ?? "absent") !== "absent"));
}

/**
 * 네트워크 층의 포트 줄을 그리는가: 네트워크 레이어, 물리 관계를 읽은 노드, 요약 단계가 아님. 그리면 업링크 띠 대신이고,
 * 요약 단계에서는 지금 업링크 띠 하나로 접힌다(설계 §4.2).
 */
export function portRowShown(node: NodeItem, network: boolean, lod: Lod): boolean {
  return network && lod !== "summary" && (node.net?.ports.length ?? 0) > 0;
}

/** 레일 띠가 판 깊이에 더하는 양 */
export function railBand(count: number): number {
  return count > 0 ? RAIL_TOP + (count - 1) * RAIL_STEP + RAIL_D : 0;
}

/**
 * 레일 길이 있는 줄 앞 틈을 넓히는 양: 마지막 길과 다음 줄 블록(쌓인 타일 포함 — 화면에서 뒤 바닥을 `NODE_H` + 타일 높이만큼
 * 가린다) 사이가 4 넘게 남도록. `layers`는 다음 줄의 가장 높은 층 수.
 */
export function laneExtra(rails: number, layers: number): number {
  if (rails === 0) {
    return 0;
  }
  const hide = NODE_H + Math.max(0, TILE_H * layers - TILE_MARGIN);
  return Math.max(0, LANE_Y + (rails - 1) * LANE_S + hide + 4 - GAP - ROW_EXTRA * layers);
}

function nodeTags(n: MapNode): NodeTag[] {
  const tags: NodeTag[] = [];
  if (!n.online) {
    tags.push(n.standby ? "standby" : "offline");
  }
  if (n.frozen) {
    tags.push("frozen");
  }
  if (n.maintenance) {
    tags.push("maintenance");
  }
  if (n.maintenance && n.outgoing > 0) {
    tags.push("draining");
  }
  if (n.leader) {
    tags.push("leader");
  }
  if (n.alerts > 0) {
    tags.push("alerts");
  }
  if (n.allocatedPct !== null && n.allocatedPct > 100) {
    tags.push("overcommit");
  }
  if (isHardwareBad(n.hardware)) {
    tags.push("hardware");
  }
  if (n.fenceError !== null) {
    tags.push("fence");
  }
  if (n.pools.some((p) => !p.ready)) {
    tags.push("storage");
  }
  if (n.op) {
    tags.push("op");
  }
  return tags;
}

/** 모델 → 장면 */
export function layoutCluster(model: ClusterModel, opts: LayoutOptions = {}): MapScene {
  const by = opts.group ?? { kind: "zone" };
  const onNode = new Map<string, MapVm[]>();
  const incoming = new Map<string, MapVm[]>();
  const copies = new Map<string, MapVm[]>();
  const unplaced: MapVm[] = [];
  for (const vm of model.vms) {
    if (vm.copy) {
      copies.set(vm.copy, [...(copies.get(vm.copy) ?? []), vm]);
    }
    if (vm.node === null) {
      unplaced.push(vm);
      continue;
    }
    onNode.set(vm.node, [...(onNode.get(vm.node) ?? []), vm]);
    if (vm.migration) {
      incoming.set(vm.migration.to, [...(incoming.get(vm.migration.to) ?? []), vm]);
    }
  }

  // 노드마다 칸 계획(층 수가 줄 간격을 정한다)
  const open = opts.open ?? new Set<string>();
  const plans = new Map<string, NodePlan>();
  for (const n of model.nodes) {
    if (!n.witness) {
      plans.set(
        n.id,
        nodePlan(
          onNode.get(n.id) ?? [],
          n.hiddenVms,
          copies.get(n.id) ?? [],
          incoming.get(n.id) ?? [],
          MAX_CELLS,
          open.has(`node:${n.id}`),
        ),
      );
    }
  }
  const layersOf = (n: MapNode) => {
    const np = plans.get(n.id);
    return np && !np.dense ? Math.ceil(np.plan.length / PER_LAYER) : 1;
  };

  // 판 크기와 노드 자리(판 안 좌표)
  interface Placed {
    node: MapNode;
    row: number;
    col: number;
    x: number;
    y: number;
  }
  const allRails = opts.rails ? (model.rails ?? []) : [];
  const laid = buckets(model.nodes, by, model.name).map((b) => {
    const { rows, cols } = gridRows(b.members, by);
    const used = rows.length > 0 ? slabRails(allRails, b.members) : [];
    const shownRails = used.slice(0, RAIL_MAX);
    // 레일 길과 줄기는 줄이 둘 이상일 때만(한 줄이면 포트에서 레일로 곧장)
    const lanes = rows.length > 1 ? shownRails.length : 0;
    const witnesses = b.members.filter((n) => n.witness);
    const placed: Placed[] = [];
    let y = SLAB_PAD;
    rows.forEach((row, r) => {
      if (r > 0) {
        const layers = Math.max(0, ...row.map(layersOf));
        y += PITCH + ROW_EXTRA * layers + laneExtra(lanes, layers);
      }
      row.forEach((node, c) => placed.push({ node, row: r, col: c, x: SLAB_PAD + c * PITCH, y }));
    });
    witnesses.forEach((node, i) =>
      placed.push({ node, row: -1, col: i, x: SLAB_PAD + i * WITNESS_STEP, y: 6 }),
    );
    const gridRight = SLAB_PAD + cols * NODE + (cols - 1) * GAP;
    const w = Math.max(
      gridRight + SLAB_PAD + (lanes > 0 ? TRUNK_PAD + (lanes - 1) * LANE_S : 0),
      SLAB_PAD * 2 + witnesses.length * WITNESS_STEP - (WITNESS_STEP - WITNESS),
    );
    const d =
      rows.length > 0 ? y + NODE + railBand(shownRails.length) + SLAB_PAD : SLAB_PAD + WITNESS;
    return {
      bucket: b,
      placed,
      w,
      d,
      grid: y + NODE,
      front: rows.length - 1,
      trunk: lanes > 0 ? gridRight + TRUNK_PAD : null,
      rails: shownRails,
      railMore: used.length - shownRails.length,
    };
  });

  // 판 늘어놓기: 가로로, 한도(판 셋 또는 노드 24개 폭 중 작은 것, 가장 넓은 판보다는 크게)를 넘으면 다음 줄
  const widest = Math.max(0, ...laid.map((l) => l.w));
  const limit = Math.max(widest, Math.min(3 * widest + 2 * SLAB_GAP, ROW_LIMIT));
  const origins: { x: number; y: number }[] = [];
  let cx = 0;
  let cy = 0;
  let rowDepth = 0;
  for (const l of laid) {
    if (cx > 0 && cx + l.w > limit) {
      cx = 0;
      cy += rowDepth + SLAB_GAP;
      rowDepth = 0;
    }
    origins.push({ x: cx, y: cy });
    cx += l.w + SLAB_GAP;
    rowDepth = Math.max(rowDepth, l.d);
  }
  const frontY = laid.length > 0 ? cy + rowDepth + SLAB_GAP : 0;

  const slabs: SlabItem[] = [];
  const nodes: NodeItem[] = [];
  const wires: RailWire[] = [];
  let band = 0;
  laid.forEach((l, i) => {
    const o = origins[i]!;
    // 줄기가 있으면 레일은 제 줄기까지(계단 — 줄기가 앞 레일을 건너지 않음)
    const trunkX = (index: number) => (l.trunk === null ? null : o.x + l.trunk + index * LANE_S);
    const rails = l.rails.map((r, index): RailItem => ({
      key: `rail:${l.bucket.key}|${r.carrier}`,
      carrier: r.carrier,
      kind: r.kind,
      networks: r.networks.length,
      nets: r.networks,
      color: allRails.indexOf(r) % RAIL_COLORS,
      slab: l.bucket.key,
      index,
      box: {
        x: o.x + RAIL_INSET,
        y: o.y + l.grid + RAIL_TOP + index * RAIL_STEP,
        z: SLAB_H,
        w: l.trunk === null ? l.w - 2 * RAIL_INSET : trunkX(index)! + LANE_S / 2 - o.x - RAIL_INSET,
        d: RAIL_D,
        h: 0,
      },
      nodes: 0,
      down: 0,
      degraded: 0,
      unknown: 0,
    }));
    slabs.push({
      key: l.bucket.key,
      kind: l.bucket.kind,
      name: l.bucket.name,
      box: { x: o.x, y: o.y, z: 0, w: l.w, d: l.d, h: SLAB_H },
      count: l.bucket.members.length,
      rails,
      railMore: l.railMore,
    });
    // 띠: 증인 기둥(x로 늘어서 화면에서 이웃끼리 겹치므로 하나씩, 왼쪽부터) → col + row 차례
    const diag = (p: Placed) => (p.row < 0 ? p.col - WITNESS_BANDS : p.row + p.col);
    const order = [...l.placed].sort((a, b) => diag(a) - diag(b) || a.col - b.col);
    let last: number | null = null;
    for (const p of order) {
      if (last !== null && diag(p) !== last) {
        band += 1;
      }
      last = diag(p);
      const n = p.node;
      const box: Box = p.node.witness
        ? { x: o.x + p.x, y: o.y + p.y, z: SLAB_H, w: WITNESS, d: WITNESS, h: WITNESS_H }
        : { x: o.x + p.x, y: o.y + p.y, z: SLAB_H, w: NODE, d: NODE, h: NODE_H };
      const key = `node:${n.id}`;
      const np = plans.get(n.id);
      const top = box.z + box.h;
      const grid = !np
        ? null
        : np.dense
          ? denseGrid(
              key,
              {
                x: box.x + INSET,
                y: box.y + INSET,
                z: top,
                w: NODE - 2 * INSET,
                d: NODE - 2 * INSET,
              },
              np,
              !n.online,
            ).grid
          : makeGrid(
              key,
              { x: box.x + TILE_MARGIN, y: box.y + TILE_MARGIN, z: top },
              PER_ROW,
              PER_LAYER,
              np.plan,
              !n.online,
            );
      const c = counts(onNode.get(n.id) ?? []);
      const net = n.witness ? null : portRow(n, key, box);
      // 이 노드가 쓰는 레일(판 차례)과 그 레일로 가는 줄의 포트 — 먼저 포트마다 레일을 모아야 선이 제 줄무늬에서 나간다
      const used = n.witness
        ? []
        : l.rails.flatMap((r, ri) => {
            const tone = r.states.get(n.name) ?? "absent";
            if (tone === "absent") {
              return [];
            }
            const leaves = n.net?.carriers[r.carrier] ?? [];
            const on = net?.ports.filter((p) => leaves.includes(p.name)) ?? [];
            for (const p of on) {
              p.rails.push(rails[ri]!.key);
            }
            return [{ rail: rails[ri]!, ri, tone, port: on[0] ?? null }];
          });
      for (const { rail, ri, tone, port } of used) {
        rail.nodes += 1;
        rail.down += tone === "down" ? 1 : 0;
        rail.degraded += tone === "degraded" ? 1 : 0;
        rail.unknown += tone === "unknown" ? 1 : 0;
        // 포트 윗면을 레일마다 나눈 줄무늬의 가운데에서
        const x = port
          ? port.box.x + (PORT_W * (port.rails.indexOf(rail.key) + 0.5)) / port.rails.length
          : box.x + box.w / 2;
        const front = box.y + box.d;
        wires.push({
          rail: rail.key,
          node: key,
          port: port?.key ?? null,
          tone,
          color: rail.color,
          x,
          y: front + PORT_Y + PORT_D,
          lane: p.row === l.front ? null : front + LANE_Y + ri * LANE_S,
          trunk: trunkX(ri) ?? x,
          to: rail.box.y,
          z: SLAB_H,
        });
      }
      nodes.push({
        key,
        kind: n.witness ? "witness" : "node",
        id: n.id,
        name: n.name,
        slab: l.bucket.key,
        row: p.row,
        col: p.col,
        band,
        box,
        heat: n.witness ? "unknown" : heatTone(n.load),
        tags: nodeTags(n),
        counts: c,
        copies: copies.get(n.id)?.length ?? 0,
        grid,
        bars: n.witness ? [] : bars(box, c),
        stack: (grid?.layers ?? 0) * (grid?.h ?? 0),
        layers: {
          pools: n.pools,
          sharedDown: n.sharedDown,
          uplink: n.uplink,
          gateway: n.gateway,
          fencing: n.fencing,
          fenceError: n.fenceError,
          net: n.net,
        },
        net,
      });
    }
    if (order.length > 0) {
      band += 1;
    }
  });

  if (unplaced.length > 0) {
    // 노드 블록 한 변 안에 촘촘히(많으면 꺼진 VM을 접음)
    const np = nodePlan(unplaced, 0, [], [], PER_LAYER, open.has("unplaced"));
    const inner = NODE - 2 * TRAY_PAD;
    const fitted = denseGrid(
      "unplaced",
      { x: TRAY_PAD, y: frontY + TRAY_PAD, z: SLAB_H, w: inner, d: inner },
      { ...np, dense: true },
      false,
    );
    const box: Box = {
      x: 0,
      y: frontY,
      z: 0,
      w: TRAY_PAD * 2 + fitted.w,
      d: TRAY_PAD * 2 + fitted.d,
      h: SLAB_H,
    };
    slabs.push({
      key: "slab:~unplaced",
      kind: "unplaced",
      name: null,
      box,
      count: unplaced.length,
      rails: [],
      railMore: 0,
    });
    const grid = fitted.grid;
    nodes.push({
      key: "unplaced",
      kind: "unplaced",
      id: "",
      name: "",
      slab: "slab:~unplaced",
      row: 0,
      col: 0,
      band,
      box,
      heat: "unknown",
      tags: [],
      counts: counts(unplaced),
      copies: 0,
      grid,
      bars: [],
      stack: grid.h,
      layers: null,
      net: null,
    });
    band += 1;
  }

  const byKey = new Map(nodes.map((n) => [n.key, n]));
  const tiles = new Map<string, { node: NodeItem; cell: TileCell }>();
  for (const n of nodes) {
    for (const cell of n.grid?.cells ?? []) {
      tiles.set(cell.key, { node: n, cell });
    }
  }

  const links = migrationLinks(model, byKey);
  const ports = new Map<string, PortItem>();
  for (const n of nodes) {
    for (const p of n.net?.ports ?? []) {
      ports.set(p.key, p);
    }
  }
  return {
    slabs,
    nodes,
    links,
    bounds: sceneBounds(slabs, nodes, links),
    bands: band,
    byKey,
    tiles,
    shared: model.shared ?? [],
    ports,
    rails: new Map(slabs.flatMap((s) => s.rails.map((r) => [r.key, r] as const))),
    wires,
  };
}

/** 노드 위(쌓인 타일 꼭대기)의 가운데 — 화살표의 끝 */
export function nodeTop(n: NodeItem): Point {
  return topCenter({ ...n.box, h: n.box.h + n.stack });
}

/**
 * 마이그레이션·추천 화살표(§8): 원본 노드 위 가운데 → 대상 노드 위 가운데의 휜 선, 높이는 두 점 거리의 0.3배. 모델이 이미
 * 같은 VM에 하나만 두었다(진행 중이 이김).
 */
export function migrationLinks(
  model: ClusterModel,
  byKey: ReadonlyMap<string, NodeItem>,
): MapLink[] {
  const out: MapLink[] = [];
  for (const m of model.moves) {
    const a = byKey.get(`node:${m.from}`);
    const b = byKey.get(`node:${m.to}`);
    if (!a || !b || a === b) {
      continue;
    }
    const from = nodeTop(a);
    const to = nodeTop(b);
    out.push({
      key: m.key,
      kind: m.kind,
      vm: m.vm,
      vmName: m.vmName,
      ends: [a.key, b.key],
      from,
      to,
      lift: Math.round(Math.hypot(to.x - from.x, to.y - from.y) * 0.3),
      progress: m.progress,
      stage: m.stage,
      task: m.task,
      recommendation: m.recommendation,
    });
  }
  return out;
}

function sceneBounds(
  slabs: readonly SlabItem[],
  nodes: readonly NodeItem[],
  links: readonly MapLink[],
): MapScene["bounds"] {
  const b = { minX: Infinity, minY: Infinity, maxX: -Infinity, maxY: -Infinity };
  const add = (r: { minX: number; minY: number; maxX: number; maxY: number }) => {
    b.minX = Math.min(b.minX, r.minX);
    b.minY = Math.min(b.minY, r.minY);
    b.maxX = Math.max(b.maxX, r.maxX);
    b.maxY = Math.max(b.maxY, r.maxY);
  };
  for (const s of slabs) {
    add(boxBounds(s.box));
    // 레일 이름은 레일 왼쪽 끝 바깥에 끝을 맞춘 글(`netUi.tsx`) — 글 너비 몫을 둔다
    for (const r of s.rails) {
      const a = iso(r.box.x, r.box.y, r.box.z);
      add({ minX: a.x - RAIL_LABEL, minY: a.y, maxX: a.x, maxY: a.y });
    }
  }
  for (const n of nodes) {
    const tall = Math.max(n.stack, ...n.bars.map((bar) => bar.box.h));
    add(boxBounds({ ...n.box, h: n.box.h + tall + TAG_RISE }));
  }
  for (const l of links) {
    // 2차 곡선의 꼭대기는 조절점의 반 높이
    const top = Math.min(l.from.y, l.to.y, (l.from.y + l.to.y) / 2 - l.lift / 2);
    add({
      minX: Math.min(l.from.x, l.to.x),
      minY: top,
      maxX: Math.max(l.from.x, l.to.x),
      maxY: top,
    });
  }
  if (!Number.isFinite(b.minX)) {
    const o = iso(0, 0, 0);
    return { minX: o.x, minY: o.y, maxX: o.x, maxY: o.y };
  }
  return b;
}

/** 판 차례(장면의 판 목록 차례) */
function slabIndex(scene: MapScene): Map<string, number> {
  return new Map(scene.slabs.map((s, i) => [s.key, i]));
}

/** 읽는 차례: 판 → 줄(증인 −1 먼저) → 열. 목록 보기의 노드 차례다. */
export function readingOrder(scene: MapScene): NodeItem[] {
  const slab = slabIndex(scene);
  return [...scene.nodes].sort(
    (a, b) => slab.get(a.slab)! - slab.get(b.slab)! || a.row - b.row || a.col - b.col,
  );
}
