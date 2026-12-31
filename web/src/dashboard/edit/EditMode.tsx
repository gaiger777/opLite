// 대시보드에서 바로 편집(옛 "화면 구성" 서랍을 대신함): 머리의 얇은 도구 줄(프리셋·기본값으로·위젯 추가·취소·완료)과 가운데
// 화면의 편집 캔버스. 카드마다 손잡이(끌기 — 마우스·펜은 끌고, 터치는 길게 누르고, 키보드는 Space로 들고 화살표·Space·Esc)·
// 위·아래·열 바꾸기·숨기기 단추가 있고, 열 끝의 점선 칸에서 숨긴 위젯을 다시 켠다. 끌기는 `dnd` 틀을 쓴다 — 놓을 자리는
// 포인터 자리에서 바로 계산하고(`locate`) 그 자리에 놓을 칸(빈 자리)을 보인다.
//
// 저장: 오늘처럼 바꾸는 즉시 저장한다(`DashboardPage`가 `{user}.home.layout`에 쓴다). "취소"는 편집에 들어올 때의 배치를
// 다시 써 되돌리고, "완료"는 그대로 나온다. 편집 중에 다른 화면으로 가도 바꾼 것은 남는다(옛 서랍과 같음).
//
// 위젯은 편집 중에도 제 자료를 그대로 그린다 — 편집 모드는 자료를 더 읽지 않는다. 끄는 동안 위젯 본문은 다시 그리지 않는다
// (본문 원소는 `EditCanvas`가 만들고 끌기 상태를 읽는 `Board`·`Card`는 그 원소를 그대로 넘긴다).
import { cn } from "cn";
import {
  ArrowDown,
  ArrowUp,
  EyeOff,
  GripVertical,
  PanelLeft,
  PanelRight,
  Plus,
  RotateCcw,
} from "lucide-react";
import {
  Fragment,
  type ReactElement,
  type ReactNode,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { useTranslation } from "react-i18next";

import { useSideColumn } from "@/components/resize";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group";
import {
  applyDrop,
  canDrop,
  presetOf,
  rowKey,
  rowsFor,
  setColumn,
  settle,
  type Slot,
  stepSlot,
  toggle,
} from "@/dashboard/edit/ops";
// 편집 조각은 위젯 묶음(`HomeWidgets` — 편집 캔버스가 그리는 위젯들) 위에 얹는다. 위젯 묶음이 쓰는 공유 조각을 그대로 쓰게 해
// 첫 화면 묶음이 새로 잘게 갈라지지 않는다(이 줄이 없으면 첫 화면 묶음이 약 1.5 KB 는다 — 계측).
import "@/dashboard/HomeWidgets";
import {
  type Column,
  DEFAULT_LAYOUT,
  ENERGY,
  GPU,
  type HomeLayout,
  PLACE,
  placeOf,
  PRESETS,
  type PresetName,
  presetLayout,
  WIDGETS,
  type WidgetId,
} from "@/dashboard/layout";
import { DndProvider, useDnd } from "@/dnd/DndProvider";
import type { Item, Point } from "@/dnd/types";
import { useDraggable } from "@/dnd/useDraggable";
import { useDropSlot } from "@/dnd/useDropSlot";

export interface EditProps {
  layout: HomeLayout;
  onChange(layout: HomeLayout): void;
  /** 지금 보이는 위젯(차례대로 — 권한·휴대폰에서 그리지 않는 것은 뺀 것) */
  visible: readonly WidgetId[];
  /** 이 사용자가 볼 수 없는 위젯(클러스터 읽기 없음) */
  unavailable: ReadonlySet<WidgetId>;
  phone: boolean;
}

/** 두 열 편집은 보기의 두 열과 같은 폭부터(그보다 좁으면 한 열 — 보기도 오른쪽 기둥이 왼쪽 열 아래로 간다) */
const WIDE = "(min-width: 1400px)";

function useWide(): boolean {
  return useSyncExternalStore(
    (change) => {
      const media = window.matchMedia(WIDE);
      media.addEventListener("change", change);
      return () => media.removeEventListener("change", change);
    },
    () => window.matchMedia(WIDE).matches,
  );
}

/** 바뀐 배치를 그린 뒤 그 카드의 단추에 초점(옮긴 카드가 다른 열에서 새로 그려져도) */
function focusLater(selector: string, fallback?: string) {
  requestAnimationFrame(() => {
    const el =
      document.querySelector<HTMLElement>(`${selector}:not(:disabled)`) ??
      (fallback ? document.querySelector<HTMLElement>(fallback) : null);
    el?.focus({ preventScroll: true });
    el?.scrollIntoView?.({ block: "nearest" });
  });
}
const handleOf = (id: WidgetId) => `[data-edit-handle="${id}"]`;

/** 보이지 않는 위젯과 켤 수 없는 까닭(권한·휴대폰) */
function useHidden({ layout, visible, unavailable, phone }: EditProps) {
  const { t } = useTranslation();
  // 에너지 카드(계획 93-7)는 그릴 배치에 있을 때만(전력 원천이 있는 클러스터 — `withEnergy`) 고를 수 있다
  // GPU 카드(계획 94-8b)도 같다(GPU를 알린 노드가 있는 클러스터 — `withGpuCard`)
  const all: readonly WidgetId[] = [
    ...WIDGETS,
    ...([ENERGY, GPU] as const).filter((w) => layout.order.includes(w)),
  ];
  const items = all.filter((w) => !visible.includes(w));
  const reason = (w: WidgetId) =>
    unavailable.has(w)
      ? t("homeEdit.noAccess")
      : phone && w === "clusterCharts"
        ? t("homeEdit.phoneOff")
        : null;
  return { items, reason };
}

/** 위젯 고르기(위젯 추가): 이름·설명·놓일 자리의 작은 그림. 고르면 닫고 `onPick`. */
function Picker({
  label,
  items,
  reason,
  onPick,
  align = "end",
  children,
}: {
  label: string;
  items: readonly WidgetId[];
  reason(id: WidgetId): string | null;
  onPick(id: WidgetId): void;
  align?: "start" | "center" | "end";
  children: ReactElement;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  // 고르면 초점은 새 카드의 손잡이로 간다(닫힌 고르기가 단추로 되돌리지 않게)
  const picked = useRef(false);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>{children}</PopoverTrigger>
      <PopoverContent
        align={align}
        aria-label={label}
        onCloseAutoFocus={(e) => {
          if (picked.current) e.preventDefault();
          picked.current = false;
        }}
        className="max-h-[70vh] w-80 max-w-[calc(100vw-1rem)] gap-1 overflow-y-auto p-1.5"
      >
        <p className="px-2 pt-1 text-xs font-medium text-muted-foreground">{label}</p>
        {items.length === 0 ? (
          <p className="px-2 py-3 text-sm text-muted-foreground">{t("homeEdit.allShown")}</p>
        ) : (
          <ul className="flex flex-col gap-0.5">
            {items.map((w) => {
              const why = reason(w);
              const place = PLACE[w];
              return (
                <li key={w}>
                  <button
                    type="button"
                    disabled={why !== null}
                    onClick={() => {
                      picked.current = true;
                      setOpen(false);
                      onPick(w);
                    }}
                    className="flex w-full items-start gap-3 rounded-md p-2 text-left outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
                  >
                    {/* 작은 미리 보기: 놓일 자리(한 줄 전체·왼쪽 열·오른쪽 기둥) */}
                    <span
                      aria-hidden
                      className="flex h-10 w-14 shrink-0 gap-1 rounded-md border bg-muted/50 p-1"
                    >
                      {(place === "full" ? ["full"] : ["main", "side"]).map((at) => (
                        <span
                          key={at}
                          className={cn(
                            "rounded-sm",
                            at === "side" ? "w-4" : "flex-1",
                            at === place ? "bg-brand" : "bg-muted-foreground/20",
                          )}
                        />
                      ))}
                    </span>
                    <span className="flex min-w-0 flex-col gap-0.5">
                      <span className="text-sm font-medium">
                        {t(`home.widget.${w}`)}
                        <span className="ml-1.5 text-xs font-normal text-muted-foreground">
                          {t(`homeEdit.place.${place}`)}
                        </span>
                      </span>
                      <span className="text-xs text-muted-foreground">
                        {why ?? t(`homeEdit.widgetHint.${w}`)}
                      </span>
                    </span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </PopoverContent>
    </Popover>
  );
}

/**
 * 머리의 도구 줄: 프리셋·기본값으로·위젯 추가·취소·완료. 취소는 편집에 들어올 때(이 줄을 처음 그릴 때)의 배치로 되돌린다.
 */
export function EditToolbar(props: EditProps & { onDone(): void }) {
  const { layout, onChange, onDone } = props;
  const { t } = useTranslation();
  const [before] = useState(layout);
  const hidden = useHidden(props);
  const preset = presetOf(layout);
  return (
    <div
      role="group"
      aria-label={t("homeEdit.toolbar")}
      className="flex flex-wrap items-center justify-end gap-2"
    >
      <ToggleGroup
        type="single"
        variant="outline"
        size="sm"
        spacing={0}
        value={preset ?? ""}
        onValueChange={(v) => v && onChange(presetLayout(v as PresetName))}
        aria-label={t("homeEdit.presets")}
      >
        {(Object.keys(PRESETS) as PresetName[]).map((p) => (
          <ToggleGroupItem key={p} value={p} className="px-2.5 text-xs">
            {t(`homeEdit.preset.${p}`)}
          </ToggleGroupItem>
        ))}
      </ToggleGroup>
      <Button variant="ghost" size="sm" onClick={() => onChange(DEFAULT_LAYOUT)}>
        <RotateCcw aria-hidden />
        {t("homeEdit.reset")}
      </Button>
      <Picker
        label={t("homeEdit.add")}
        items={hidden.items}
        reason={hidden.reason}
        onPick={(w) => {
          onChange(toggle(layout, w, true));
          focusLater(handleOf(w));
        }}
      >
        <Button variant="outline" size="sm">
          <Plus aria-hidden />
          {t("homeEdit.add")}
        </Button>
      </Picker>
      <span className="flex items-center gap-2">
        <Button
          variant="ghost"
          size="sm"
          onClick={() => {
            onChange(before);
            onDone();
          }}
        >
          {t("homeEdit.cancel")}
        </Button>
        <Button size="sm" onClick={onDone}>
          {t("homeEdit.done")}
        </Button>
      </span>
    </div>
  );
}

type Widget = Item & { id: WidgetId };

/** 편집 캔버스: 끌기 틀 안의 판. 위젯 본문 원소는 여기서 한 번 만든다(끄는 동안 본문을 다시 그리지 않게). */
export function EditCanvas(props: EditProps & { render(id: WidgetId): ReactNode }) {
  const { layout, onChange, visible, render } = props;
  const wide = useWide();
  const bodies = new Map(visible.map((id) => [id, render(id)]));
  return (
    <DndProvider<Widget>
      accepts={(item, slot) => ({ ok: canDrop(layout, item.id, slot, visible, wide) })}
      onDrop={(item, slot) => {
        if (slot !== `b:${item.id}`) onChange(applyDrop(layout, item.id, slot, visible, wide));
        focusLater(handleOf(item.id));
      }}
    >
      <Board {...props} wide={wide} bodies={bodies} />
    </DndProvider>
  );
}

interface Geometry {
  layout: HomeLayout;
  visible: readonly WidgetId[];
  wide: boolean;
}

/**
 * 포인터 자리 → 놓을 칸. 좁은 화면은 카드 가운데 높이로 앞뒤를 가른다. 넓은 화면의 한 줄 전체 위젯은 줄 사이만, 열 위젯은
 * 두 열 줄 안이면 가로로 열을 고르고 세로로 자리를, 밖이면 놓을 수 있는 줄 사이(아니면 가장 가까운 두 열 줄)로 간다. 놓아도
 * 그대로인 칸은 제자리다(`settle`). 캔버스에서 멀면 없음.
 */
function locate(root: HTMLElement | null, p: Point, id: WidgetId, g: Geometry): Slot | null {
  if (!root) return null;
  const box = root.getBoundingClientRect();
  if (p.x < box.left - 48 || p.x > box.right + 48 || p.y < box.top - 48 || p.y > box.bottom + 48) {
    return null;
  }
  const mid = (el: Element) => {
    const r = el.getBoundingClientRect();
    return (r.top + r.bottom) / 2;
  };
  const cards = (el: Element) => [...el.querySelectorAll<HTMLElement>(":scope > [data-edit-card]")];
  const before = (list: HTMLElement[], end: Slot): Slot => {
    const hit = list.find((c) => p.y < mid(c));
    return hit ? `b:${hit.dataset.editCard}` : end;
  };
  const fit = (slot: Slot) => settle(g.layout, id, slot, g.visible, g.wide);
  if (!g.wide) return fit(before(cards(root), "r:$"));
  const rows = [...root.querySelectorAll<HTMLElement>(":scope > [data-edit-row]")];
  const between: Slot = rows.find((r) => p.y < mid(r))?.dataset.editRow ?? "r:$";
  if (PLACE[id] === "full") return fit(between);
  const away = (r: Element, axis: "y" | "x") => {
    const q = r.getBoundingClientRect();
    const [v, lo, hi] = axis === "y" ? [p.y, q.top, q.bottom] : [p.x, q.left, q.right];
    return v < lo ? lo - v : v > hi ? v - hi : 0;
  };
  const splits = rows.filter((r) => r.dataset.editRow!.startsWith("r:"));
  let row = splits.find((r) => away(r, "y") <= 12);
  if (!row) {
    if (canDrop(g.layout, id, between, g.visible, true)) return between;
    row = splits.sort((a, b) => away(a, "y") - away(b, "y"))[0];
    if (!row) return fit(between);
  }
  const col = [...row.querySelectorAll<HTMLElement>(":scope > [data-edit-col]")].sort(
    (a, b) => away(a, "x") - away(b, "x"),
  )[0]!;
  return fit(before(cards(col), col.dataset.editCol!));
}

/** 놓을 자리에 보이는 빈 칸 */
function Placeholder({ name }: { name: string }) {
  const { t } = useTranslation();
  return (
    <div
      aria-hidden
      className="flex h-14 items-center justify-center rounded-xl border-2 border-dashed border-brand bg-brand/10 px-3 text-center text-sm font-medium text-brand-fg"
    >
      {t("homeEdit.dropHere", { name })}
    </div>
  );
}

/** 카드 앞의 놓을 칸: 평소에는 높이 없이(뒤 간격을 지운다), 그 위에 들고 있으면 빈 칸이 열린다. */
function Gap({
  slot,
  label,
  name,
  self,
}: {
  slot: Slot;
  label: string;
  name: string | null;
  /** 든 위젯의 제자리 칸(빈 칸 대신 카드가 "제자리"로 보인다) */
  self: boolean;
}) {
  const { ref, props, over, verdict } = useDropSlot<HTMLDivElement>(slot, label);
  const open = over && !!verdict?.ok && name !== null && !self;
  return (
    <div
      ref={ref}
      {...props}
      className={cn(
        "rounded-xl outline-none focus-visible:ring-2 focus-visible:ring-ring",
        !open && "-mb-5 h-0",
      )}
    >
      {open && <Placeholder name={name} />}
    </div>
  );
}

/**
 * 열·화면 끝의 칸: 평소에는 "+ <어디>에 위젯 추가"(숨긴 위젯 고르기 — 왼쪽 열 끝과 맨 끝이 맞붙어도 어디인지 글로 가른다),
 * 들고 있으면 그 끝에 놓는 칸
 */
function EndSlot({
  slot,
  label,
  name,
  addLabel,
  items,
  reason,
  onPick,
}: {
  slot: Slot;
  label: string;
  name: string | null;
  addLabel: string;
  items: readonly WidgetId[];
  reason(id: WidgetId): string | null;
  onPick(id: WidgetId): void;
}) {
  const { ref, props, over, verdict } = useDropSlot<HTMLDivElement>(slot, label);
  return (
    <div
      ref={ref}
      {...props}
      className="rounded-xl outline-none focus-visible:ring-2 focus-visible:ring-ring"
    >
      {verdict ? (
        over && verdict.ok && name !== null ? (
          <Placeholder name={name} />
        ) : (
          <div
            aria-hidden
            className={cn(
              "h-14 rounded-xl border-2 border-dashed",
              verdict.ok ? "border-brand/30" : "border-border/60 opacity-50",
            )}
          />
        )
      ) : (
        <Picker label={addLabel} items={items} reason={reason} onPick={onPick} align="center">
          <button
            type="button"
            className="flex h-14 w-full items-center justify-center gap-1.5 rounded-xl border-2 border-dashed text-sm text-muted-foreground outline-none hover:border-brand/50 hover:bg-muted/40 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
          >
            <Plus aria-hidden className="size-4 shrink-0" />
            {addLabel}
          </button>
        </Picker>
      )}
    </div>
  );
}

interface BoardApi extends Geometry {
  /** 든 위젯과 그 위젯이 제자리 칸 위에 있는지 */
  held: WidgetId | null;
  stay: boolean;
  step(id: WidgetId, dir: 1 | -1): Slot | null;
  move(id: WidgetId, slot: Slot, dir: "up" | "down"): void;
  column(id: WidgetId, col: Column): void;
  hide(id: WidgetId): void;
}

/** 편집 중인 카드 하나: 위 손잡이 띠(이름·열 바꾸기·위·아래·숨기기)와 위젯 본문 */
function Card({
  id,
  body,
  board,
  row,
}: {
  id: WidgetId;
  body: ReactNode;
  board: BoardApi;
  /** 넓은 화면의 한 줄 전체 카드면 그 줄 앞 칸(`locate`가 줄을 찾는다) */
  row?: Slot;
}) {
  const { t } = useTranslation();
  const name = t(`home.widget.${id}`);
  const { ref, ...drag } = useDraggable<Widget>({ id, label: name }, t("homeEdit.role"));
  const col = placeOf(board.layout, id);
  const up = board.step(id, -1);
  const down = board.step(id, 1);
  const lifted = board.held === id;
  return (
    <div
      data-edit-card={id}
      data-widget={id}
      data-edit-row={row}
      data-lifted={lifted && !board.stay ? "" : undefined}
      data-stay={lifted && board.stay ? "" : undefined}
      className="min-w-0 rounded-xl outline-2 outline-offset-4 outline-brand/50 outline-dashed transition-opacity data-lifted:opacity-50 data-stay:outline-brand"
    >
      <div className="mb-2 flex h-8 items-center gap-0.5 rounded-lg border bg-muted/60 pr-0.5 text-xs">
        <button
          ref={ref}
          type="button"
          {...drag}
          data-edit-handle={id}
          aria-label={t("homeEdit.move", { name })}
          className="flex h-full min-w-0 flex-1 cursor-grab touch-none items-center gap-1.5 rounded-lg pl-2 text-left font-medium outline-none select-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <GripVertical aria-hidden className="size-4 shrink-0 text-muted-foreground" />
          <span className="truncate">{name}</span>
        </button>
        {board.wide && col !== "full" && (
          <Button
            variant="ghost"
            size="icon-xs"
            data-edit-column={id}
            aria-label={t(col === "main" ? "homeEdit.toSide" : "homeEdit.toMain", { name })}
            onClick={() => board.column(id, col === "main" ? "side" : "main")}
          >
            {col === "main" ? <PanelRight aria-hidden /> : <PanelLeft aria-hidden />}
          </Button>
        )}
        <Button
          variant="ghost"
          size="icon-xs"
          data-edit-move={`${id}:up`}
          aria-label={t("homeEdit.moveUp", { name })}
          disabled={!up}
          onClick={() => up && board.move(id, up, "up")}
        >
          <ArrowUp aria-hidden />
        </Button>
        <Button
          variant="ghost"
          size="icon-xs"
          data-edit-move={`${id}:down`}
          aria-label={t("homeEdit.moveDown", { name })}
          disabled={!down}
          onClick={() => down && board.move(id, down, "down")}
        >
          <ArrowDown aria-hidden />
        </Button>
        <Button
          variant="ghost"
          size="icon-xs"
          aria-label={t("homeEdit.hide", { name })}
          onClick={() => board.hide(id)}
        >
          <EyeOff aria-hidden />
        </Button>
      </div>
      {body}
    </div>
  );
}

function Board(props: EditProps & { wide: boolean; bodies: Map<WidgetId, ReactNode> }) {
  const { layout, onChange, visible, wide, bodies } = props;
  const { t } = useTranslation();
  const side = useSideColumn("dashboard", { gap: 20, className: "hidden min-[1400px]:flex" });
  const dnd = useDnd();
  const root = useRef<HTMLDivElement>(null);
  const hidden = useHidden(props);
  const s = dnd.state;
  const lifted = s.phase === "dragging" || s.phase === "picked" ? s : null;
  const held = lifted && (lifted.item.id as WidgetId);
  const heldName = held && t(`home.widget.${held}`);
  const name = (id: string) => t(`home.widget.${id}`);
  const label = (slot: Slot) => {
    const [kind, a, col] = slot.split(":");
    if (slot === "r:$") return t("homeEdit.slot.end");
    if (kind === "e") return t(col === "main" ? "homeEdit.slot.endMain" : "homeEdit.slot.endSide");
    return t(kind === "r" ? "homeEdit.slot.rowBefore" : "homeEdit.slot.before", { name: name(a!) });
  };

  // 포인터 자리를 놓을 칸으로(지도의 찾기 함수 그림과 같은 길 — 칸 원소의 자리는 끄는 동안 바뀌므로 그때그때 잰다)
  const geometry = useRef<Geometry>({ layout, visible, wide });
  useLayoutEffect(() => {
    geometry.current = { layout, visible, wide };
  });
  const { surface, current, send, announce } = dnd;
  useEffect(
    () =>
      surface({
        find(p) {
          const st = current();
          return st.phase === "idle"
            ? null
            : locate(root.current, p, st.item.id as WidgetId, geometry.current);
        },
        ids: () => [],
        label: (id) => id,
      }),
    [surface, current],
  );
  // 들면(키보드·누르기) 제자리 칸에서 시작한다 — 화살표가 한 칸씩 옮긴다(틀은 처음 화살표에 맨 앞 칸으로 간다)
  useEffect(() => {
    if (s.phase === "picked" && s.over === null) {
      send({ type: "over", slot: `b:${s.item.id}` });
      announce(t("homeEdit.picked", { name: s.item.label }));
    }
  }, [s, send, announce, t]);

  const board: BoardApi = {
    layout,
    visible,
    wide,
    held,
    stay: lifted?.over === `b:${held}`,
    step: (id, dir) => stepSlot(layout, id, dir, visible, wide),
    move(id, slot, dir) {
      onChange(applyDrop(layout, id, slot, visible, wide));
      announce(t("homeEdit.movedTo", { name: name(id), slot: label(slot) }));
      focusLater(`[data-edit-move="${id}:${dir}"]`, handleOf(id));
    },
    column(id, col) {
      onChange(setColumn(layout, id, col));
      announce(t(`homeEdit.movedColumn.${col}`, { name: name(id) }));
      focusLater(`[data-edit-column="${id}"]`, handleOf(id));
    },
    hide(id) {
      const at = visible.indexOf(id);
      const next = visible[at + 1] ?? visible[at - 1];
      onChange(toggle(layout, id, false));
      announce(t("homeEdit.hidden", { name: name(id) }));
      focusLater(next ? handleOf(next) : "[data-edit-end] button");
    },
  };

  // 누르기로 든 채 카드를 누르면 그 자리에 놓는다(터치: 눌러 들고 눌러 놓기). 칸·손잡이 누르기는 틀이 받는다.
  const placeAt = (e: React.MouseEvent) => {
    const st = current();
    const target = e.target as Element;
    if (
      st.phase !== "picked" ||
      target.closest("[data-dnd-item]") ||
      target.closest("[data-drop]") !== root.current
    ) {
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    const slot = locate(
      root.current,
      { x: e.clientX, y: e.clientY },
      st.item.id as WidgetId,
      geometry.current,
    );
    if (slot) {
      send({ type: "over", slot });
      send({ type: "drop", slot });
    }
  };

  const pick = (slot: Slot) => (w: WidgetId) => {
    onChange(applyDrop(toggle(layout, w, true), w, slot, visible, wide));
    announce(t("homeEdit.added", { name: name(w) }));
    focusLater(handleOf(w));
  };
  const end = (slot: Slot, add: "main" | "side" | "end") => (
    <EndSlot
      slot={slot}
      label={label(slot)}
      name={heldName}
      addLabel={t(`homeEdit.addTo.${add}`)}
      items={add === "end" ? hidden.items : hidden.items.filter((w) => PLACE[w] !== "full")}
      reason={hidden.reason}
      onPick={pick(slot)}
    />
  );
  const gap = (slot: Slot) => (
    <Gap slot={slot} label={label(slot)} name={heldName} self={slot === `b:${held}`} />
  );
  const card = (id: WidgetId, row?: Slot) => (
    <Card id={id} body={bodies.get(id)} board={board} row={row} />
  );

  let content: ReactNode;
  if (!wide) {
    content = visible.map((id) => (
      <Fragment key={id}>
        {gap(`b:${id}`)}
        {card(id)}
      </Fragment>
    ));
  } else {
    let split = 0;
    content = rowsFor(layout, visible).map((row) => {
      if (row.kind === "full") {
        return (
          <Fragment key={row.id}>
            {gap(`b:${row.id}`)}
            {card(row.id, `b:${row.id}`)}
          </Fragment>
        );
      }
      const key = rowKey(row, visible);
      // 두 열 줄은 차례 번호로 부른다(첫 위젯이 바뀌어도 줄과 그 안의 위젯을 새로 그리지 않게)
      return (
        <Fragment key={`split-${split++}`}>
          {gap(`r:${key}`)}
          <div
            data-edit-row={`r:${key}`}
            className="relative grid items-start gap-5 [--side:17rem] min-[1400px]:grid-cols-[minmax(0,1fr)_var(--side-w,var(--side))] 2xl:[--side:20rem]"
            style={side.style}
          >
            {(["main", "side"] as const).map((col) => (
              <div
                key={col}
                data-edit-col={`e:${key}:${col}`}
                className="flex min-w-0 flex-col gap-5"
              >
                {row[col].map((id) => (
                  <Fragment key={id}>
                    {gap(`b:${id}`)}
                    {card(id)}
                  </Fragment>
                ))}
                {end(`e:${key}:${col}`, col)}
              </div>
            ))}
          </div>
        </Fragment>
      );
    });
  }

  return (
    <div
      ref={root}
      data-drop="board"
      data-edit-canvas
      onClickCapture={placeAt}
      className="flex flex-col gap-5"
    >
      <p className="text-sm text-muted-foreground">{t("homeEdit.hint")}</p>
      {content}
      <div data-edit-end>{end("r:$", "end")}</div>
    </div>
  );
}
