// 네트워크 층의 합친 경로(계획 75 §4.2, 계획 134): 레일 띠, 포트 → 레일 선, 포트 줄(본딩 테두리·면·레일 줄무늬·빗금·×·장애
// 표시)을 색·면마다 `<path>` 하나로. 그림 쪽(`netUi.tsx`)과 원소 셈(`paths.ts`의 `elementCount`)이 함께 쓴다. 네트워크
// 레이어를 켰을 때만 부른다.
import {
  type Box,
  boxesPath,
  boxFace,
  crossPath,
  facesPath,
  iso,
  round,
} from "@/components/iso/iso";
import type { MapScene, NodeItem, RailWire } from "@/clusterMap/layout";
import type { Lod } from "@/clusterMap/lod";
import type { LinkTone } from "@/clusterMap/network";

/** 네트워크 층의 합친 경로 하나 */
export interface NetPiece {
  key: string;
  /**
   * `rail` 레일 띠(레일 색마다), `casing` 선 둘레의 바탕색 테두리(선이 띠·다른 선을 건널 때 위로 보이게), `bus` 레일 길·줄기
   * (레일 색마다 — 여러 노드가 함께 씀), `stub` 포트 → 길·레일 토막(레일 색 × 상태마다 — 저하는 점선, 모름은 잔 점선, 끊김은
   * 가운데가 빔), `wireCross` 끊긴 토막의 ×, `joint` 이음 점(토막이 길·레일에 닿는 곳, 줄기가 레일에 닿는 곳), `ring` 밝힌
   * 포트 둘레, `bond` 본딩 테두리(상태 색마다), `side`·`top` 포트 면(상태 색마다 — 레일을 실은 포트의 윗면은 `stripe`),
   * `stripe` 포트 윗면의 레일 줄무늬(레일 색마다), `shade` 포트 오른쪽 면 그늘, `hatch` 저하 포트 윗면 빗금, `cross` 끊긴
   * 포트 윗면 ×, `fault` 장애 포트·본딩 위의 작은 표시
   */
  kind:
    | "rail"
    | "casing"
    | "bus"
    | "stub"
    | "wireCross"
    | "joint"
    | "ring"
    | "bond"
    | "side"
    | "top"
    | "stripe"
    | "shade"
    | "hatch"
    | "cross"
    | "fault";
  /** 상태(토막·포트 면·본딩, 모름은 토막·포트만) */
  tone: LinkTone | "unknown" | null;
  /** 레일 색 번호(레일 띠·길·토막·이음 점·줄무늬) */
  color: number | null;
  d: string;
  parts: number;
}

const LINK_TONES: readonly LinkTone[] = ["up", "degraded", "down"];
const WIRE_TONES: readonly (LinkTone | "unknown")[] = [...LINK_TONES, "unknown"];

/**
 * 포트·본딩 테두리의 상태 색과 레일 색(`colors.ts`의 `UPLINK_COLOR`·`RAIL_COLORS`와 같은 값 — 시험이 본다). 이 파일과 그림
 * 조각(`netUi.tsx`)은 지도 조각의 모듈을 실행 때 읽지 않는다: 읽으면 rolldown이 둘이 함께 쓰는 모듈을 공유 조각으로 떼어
 * 지도를 열 때 조각이 하나 더 온다.
 */
export const NET_COLOR: Record<LinkTone | "unknown", string> = {
  up: "var(--success)",
  degraded: "var(--warning)",
  down: "var(--danger)",
  unknown: "var(--muted-foreground)",
};
export const NET_RAILS: readonly string[] = Array.from(
  { length: 8 },
  (_, i) => `var(--rail-${i + 1})`,
);

/**
 * 모든 선을 늘 그리는 한도(계획 134): 선이 이보다 많으면 레일 띠·포트 줄무늬만 그리고, 선은 가리키거나 고른 레일·포트·노드의
 * 것만 그린다. 요약 단계에는 선이 없다.
 */
export const WIRE_ALL = 32;

export function wiresShown(scene: MapScene, lod: Lod): boolean {
  return lod !== "summary" && scene.wires.length <= WIRE_ALL;
}

/** 포트 줄을 그리는가(`layout.ts`의 `portRowShown`과 같은 셈 — 네트워크 레이어를 켰을 때) */
const rowShown = (n: NodeItem, lod: Lod) => lod !== "summary" && (n.net?.ports.length ?? 0) > 0;
/** 끊긴 토막: 끝 앞 `CUT_AT`(짧으면 가운데)에서 `CUT_GAP`만큼 비우고 그 가운데 × */
const CUT_AT = 14;
const CUT_GAP = 8;
const CUT_X = 3;
const JOINT_R = 2.2;

const at = (x: number, y: number, z: number) => {
  const p = iso(x, y, z);
  return `${round(p.x)},${round(p.y)}`;
};

/** 바닥 위 세계 선분 [x1, y1, x2, y2] */
export type Seg = readonly [number, number, number, number];

/**
 * 선들의 세계 꼴(계획 134): 토막(포트 앞 → 길 또는 레일, 세계 y를 따라), 버스(레일마다 줄 앞 길 — 그 길의 가장 왼쪽 토막부터
 * 줄기까지 — 와 줄기 — 가장 뒤 길부터 레일까지), 이음 점. 여러 노드가 같은 레일 길·줄기를 함께 쓴다(겹쳐 그리지 않음).
 */
export function wireGeometry(wires: readonly RailWire[]) {
  const stubs = wires.map((w) => ({ w, seg: [w.x, w.y, w.x, w.lane ?? w.to] as Seg }));
  const joints = wires.map((w) => ({ color: w.color, x: w.x, y: w.lane ?? w.to }));
  const bus: { color: number; seg: Seg }[] = [];
  const byRail = new Map<string, RailWire[]>();
  for (const w of wires) {
    if (w.lane !== null) {
      byRail.set(w.rail, [...(byRail.get(w.rail) ?? []), w]);
    }
  }
  for (const list of byRail.values()) {
    const { trunk, to, color } = list[0]!;
    const lanes = new Map<number, number>();
    for (const w of list) {
      lanes.set(w.lane!, Math.min(w.x, lanes.get(w.lane!) ?? Infinity));
    }
    for (const [y, x] of lanes) {
      bus.push({ color, seg: [x, y, trunk, y] });
    }
    bus.push({ color, seg: [trunk, Math.min(...lanes.keys()), trunk, to] });
    joints.push({ color, x: trunk, y: to });
  }
  return { stubs, bus, joints };
}

const segPath = (s: Seg, z: number) => `M${at(s[0], s[1], z)}L${at(s[2], s[3], z)}`;

/** 끊긴 토막의 틈 가운데(세계 y)와 틈 */
function cutOf(s: Seg): { c: number; gap: number } {
  const len = s[3] - s[1];
  return len > 2 * CUT_AT
    ? { c: s[3] - CUT_AT, gap: CUT_GAP }
    : { c: s[1] + len / 2, gap: Math.min(CUT_GAP, len / 2) };
}

function stubPath(s: Seg, tone: RailWire["tone"], z: number): string {
  if (tone !== "down") {
    return segPath(s, z);
  }
  const { c, gap } = cutOf(s);
  return segPath([s[0], s[1], s[0], c - gap / 2], z) + segPath([s[0], c + gap / 2, s[0], s[3]], z);
}

function stubCross(s: Seg, z: number): string {
  const c = iso(s[0], cutOf(s).c, z);
  const p = (dx: number, dy: number) => `${round(c.x + dx)},${round(c.y + dy)}`;
  return `M${p(-CUT_X, -CUT_X)}L${p(CUT_X, CUT_X)}M${p(CUT_X, -CUT_X)}L${p(-CUT_X, CUT_X)}`;
}

function dot(x: number, y: number, z: number): string {
  const c = iso(x, y, z);
  const r = JOINT_R;
  return `M${round(c.x - r)},${round(c.y)}a${r},${r} 0 1,0 ${2 * r},0a${r},${r} 0 1,0 ${-2 * r},0`;
}

/** 선들의 경로 조각(테두리 → 버스 → 토막 → × → 이음 점) — 늘 그리는 선과 밝힌 선이 같이 쓴다 */
export function wirePieces(wires: readonly RailWire[], tag: string): NetPiece[] {
  if (wires.length === 0) {
    return [];
  }
  const z = wires[0]!.z;
  const g = wireGeometry(wires);
  const colors = [...new Set(wires.map((w) => w.color))].sort((a, b) => a - b);
  const segs = [...g.bus.map((b) => b.seg), ...g.stubs.map((s) => s.seg)];
  const out: NetPiece[] = [
    {
      key: `${tag}casing`,
      kind: "casing",
      tone: null,
      color: null,
      d: segs.map((s) => segPath(s, z)).join(""),
      parts: segs.length,
    },
  ];
  for (const color of colors) {
    const bus = g.bus.filter((b) => b.color === color);
    if (bus.length > 0) {
      out.push({
        key: `${tag}bus:${color}`,
        kind: "bus",
        tone: null,
        color,
        d: bus.map((b) => segPath(b.seg, z)).join(""),
        parts: bus.length,
      });
    }
    for (const tone of WIRE_TONES) {
      const list = g.stubs.filter((s) => s.w.color === color && s.w.tone === tone);
      if (list.length > 0) {
        out.push({
          key: `${tag}stub:${color}:${tone}`,
          kind: "stub",
          tone,
          color,
          d: list.map((s) => stubPath(s.seg, tone, z)).join(""),
          parts: list.length,
        });
      }
    }
  }
  const cut = g.stubs.filter((s) => s.w.tone === "down");
  if (cut.length > 0) {
    out.push({
      key: `${tag}cross`,
      kind: "wireCross",
      tone: "down",
      color: null,
      d: cut.map((s) => stubCross(s.seg, z)).join(""),
      parts: cut.length,
    });
  }
  for (const color of colors) {
    const list = g.joints.filter((j) => j.color === color);
    out.push({
      key: `${tag}joint:${color}`,
      kind: "joint",
      tone: null,
      color,
      d: list.map((j) => dot(j.x, j.y, z)).join(""),
      parts: list.length,
    });
  }
  return out;
}

/**
 * 밝힌 것(레일 → 모든 판의 같은 레일, 포트 → 그 포트, 노드 → 그 노드)의 선과 그 선이 나가는 포트(레일이면 그 레일을 실은 모든
 * 포트)의 둘레. 밝힌 것이 네트워크와 상관없으면 빈 목록.
 */
export function litPieces(scene: MapScene, lit: string | null, lod: Lod): NetPiece[] {
  if (lit === null || lod === "summary") {
    return [];
  }
  const carrier = scene.rails.get(lit)?.carrier;
  const on = (key: string) => scene.rails.get(key)?.carrier === carrier;
  const wires = scene.wires.filter((w) =>
    carrier !== undefined ? on(w.rail) : w.port === lit || w.node === lit,
  );
  const out = wirePieces(wires, "lit:");
  const ports =
    carrier !== undefined
      ? [...scene.ports.values()].filter((p) => p.rails.some(on))
      : [...new Set(wires.map((w) => w.port))].flatMap((k) => (k ? [scene.ports.get(k)!] : []));
  if (ports.length > 0) {
    out.push({
      key: "lit:ring",
      kind: "ring",
      tone: null,
      color: null,
      d: boxesPath(
        ports.map((p) => p.box),
        "top",
      ),
      parts: ports.length,
    });
  }
  return out;
}

/** 장애 표시: 포트(본딩) 윗면 가운데 위 10에 아래를 가리키는 작은 세모 */
function faultMark(box: { x: number; y: number; z: number; w: number; d: number; h: number }) {
  const c = iso(box.x + box.w / 2, box.y + box.d / 2, box.z + box.h + 10);
  return `M${round(c.x - 4)},${round(c.y - 6)}L${round(c.x + 4)},${round(c.y - 6)}L${round(c.x)},${round(c.y)}Z`;
}

/**
 * 네트워크 층의 경로(색·면마다 하나 — 노드 수와 상관없이 많아야 마흔 남짓): 레일 띠(색마다), 선(`wiresShown`일 때 — 테두리·
 * 버스·토막·×·이음 점), 그리고 요약이 아니면 포트 줄(본딩 테두리·포트 면·그늘·줄무늬·빗금·×·장애 표시). 모두 바닥 높이라
 * 판 바로 뒤에 한꺼번에 그린다(`layout.ts`).
 */
export function netPaths(scene: MapScene, lod: Lod): NetPiece[] {
  const out: NetPiece[] = [];
  const rails = [...scene.rails.values()];
  for (const color of [...new Set(rails.map((r) => r.color))].sort((a, b) => a - b)) {
    const list = rails.filter((r) => r.color === color);
    out.push({
      key: `net:rail:${color}`,
      kind: "rail",
      tone: null,
      color,
      d: boxesPath(
        list.map((r) => r.box),
        "top",
      ),
      parts: list.length,
    });
  }
  if (wiresShown(scene, lod)) {
    out.push(...wirePieces(scene.wires, "net:"));
  }
  const rows = scene.nodes.filter((n) => rowShown(n, lod));
  if (rows.length === 0) {
    return out;
  }
  const bonds = rows.flatMap((n) => n.net!.bonds);
  const ports = rows.flatMap((n) => n.net!.ports);
  for (const tone of LINK_TONES) {
    const list = bonds.filter((b) => b.tone === tone);
    if (list.length > 0) {
      out.push({
        key: `net:bond:${tone}`,
        kind: "bond",
        tone,
        color: null,
        d: boxesPath(
          list.map((b) => b.box),
          "top",
        ),
        parts: list.length,
      });
    }
  }
  for (const tone of WIRE_TONES) {
    const list = ports.filter((p) => p.tone === tone);
    if (list.length > 0) {
      out.push({
        key: `net:side:${tone}`,
        kind: "side",
        tone,
        color: null,
        d: facesPath(list.flatMap((p) => [boxFace(p.box, "left"), boxFace(p.box, "right")])),
        parts: list.length * 2,
      });
    }
  }
  out.push({
    key: "net:shade",
    kind: "shade",
    tone: null,
    color: null,
    d: boxesPath(
      ports.map((p) => p.box),
      "right",
    ),
    parts: ports.length,
  });
  for (const tone of WIRE_TONES) {
    const list = ports.filter((p) => p.tone === tone && p.rails.length === 0);
    if (list.length > 0) {
      out.push({
        key: `net:top:${tone}`,
        kind: "top",
        tone,
        color: null,
        d: boxesPath(
          list.map((p) => p.box),
          "top",
        ),
        parts: list.length,
      });
    }
  }
  // 레일 줄무늬: 레일을 실은 포트의 윗면을 레일 수로 나눠 레일 색으로(선이 각 줄무늬 가운데에서 나간다)
  const stripes = new Map<number, Box[]>();
  for (const p of ports) {
    const w = p.box.w / p.rails.length;
    p.rails.forEach((key, i) => {
      const color = scene.rails.get(key)?.color ?? 0;
      stripes.set(color, [...(stripes.get(color) ?? []), { ...p.box, x: p.box.x + i * w, w }]);
    });
  }
  for (const [color, boxes] of [...stripes].sort((a, b) => a[0] - b[0])) {
    out.push({
      key: `net:stripe:${color}`,
      kind: "stripe",
      tone: null,
      color,
      d: boxesPath(boxes, "top"),
      parts: boxes.length,
    });
  }
  const degraded = ports.filter((p) => p.tone === "degraded");
  if (degraded.length > 0) {
    out.push({
      key: "net:hatch",
      kind: "hatch",
      tone: "degraded",
      color: null,
      d: boxesPath(
        degraded.map((p) => p.box),
        "top",
      ),
      parts: degraded.length,
    });
  }
  const down = ports.filter((p) => p.tone === "down");
  if (down.length > 0) {
    out.push({
      key: "net:cross",
      kind: "cross",
      tone: "down",
      color: null,
      d: down.map((p) => crossPath(boxFace(p.box, "top"))).join(" "),
      parts: down.length,
    });
  }
  const faulted = [
    ...ports.filter((p) => p.fault !== null).map((p) => p.box),
    ...bonds.filter((b) => b.fault !== null).map((b) => b.box),
  ];
  if (faulted.length > 0) {
    out.push({
      key: "net:fault",
      kind: "fault",
      tone: "down",
      color: null,
      d: faulted.map(faultMark).join(""),
      parts: faulted.length,
    });
  }
  return out;
}

/**
 * 네트워크 층의 원소 수(`netUi.tsx`가 그리는 것과 같은 셈 — 아무것도 밝히지 않았을 때): 경로 조각마다 하나, 레일마다 이름 글,
 * 판마다 "+n 레일" 글, 포트 줄을 그린 노드마다 "+n 포트" 글, 그리고 조각이 있으면 묶음 둘(흐리게 할 바닥 조각들·밝힌 선).
 */
export function netElements(scene: MapScene, lod: Lod): number {
  const pieces = netPaths(scene, lod).length;
  let n = pieces + (pieces > 0 ? 2 : 0) + scene.rails.size;
  n += scene.slabs.filter((s) => s.railMore > 0).length;
  n += scene.nodes.filter((x) => rowShown(x, lod) && x.net!.more > 0).length;
  return n;
}
