import { memo, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { itemLabels } from "@/topology/labels";
import { Shape, type ShapeHandlers, TONE_COLOR } from "@/topology/shapes";
import type { Topology, TopoRouter } from "@/topology/topology";
import {
  focusOf,
  type FocusTarget,
  layoutVertical,
  neighbor,
  related,
  type VItem,
  type VLink,
  type VScene,
} from "@/topology/vertical";

/** 밝힌 원소·선만 진하게, 나머지는 옅게 — 원소를 다시 그리지 않고 `<style>` 한 줄만 바꾼다(리뷰 1 I5). */
function glowStyle(svg: string, glow: ReadonlySet<string> | null): string {
  if (!glow) {
    return "";
  }
  const keys = [...glow];
  const items = keys.map((k) => `#${svg} g[data-key="${k}"]`).join(",");
  const links = keys.map((k) => `#${svg} g[data-link="${k}"]`).join(",");
  return (
    `#${svg} g[data-key]{opacity:.25}#${svg} g[data-link]{opacity:.12}` +
    `${items}{opacity:1}` +
    (links ? `${links}{opacity:1}` : "")
  );
}

/** 같은 초점 대상인가 */
const sameTarget = (a: FocusTarget | null, b: FocusTarget | null | undefined) =>
  !!a && !!b && a.kind === b.kind && a.id === b.id;

const path = (points: VLink["points"]) => `M${points.map((p) => p.join(",")).join("L")}`;

/**
 * 세로 층 토폴로지(SVG 하나, 설계 2026-11-30): 폭은 담는 상자에 맞추고 높이는 그림만큼 — 페이지가 세로로 스크롤한다.
 * 원소마다 `role="button"`, 탭 차례는 하나(로빙)이고 화살표가 이웃으로 옮긴다. 가리키거나 초점이 간 원소와 이어진 길을
 * 밝힌다. "VM N대 더"·"접기"는 그 네트워크를 펼치고 접는다. 라우터 옆 단추는 그 라우터 묶음을 펼치고 접는다(계획 132 — 고른
 * 것은 라우터 id로 기억해 새로 읽어도 그대로). F 키·과녁 표시는 그 항목 중심으로 보기(`onCenter`), Esc는 전체로(`onBack`).
 */
export function VerticalScene({
  graph,
  hideSimple,
  hideVms,
  onOpen,
  onCenter,
  onBack,
  autoFold = true,
  routersFrom,
  landing,
  centeredOn,
}: {
  graph: Topology;
  hideSimple: boolean;
  hideVms: boolean;
  onOpen(item: VItem): void;
  onCenter?(item: VItem): void;
  onBack?(): void;
  /** 라우터 아래 네트워크가 많으면 라우터 묶음을 처음부터 접고, 사용자가 고른 접기를 쓴다(초점 보기는 끔) */
  autoFold?: boolean;
  /** "라우터 N개" 꼬리표를 셀 라우터 */
  routersFrom?: readonly TopoRouter[];
  /** 초점을 옮길 원소의 리소스 id(초점 보기 들어가기·나오기 — 새 객체일 때 한 번) */
  landing?: { id: string } | null;
  /** 지금 초점 보기의 대상 — 그것에는 과녁 표시·F가 없다(눌러도 그대로) */
  centeredOn?: FocusTarget | null;
}) {
  const { t } = useTranslation();
  const svgId = `${useId().replace(/:/g, "")}-vtopo`;
  const box = useRef<HTMLDivElement>(null);
  const svg = useRef<SVGSVGElement>(null);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) {
      return;
    }
    // 8px 단위로 — 창 크기를 끌 때 픽셀마다 다시 배치하지 않는다
    const measure = () => setWidth(Math.floor(el.clientWidth / 8) * 8);
    measure();
    if (typeof ResizeObserver === "undefined") {
      return;
    }
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  // 라우터 묶음 접기: 전체 그림과 초점 보기가 따로 기억한다(전체에서 접은 라우터가 초점 보기에서 접혀 나오지 않게)
  const [allFolds, setAllFolds] = useState<ReadonlyMap<string, boolean>>(() => new Map());
  const [focusFolds, setFocusFolds] = useState<ReadonlyMap<string, boolean>>(() => new Map());
  const folds = autoFold ? allFolds : focusFolds;
  const scene = useMemo(
    () =>
      layoutVertical(graph, {
        width: width || 960,
        hideSimple,
        hideVms,
        expanded,
        autoFold,
        folds,
        routersFrom,
      }),
    [graph, width, hideSimple, hideVms, expanded, autoFold, folds, routersFrom],
  );
  const labels = useMemo(() => itemLabels(t, graph, scene), [t, graph, scene]);
  const [active, setActive] = useState<string | null>(null);
  const [lit, setLit] = useState<string | null>(null);
  // 펼치기·접기 뒤 초점을 옮길 곳(펼치면 "더" 카드 자리의 VM, 접으면 "더" 카드)
  const refocus = useRef<{ x: number; y: number } | { key: string } | null>(null);
  const current =
    active && scene.items.some((it) => it.key === active) ? active : scene.items[0]?.key;
  const glow = useMemo(
    () => (lit && scene.items.some((it) => it.key === lit) ? related(scene, lit) : null),
    [scene, lit],
  );

  const focusKey = (key: string) => {
    const el = svg.current?.querySelector<SVGGElement>(`[data-key="${key}"]`);
    el?.focus();
    el?.scrollIntoView?.({ block: "nearest" });
  };
  useLayoutEffect(() => {
    const want = refocus.current;
    if (!want) {
      return;
    }
    refocus.current = null;
    const to =
      "key" in want
        ? scene.items.find((it) => it.key === want.key)
        : scene.items.find((it) => it.x === want.x && it.y === want.y);
    // 초점이 가면 원소의 onFocus가 지금 원소(탭 차례)를 바꾼다
    if (to) {
      focusKey(to.key);
    }
  }, [scene]);
  // 초점 보기로 들어가거나 나온 뒤 그 항목으로(한 번 — 새로 읽어도 다시 빼앗지 않는다). 접힌 묶음 안이라 없으면 탭 차례의 원소로.
  const landed = useRef<{ id: string } | null>(null);
  useLayoutEffect(() => {
    if (!landing || landed.current === landing) {
      return;
    }
    landed.current = landing;
    const to =
      scene.items.find((it) => it.id === landing.id && it.kind !== "group" && it.kind !== "more") ??
      scene.items[0];
    if (to) {
      focusKey(to.key);
    }
  }, [scene, landing]);

  // 원소의 손잡이는 열쇠만 받는 한 벌(바뀌지 않음) — 지금 장면·`onOpen`은 참조로 읽는다.
  const setFolds = autoFold ? setAllFolds : setFocusFolds;
  const latest = useRef({ scene, onOpen, onCenter, onBack, setFolds });
  useLayoutEffect(() => {
    latest.current = { scene, onOpen, onCenter, onBack, setFolds };
  });
  const handlers: ShapeHandlers = useMemo(
    () => ({
      open(key) {
        const item = latest.current.scene.items.find((it) => it.key === key);
        if (!item) {
          return;
        }
        if (item.kind === "more" || item.kind === "fold") {
          const more = item.kind === "more";
          setExpanded((was) => {
            const next = new Set(was);
            if (more) {
              next.add(item.id);
            } else {
              next.delete(item.id);
            }
            return next;
          });
          refocus.current = more ? { x: item.x, y: item.y } : { key: `more:${item.id}` };
          return;
        }
        if (item.kind === "group") {
          latest.current.setFolds((was) => new Map(was).set(item.id, !item.folded));
          refocus.current = { key: item.key };
          return;
        }
        latest.current.onOpen(item);
      },
      center(key) {
        const item = latest.current.scene.items.find((it) => it.key === key);
        if (item && latest.current.onCenter) {
          latest.current.onCenter(item);
        }
      },
      back() {
        latest.current.onBack?.();
      },
      light(key, on) {
        setLit((was) => (on ? key : was === key ? null : was));
      },
      focus(key) {
        setActive(key);
      },
      move(key, dir) {
        const next = neighbor(latest.current.scene.items, key, dir);
        if (next) {
          setActive(next);
          setLit(next);
          focusKey(next);
        }
      },
    }),
    [],
  );

  return (
    <div ref={box} className="w-full rounded-lg border bg-card">
      <svg
        ref={svg}
        id={svgId}
        role="group"
        aria-label={t("topology.pictureLabel")}
        width="100%"
        height={scene.height}
        viewBox={`0 0 ${scene.width} ${scene.height}`}
        className="block select-none"
      >
        <style>{glowStyle(svgId, glow)}</style>
        {scene.captions.map((c) => (
          <text
            key={c.key}
            x={c.x}
            y={c.y}
            className="fill-muted-foreground font-semibold tracking-wide"
            style={{ fontSize: 11 }}
          >
            {t(`topology.caption.${c.key}`)}
          </text>
        ))}
        <Links scene={scene} />
        {scene.items.map((it) => (
          <Shape
            key={it.key}
            item={it}
            label={labels.get(it.key) ?? it.label}
            active={current === it.key}
            handlers={handlers}
            center={!!onCenter && !sameTarget(focusOf(it), centeredOn)}
          />
        ))}
      </svg>
    </div>
  );
}

/** 선(장면이 바뀔 때만 다시 그림). 업링크 가로선은 배경색 테두리를 둘러 다른 레인을 "건너뛴다". */
const Links = memo(function Links({ scene }: { scene: VScene }) {
  return (
    <g aria-hidden>
      {scene.links.map((l) => {
        const nic = l.kind === "nic";
        const stroke = {
          fill: "none",
          stroke: TONE_COLOR[l.tone],
          strokeWidth: nic ? 1.25 : 2,
          strokeLinejoin: "round" as const,
          opacity: nic ? 0.75 : 1,
        };
        return (
          <g key={l.key} data-link={l.key} className="motion-safe:transition-opacity">
            {nic ? (
              // 열의 등뼈(세로)는 여러 카드가 함께 쓰므로 중립 색, 카드로 들어가는 가로 토막만 카드 색·점선
              <>
                <path d={path(l.points.slice(0, -1))} {...stroke} stroke={TONE_COLOR.link} />
                <path
                  d={path(l.points.slice(-2))}
                  {...stroke}
                  strokeWidth={2}
                  opacity={1}
                  strokeDasharray={l.dashed ? "3 3" : undefined}
                />
              </>
            ) : (
              <path d={path(l.points)} {...stroke} strokeDasharray={l.dashed ? "4 3" : undefined} />
            )}
          </g>
        );
      })}
      {scene.links
        .filter((l) => l.kind === "uplink")
        .map((l) => (
          <g key={`hop:${l.key}`} data-link={l.key} className="motion-safe:transition-opacity">
            <path
              d={path([[l.points.at(-2)![0] + 5, l.points.at(-2)![1]], l.points.at(-1)!])}
              fill="none"
              stroke="var(--card)"
              strokeWidth={6}
            />
            <path
              d={path(l.points.slice(-2))}
              fill="none"
              stroke={TONE_COLOR[l.tone]}
              strokeWidth={2}
            />
          </g>
        ))}
    </g>
  );
});
