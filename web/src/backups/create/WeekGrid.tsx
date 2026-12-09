// 주간 시각표(만들기 개편 설계 §4.3 꼴 5 — 백업 일정의 "언제"): 요일 줄 × 시 칸. 칠한 칸이 일정이다(한 시각 + 요일들 — 서버 일정
// 꼴 그대로). 지금 시의 칸을 누르거나 끌면 요일을 칠하고 지우며, 다른 시의 칸을 누르면 일정이 그 시로 옮겨 간다(요일은 그대로).
// 키보드: 화살표로 칸을 옮기고 Space·Enter로 누름과 같다. 다른 일정이 도는 칸에는 점(이름은 칸 이름에).
// 휴대폰 폭(640px 밑)에서는 24칸이 너무 좁아(≈12px) 표를 돌려 그린다 — 요일이 열, 시가 줄(구조·이름은 그대로, CSS만 돌림).
// 화살표는 보이는 방향을 따르고, 세로로 밀면 서랍이 스크롤되며 가로로 끌면 그 시각의 요일을 칠한다.
import { type KeyboardEvent, type PointerEvent, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type { Weekday } from "@/api/types";
import { WEEKDAYS } from "@/backups/jobs";
import { hourMinute, painted, paintDay, pressCell } from "@/backups/create/job";
import { usePhone } from "@/composer/useNarrow";
import { cn } from "@/lib/utils";

const HOURS = Array.from({ length: 24 }, (_, h) => h);
const two = (n: number) => String(n).padStart(2, "0");

export interface Busy {
  name: string;
  at: string;
  days: Weekday[];
}

export function WeekGrid({
  id,
  at,
  days,
  busy,
  label,
  onChange,
}: {
  id: string;
  at: string;
  days: readonly Weekday[];
  /** 다른 일정(이 브라우저 시간대) */
  busy: readonly Busy[];
  label: string;
  onChange(next: { at: string; days: Weekday[] }): void;
}) {
  const { t } = useTranslation();
  const turned = usePhone();
  const hm = hourMinute(at);
  const [focus, setFocus] = useState<[number, number]>(() => [0, hm?.[0] ?? 1]);
  // 끄는 중: 칠할지 지울지(누른 칸이 정함)와 그 시
  const drag = useRef<{ on: boolean; hour: number } | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const value = { at, days: [...days] };

  const others = (day: Weekday, hour: number) =>
    busy
      .filter(
        (b) => hourMinute(b.at)?.[0] === hour && (b.days.length === 0 || b.days.includes(day)),
      )
      .map((b) => b.name);

  function press(day: Weekday, hour: number) {
    const next = pressCell(value, day, hour);
    drag.current = { on: next.on, hour };
    onChange({ at: next.at, days: next.days });
  }
  function over(day: Weekday, hour: number) {
    const d = drag.current;
    if (!d || d.hour !== hour) {
      return;
    }
    if (painted(value, day, hour) !== d.on) {
      onChange({ at, days: paintDay(days, day, d.on) });
    }
  }
  const cellId = (r: number, c: number) => `${id}-${r}-${c}`;
  function move(e: KeyboardEvent<HTMLElement>) {
    const [r, c] = focus;
    const prevDay: [number, number] = [Math.max(0, r - 1), c];
    const nextDay: [number, number] = [Math.min(6, r + 1), c];
    const prevHour: [number, number] = [r, Math.max(0, c - 1)];
    const nextHour: [number, number] = [r, Math.min(23, c + 1)];
    const to: Record<string, [number, number]> = {
      ArrowUp: turned ? prevHour : prevDay,
      ArrowDown: turned ? nextHour : nextDay,
      ArrowLeft: turned ? prevDay : prevHour,
      ArrowRight: turned ? nextDay : nextHour,
      Home: [r, 0],
      End: [r, 23],
    };
    const next = to[e.key];
    if (next) {
      e.preventDefault();
      setFocus(next);
      document.getElementById(cellId(...next))?.focus();
    } else if (e.key === " " || e.key === "Enter") {
      e.preventDefault();
      press(WEEKDAYS[r]!, c);
      drag.current = null;
    }
  }
  // 끌기: 손가락·마우스가 지나는 칸(포인터 잡기 없이 — 지나는 요소를 잰다)
  function pointerMove(e: PointerEvent<HTMLDivElement>) {
    if (!drag.current || e.buttons === 0) {
      return;
    }
    const el = document.elementFromPoint?.(e.clientX, e.clientY) as HTMLElement | null;
    const cell = el?.closest<HTMLElement>("[data-cell]");
    if (cell && box.current?.contains(cell)) {
      over(cell.dataset.day as Weekday, Number(cell.dataset.hour));
    }
  }

  return (
    <div
      ref={box}
      id={id}
      role="grid"
      aria-label={label}
      aria-describedby={`${id}-hint`}
      className={cn("cx-week select-none", turned && "cx-week-turned")}
      onKeyDown={move}
      onPointerMove={pointerMove}
      onPointerUp={() => (drag.current = null)}
      onPointerLeave={() => (drag.current = null)}
    >
      <div role="row" className="cx-week-row">
        <span role="columnheader" className="cx-week-day">
          <span className="sr-only">{t("protectCreate.job.day")}</span>
        </span>
        {HOURS.map((h) => (
          <span key={h} role="columnheader" className="cx-week-hour">
            <span aria-hidden>{h % 3 === 0 ? h : ""}</span>
            <span className="sr-only">{`${two(h)}:00`}</span>
          </span>
        ))}
      </div>
      {WEEKDAYS.map((day, r) => (
        <div key={day} role="row" className="cx-week-row">
          <span role="rowheader" className="cx-week-day">
            {t(`backupJobs.day.${day}`)}
          </span>
          {HOURS.map((h, c) => {
            const on = painted(value, day, h);
            const also = others(day, h);
            const time = on ? at : `${two(h)}:${two(hm?.[1] ?? 0)}`;
            return (
              <span
                key={h}
                id={cellId(r, c)}
                role="gridcell"
                data-cell=""
                data-day={day}
                data-hour={h}
                aria-selected={on}
                aria-label={[
                  `${t(`backupJobs.day.${day}`)} ${time}`,
                  ...(also.length > 0
                    ? [t("protectCreate.job.alsoRuns", { names: also.join(", ") })]
                    : []),
                ].join(" · ")}
                title={also.length > 0 ? also.join(", ") : undefined}
                tabIndex={focus[0] === r && focus[1] === c ? 0 : -1}
                className={cn("cx-week-cell", on && "cx-week-on")}
                onFocus={() => setFocus([r, c])}
                onPointerDown={(e) => {
                  e.preventDefault();
                  setFocus([r, c]);
                  (e.currentTarget as HTMLElement).focus();
                  press(day, h);
                }}
              >
                {also.length > 0 && <span aria-hidden className="cx-week-dot" />}
              </span>
            );
          })}
        </div>
      ))}
    </div>
  );
}

/** 시각표 모양(작성기 조각 안 — 첫 화면 CSS에 넣지 않음) */
export const WEEK_STYLE = `
.cx-week{display:flex;flex-direction:column;gap:2px;touch-action:none;max-width:100%;overflow-x:auto}
.cx-week-row{display:grid;grid-template-columns:2.25rem repeat(24,minmax(.75rem,1fr));gap:2px;align-items:center}
.cx-week-day{font-size:.75rem;color:var(--muted-foreground)}
.cx-week-hour{font-size:.625rem;color:var(--muted-foreground);text-align:left;font-variant-numeric:tabular-nums}
.cx-week-cell{position:relative;display:block;height:1.5rem;border-radius:.25rem;background:var(--muted);cursor:pointer}
.cx-week-cell:hover{background:color-mix(in oklab,var(--brand) 25%,var(--muted))}
.cx-week-on,.cx-week-on:hover{background:var(--brand)}
.cx-week-cell:focus-visible{outline:2px solid var(--ring);outline-offset:1px}
.cx-week-turned{display:grid;grid-template-columns:2rem repeat(7,minmax(2rem,1fr));grid-template-rows:auto repeat(24,1.5rem);grid-auto-flow:column;gap:2px;touch-action:pan-y;overflow-x:visible}
.cx-week-turned .cx-week-row{display:contents}
.cx-week-turned .cx-week-cell{height:auto}
.cx-week-turned .cx-week-day{text-align:center}
.cx-week-turned .cx-week-hour{align-self:center;text-align:right;padding-right:.25rem}
.cx-week-dot{position:absolute;left:50%;top:50%;width:.375rem;height:.375rem;margin:-.1875rem 0 0 -.1875rem;border-radius:9999px;background:var(--warning)}
`;
