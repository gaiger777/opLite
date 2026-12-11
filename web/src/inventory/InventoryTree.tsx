import { cn } from "cn";
import {
  ChevronDown,
  ChevronRight,
  Folder as FolderIcon,
  LayoutGrid,
  Server,
  ShieldCheck,
} from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type { FolderKind } from "@/api/types";
import { useSeesNodes } from "@/inventory/api";
import {
  ancestors,
  CLUSTER,
  countOf,
  type FolderCounts,
  filterKinds,
  type Inventory,
  kindRoot,
  rootKind,
  TREE_KINDS,
} from "@/inventory/model";

/** 끄는 자원(HTML5 DnD). `dragover`에서는 `dataTransfer`를 읽을 수 없으므로 여기에 둔다. */
export interface DragItems {
  items: { kind: string; key: string; id: string; folder: string | null }[];
}

export const DRAG_TYPE = "application/x-orbivisor-inventory";

let dragging: DragItems | null = null;

/** 표의 행을 끌기 시작할 때 */
export function startDrag(e: React.DragEvent, payload: DragItems) {
  dragging = payload;
  e.dataTransfer.effectAllowed = "move";
  e.dataTransfer.setData(DRAG_TYPE, JSON.stringify(payload));
  e.dataTransfer.setData("text/plain", String(payload.items.length));
}

export function endDrag() {
  dragging = null;
}

/** 한 줄 높이(px) — 가상화가 줄 수로 자리를 셈한다. 묶음 이름표도 같은 높이다(바깥 여백 없이 — 어긋나면 먼 줄이 밀린다). */
const ROW = 32;
/** 이보다 줄이 많으면 보이는 줄만 그린다(설계 목표 6 — 폴더 1만) */
const VIRTUAL_MIN = 200;
/** 보이는 창 위아래로 더 그리는 줄 */
const OVERSCAN = 12;

interface Row {
  id: string;
  name: string;
  level: number;
  parent: string | null;
  hasChildren: boolean;
  /** `cluster`, 종류 묶음(`section`), 폴더 종류 */
  type: "cluster" | "section" | FolderKind;
  count?: number;
  dim: boolean;
  /** 형제 사이 차례(1부터)와 형제 수 — 가상화로 일부만 그려도 화면 읽기 프로그램이 자리를 안다 */
  pos: number;
  size: number;
}

/** 이 노드와 그 조상을 펼친 것 */
function withAncestors(open: ReadonlySet<string>, inv: Inventory, id: string) {
  const out = new Set(open).add(id);
  const chain = ancestors(inv, id);
  for (const f of chain) {
    out.add(f.id);
  }
  const top = chain[0];
  if (top) {
    out.add(kindRoot(top.spec.kind));
  }
  return out;
}

/**
 * 통합 폴더 트리(설계 §4.2): 맨 위 "클러스터 (루트)", 그 아래 묶음 넷(공간 · VM·템플릿 · 네트워크 · 스토리지 풀 — 종류
 * 트리의 맨 위). `role="tree"` 키보드(화살표·Home·End·Enter), 줄마다 하위 포함 자원 수와 grant 방패, 끌어 놓기 대상. 줄이
 * 많으면(200 넘게) 보이는 줄만 그린다.
 */
export function InventoryTree({
  inv,
  counts,
  filter,
  query,
  shields,
  selected,
  label,
  onSelect,
  canDrop,
  onDrop,
  className,
}: {
  inv: Inventory;
  counts: Record<string, FolderCounts> | undefined;
  /** 거르기 칩(없으면 모두) */
  filter: FolderKind | null;
  /** 폴더 이름 찾기(맞는 폴더와 조상만) */
  query: string;
  /** grant가 직접 걸린 폴더 */
  shields: ReadonlySet<string>;
  selected: string;
  label: string;
  onSelect(id: string): void;
  /** 놓을 수 없는 까닭(번역된 글), 놓을 수 있으면 null */
  canDrop?(id: string, payload: DragItems): string | null;
  onDrop?(id: string, payload: DragItems): void;
  className?: string;
}) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() =>
    withAncestors(new Set(TREE_KINDS.map(kindRoot)), inv, selected),
  );
  const [focused, setFocused] = useState(selected);
  // 고른 폴더가 바뀌면(주소·찾기 결과·새 하위 폴더) 조상을 펼친다. 아직 트리에 없으면 들어온 뒤에 한 번.
  const [revealed, setRevealed] = useState(selected);
  if (
    revealed !== selected &&
    (inv.byId.has(selected) || selected === CLUSTER || rootKind(selected) !== null)
  ) {
    setRevealed(selected);
    setExpanded((open) => withAncestors(open, inv, selected));
    setFocused(selected);
  }
  const [over, setOver] = useState<{ id: string; reason: string | null } | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const items = useRef(new Map<string, HTMLElement>());
  const [scroll, setScroll] = useState({ top: 0, height: 600 });
  const [focusRequest, setFocusRequest] = useState<string | null>(null);

  const kinds = filterKinds(filter);
  const seesNodes = useSeesNodes();
  const needle = query.trim().toLowerCase();

  const rows = useMemo(() => {
    // 찾기: 이름이 맞는 폴더와 그 조상만 보이고 모두 펼친다.
    let keep: Set<string> | null = null;
    if (needle) {
      keep = new Set();
      for (const f of inv.byId.values()) {
        if (f.spec.name.toLowerCase().includes(needle)) {
          for (const a of ancestors(inv, f.id)) {
            keep.add(a.id);
          }
        }
      }
    }
    const shownKind = (kind: FolderKind) =>
      filter === null || kind === "workspace" || kind === filter;
    const childrenOf = (id: string) =>
      (inv.children.get(id) ?? []).filter(
        (f) => shownKind(f.spec.kind) && (keep === null || keep.has(f.id)),
      );
    const count = (id: string) => countOf(counts?.[id]?.subtree, kinds);
    const out: Row[] = [
      {
        id: CLUSTER,
        name: t("inventory.cluster"),
        level: 1,
        parent: null,
        hasChildren: false,
        type: "cluster",
        dim: false,
        pos: 0,
        size: 0,
      },
    ];
    const walk = (parent: string, level: number) => {
      if (!expanded.has(parent) && keep === null) {
        return;
      }
      const siblings = childrenOf(parent);
      for (const [i, f] of siblings.entries()) {
        const n = count(f.id);
        out.push({
          id: f.id,
          name: f.spec.name,
          level,
          parent,
          hasChildren: childrenOf(f.id).length > 0,
          type: f.spec.kind,
          count: n,
          // 거르기 칩이 종류면 그 종류가 하나도 없는 공간은 흐리게(설계 §4.2)
          dim: filter !== null && filter !== "workspace" && f.spec.kind === "workspace" && n === 0,
          pos: i + 1,
          size: siblings.length,
        });
        walk(f.id, level + 1);
      }
    };
    const sections = filter === null ? TREE_KINDS : (["workspace", filter] as FolderKind[]);
    for (const kind of [...new Set(sections)]) {
      const id = kindRoot(kind);
      const has = childrenOf(id).length > 0;
      // 비어 있는 묶음은 감춘다(공간 묶음은 공간이 없으면, 종류 묶음은 폴더도 자원도 없으면).
      // 호스트 묶음은 노드가 보이면 둔다(첫 호스트 폴더를 만들 자리 — 계획 101).
      if (
        !has &&
        (kind === "workspace" ||
          keep !== null ||
          (count(id) === 0 && !(kind === "host" && seesNodes)))
      ) {
        continue;
      }
      out.push({
        id,
        name: t(`inventory.section.${kind}`),
        level: 1,
        parent: null,
        hasChildren: has,
        type: "section",
        count: kind === "workspace" ? undefined : count(id),
        dim: false,
        pos: 0,
        size: 0,
      });
      walk(id, 2);
    }
    // 맨 위 단계(클러스터와 묶음)의 형제 차례
    const top = out.filter((r) => r.level === 1);
    for (const [i, r] of top.entries()) {
      r.pos = i + 1;
      r.size = top.length;
    }
    return out;
  }, [inv, counts, expanded, filter, kinds, needle, seesNodes, t]);

  const focusId = rows.some((r) => r.id === focused)
    ? focused
    : rows.some((r) => r.id === selected)
      ? selected
      : CLUSTER;

  const virtual = rows.length > VIRTUAL_MIN;
  const start = virtual ? Math.max(0, Math.floor(scroll.top / ROW) - OVERSCAN) : 0;
  const end = virtual
    ? Math.min(rows.length, Math.ceil((scroll.top + scroll.height) / ROW) + OVERSCAN)
    : rows.length;
  // 그릴 줄: 보이는 창 + 키보드 초점 줄(창 밖으로 스크롤해도 지우지 않는다 — 지우면 초점이 body로 빠진다). 사이의 빈 줄은
  // 다음 그린 줄의 위 여백, 끝의 빈 줄은 아래 채움으로 자리를 지킨다.
  const focusIndex = rows.findIndex((r) => r.id === focusId);
  const drawn = Array.from({ length: end - start }, (_, i) => start + i);
  if (focusIndex >= 0 && (focusIndex < start || focusIndex >= end)) {
    drawn.push(focusIndex);
    drawn.sort((a, b) => a - b);
  }

  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el || !virtual) {
      return;
    }
    const update = () => setScroll({ top: el.scrollTop, height: el.clientHeight || 600 });
    update();
    el.addEventListener("scroll", update, { passive: true });
    return () => el.removeEventListener("scroll", update);
  }, [virtual]);

  // 키보드로 그려지지 않은 줄로 옮기면 그 줄이 보이게 스크롤한 뒤 포커스한다.
  useEffect(() => {
    if (focusRequest === null) {
      return;
    }
    const el = items.current.get(focusRequest);
    if (el) {
      el.focus();
      setFocusRequest(null);
    }
  }, [focusRequest, start, end]);

  const toggle = (id: string, open: boolean) =>
    setExpanded((prev) => {
      const next = new Set(prev);
      if (open) {
        next.add(id);
      } else {
        next.delete(id);
      }
      return next;
    });
  const move = (index: number) => {
    const row = rows[index];
    if (!row) {
      return;
    }
    setFocused(row.id);
    const el = scroller.current;
    if (virtual && el && (index < start || index >= end)) {
      el.scrollTop = Math.max(0, index * ROW - el.clientHeight / 2);
      setScroll({ top: el.scrollTop, height: el.clientHeight || 600 });
    }
    setFocusRequest(row.id);
  };

  function onKeyDown(e: React.KeyboardEvent, row: Row, index: number) {
    const open = expanded.has(row.id);
    switch (e.key) {
      case "ArrowDown":
        move(index + 1);
        break;
      case "ArrowUp":
        move(index - 1);
        break;
      case "ArrowRight":
        if (row.hasChildren && !open) {
          toggle(row.id, true);
        } else if (row.hasChildren) {
          move(index + 1);
        }
        break;
      case "ArrowLeft":
        if (row.hasChildren && open) {
          toggle(row.id, false);
        } else if (row.parent !== null) {
          move(rows.findIndex((r) => r.id === row.parent));
        }
        break;
      case "Home":
        move(0);
        break;
      case "End":
        move(rows.length - 1);
        break;
      case "Enter":
      case " ":
        onSelect(row.id);
        break;
      default:
        return;
    }
    e.preventDefault();
  }

  const accepts = (e: React.DragEvent) =>
    dragging !== null && e.dataTransfer.types.includes(DRAG_TYPE);

  return (
    <div ref={scroller} className={cn("overflow-y-auto", className)}>
      <ul
        role="tree"
        aria-label={label}
        className="flex flex-col text-sm"
        style={
          virtual
            ? {
                paddingTop: (drawn[0] ?? 0) * ROW,
                paddingBottom: (rows.length - 1 - (drawn.at(-1) ?? -1)) * ROW,
              }
            : undefined
        }
      >
        {drawn.map((index, i) => {
          const row = rows[index]!;
          const gap = i > 0 ? index - drawn[i - 1]! - 1 : 0;
          const open = expanded.has(row.id) || (needle !== "" && row.hasChildren);
          const isOver = over?.id === row.id;
          const section = row.type === "section";
          const Icon =
            row.type === "cluster"
              ? Server
              : row.type === "workspace"
                ? LayoutGrid
                : section
                  ? null
                  : FolderIcon;
          return (
            <li
              key={row.id}
              role="treeitem"
              aria-level={row.level}
              aria-posinset={row.pos}
              aria-setsize={row.size}
              aria-expanded={row.hasChildren ? open : undefined}
              aria-selected={row.id === selected}
              tabIndex={row.id === focusId ? 0 : -1}
              ref={(el) => {
                if (el) {
                  items.current.set(row.id, el);
                } else {
                  items.current.delete(row.id);
                }
              }}
              data-drop={isOver ? (over.reason ? "no" : "ok") : undefined}
              data-section={section || undefined}
              onKeyDown={(e) => onKeyDown(e, row, index)}
              onFocus={(e) => {
                if (e.target === e.currentTarget) {
                  setFocused(row.id);
                }
              }}
              onClick={() => onSelect(row.id)}
              onDragOver={(e) => {
                if (!accepts(e) || !canDrop) {
                  return;
                }
                const reason = canDrop(row.id, dragging!);
                if (!isOver || over.reason !== reason) {
                  setOver({ id: row.id, reason });
                }
                if (reason === null) {
                  e.preventDefault();
                  e.dataTransfer.dropEffect = "move";
                } else {
                  e.dataTransfer.dropEffect = "none";
                }
              }}
              onDragLeave={() => isOver && setOver(null)}
              onDrop={(e) => {
                e.preventDefault();
                setOver(null);
                const payload = dragging;
                dragging = null;
                if (payload && canDrop?.(row.id, payload) === null) {
                  onDrop?.(row.id, payload);
                }
              }}
              title={isOver && over.reason ? over.reason : undefined}
              className={cn(
                "flex h-8 shrink-0 cursor-pointer gap-1 rounded-md pr-2 outline-none select-none",
                "hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring",
                "aria-selected:bg-brand-soft aria-selected:font-medium aria-selected:text-brand-fg",
                "data-[drop=ok]:outline-2 data-[drop=ok]:outline-brand data-[drop=ok]:outline-dashed",
                "data-[drop=no]:bg-destructive/10",
                // 묶음 이름표도 32px 그대로(위 여백 대신 아래로 붙여 묶음 사이를 띄운다)
                section
                  ? "items-end pb-1 text-xs font-medium text-muted-foreground"
                  : "items-center",
                row.dim && "opacity-55",
              )}
              style={{
                paddingLeft: `${(row.level - 1) * 0.875 + 0.25}rem`,
                ...(gap > 0 && { marginTop: gap * ROW }),
              }}
            >
              {row.hasChildren ? (
                <button
                  type="button"
                  tabIndex={-1}
                  aria-hidden
                  className="flex size-5 shrink-0 items-center justify-center text-muted-foreground"
                  onClick={(e) => {
                    e.stopPropagation();
                    toggle(row.id, !open);
                  }}
                >
                  {open ? (
                    <ChevronDown className="size-3.5" />
                  ) : (
                    <ChevronRight className="size-3.5" />
                  )}
                </button>
              ) : (
                <span className="size-5 shrink-0" aria-hidden />
              )}
              {Icon && (
                <Icon
                  className={cn(
                    "size-4 shrink-0",
                    row.type === "workspace" ? "text-brand" : "text-muted-foreground",
                  )}
                  aria-hidden
                />
              )}
              <span className="min-w-0 truncate">{row.name}</span>
              {shields.has(row.id) && (
                <ShieldCheck
                  className="size-3.5 shrink-0 text-muted-foreground"
                  role="img"
                  aria-label={t("inventory.tree.granted")}
                />
              )}
              {isOver && over.reason ? (
                <span role="status" className="ml-auto truncate text-xs text-destructive">
                  {over.reason}
                </span>
              ) : (
                row.count !== undefined &&
                row.count > 0 && (
                  <span className="ml-auto shrink-0 text-xs text-muted-foreground tabular-nums">
                    {row.count}
                  </span>
                )
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}
