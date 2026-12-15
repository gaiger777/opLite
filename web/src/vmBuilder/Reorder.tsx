import { GripVertical } from "lucide-react";
import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
} from "react";

/** 끄는 중: 잡은 줄, 놓일 자리, 잡은 곳에서 움직인 거리(px) */
interface Drag {
  from: number;
  to: number;
  dy: number;
}

/**
 * 목록 줄을 손잡이로 끌어 순서를 바꾼다(디스크·CD·NIC). 포인터(마우스·터치·펜)로 끌면 줄이 따라오고 놓일 자리에 선이
 * 보이며, 놓으면 `move(from, to)`를 한 번 부른다. 손잡이에 초점이 있으면 ↑·↓로 한 칸씩, 끄는 중 Esc는 그만둔다.
 */
export function useReorder(count: number, move: (from: number, to: number) => void) {
  const rows = useRef<(HTMLElement | null)[]>([]);
  const origin = useRef<{ y: number; from: number } | null>(null);
  const [drag, setDrag] = useState<Drag | null>(null);

  // 포인터 높이가 다른 줄의 가운데를 넘으면 그 자리로
  const targetAt = (y: number, from: number) => {
    let to = from;
    rows.current.slice(0, count).forEach((el, i) => {
      if (!el || i === from) {
        return;
      }
      const r = el.getBoundingClientRect();
      const mid = r.top + r.height / 2;
      if (i < from && y < mid) {
        to = Math.min(to, i);
      }
      if (i > from && y > mid) {
        to = Math.max(to, i);
      }
    });
    return to;
  };

  const cancel = () => {
    origin.current = null;
    setDrag(null);
  };

  useEffect(() => {
    if (!drag) {
      return;
    }
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") {
        cancel();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [drag]);

  return {
    /** 줄 요소에 붙일 속성: 위치를 재는 ref, 끄는 줄·놓일 자리 표시 */
    row(index: number): {
      ref: (el: HTMLElement | null) => void;
      style?: CSSProperties;
      "data-dragging"?: "";
      "data-drop"?: "before" | "after";
    } {
      const dragging = drag?.from === index;
      const drop =
        drag && drag.to !== drag.from && drag.to === index
          ? drag.to < drag.from
            ? "before"
            : "after"
          : undefined;
      return {
        ref: (el) => {
          rows.current[index] = el;
        },
        style: dragging ? { transform: `translateY(${drag.dy}px)` } : undefined,
        "data-dragging": dragging ? "" : undefined,
        "data-drop": drop,
      };
    },
    /** 손잡이 단추에 붙일 사건 */
    handle(index: number) {
      return {
        onPointerDown(e: PointerEvent<HTMLElement>) {
          if (e.button !== 0) {
            return;
          }
          e.preventDefault();
          e.currentTarget.setPointerCapture?.(e.pointerId);
          origin.current = { y: e.clientY, from: index };
          setDrag({ from: index, to: index, dy: 0 });
        },
        onPointerMove(e: PointerEvent<HTMLElement>) {
          const o = origin.current;
          if (!o) {
            return;
          }
          setDrag({ from: o.from, to: targetAt(e.clientY, o.from), dy: e.clientY - o.y });
        },
        onPointerUp(e: PointerEvent<HTMLElement>) {
          const o = origin.current;
          if (!o) {
            return;
          }
          const to = targetAt(e.clientY, o.from);
          cancel();
          if (to !== o.from) {
            move(o.from, to);
          }
        },
        onPointerCancel: cancel,
        onKeyDown(e: KeyboardEvent<HTMLElement>) {
          const to = e.key === "ArrowUp" ? index - 1 : e.key === "ArrowDown" ? index + 1 : null;
          if (to === null) {
            return;
          }
          e.preventDefault();
          if (to >= 0 && to < count) {
            move(index, to);
          }
        },
      };
    },
  };
}

/** 줄 왼쪽의 끌기 손잡이 */
export function Grip({
  label,
  ...events
}: { label: string } & ReturnType<ReturnType<typeof useReorder>["handle"]>) {
  return (
    <button type="button" className="vb-grip" aria-label={label} title={label} {...events}>
      <GripVertical aria-hidden className="size-4" />
    </button>
  );
}
