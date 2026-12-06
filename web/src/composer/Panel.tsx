// 작성기 패널(만들기 개편 설계 §4.1 — VM 빌더 칸에서 옮김): 제목(아이콘·ⓘ·상태 칩·제목 줄 단추), 내용(값 단추 `ValueButton` —
// 누르면 붙은 고르기 창), 그 패널의 문제(오류 빨강·경고 노랑 — 아이콘과 글도). 테두리는 가장 나쁜 문제, 고르기 창이 열리면
// 파랑, 값이 바뀌면 잠깐 빛남(`flash` — 움직임 줄이기면 테두리만). 반복되는 것은 `PanelGroup`(줄들 + 끝의 "＋" 타일).
import { ChevronRight, CircleX, Plus, TriangleAlert } from "lucide-react";
import { type ComponentProps, forwardRef, type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";

import { InfoButton } from "@/components/InfoButton";
import { type Problem, worst } from "@/composer/problems";
import { cn } from "@/lib/utils";

/** 패널 상태 칩: 비었음(필수)·자동(이유)·고름·경고·막힘 — 색 + 글자 */
export type PanelState = "empty" | "auto" | "chosen" | "warn" | "blocked";

/** 문제 글: 서버 설명이 있으면 그것, 아니면 번역 키 */
export type ProblemText = (p: Problem) => string;

/** 패널의 상태: 문제(막힘·경고)가 먼저, 다음 필수인데 빔, 자동, 고름 */
export function panelState(
  own: readonly Problem[],
  { required = false, filled = true, auto = false } = {},
): PanelState {
  const level = worst(own);
  return level === "error"
    ? "blocked"
    : level === "warn"
      ? "warn"
      : required && !filled
        ? "empty"
        : auto
          ? "auto"
          : "chosen";
}

/** 상태 칩(자동이면 이유를 말풍선과 화면 읽기에) */
function StateChip({ state, why }: { state: PanelState; why?: string }) {
  const { t } = useTranslation();
  return (
    <span className="cx-state" data-state={state} title={state === "auto" ? why : undefined}>
      {t(`composer.panel.state.${state}`)}
      {state === "auto" && why && <span className="sr-only"> ({why})</span>}
    </span>
  );
}

/** 패널 하나: 제목, 내용, 그 패널의 문제 */
export function Panel({
  label,
  headingId,
  icon,
  info,
  action,
  state,
  why,
  problems,
  text,
  open = false,
  flash = false,
  quiet = false,
  level = 3,
  className,
  children,
  ...rest
}: {
  label: string;
  /** 제목 id(문제를 눌렀을 때 초점이 가는 곳) */
  headingId: string;
  icon?: ReactNode;
  /** 제목 옆 ⓘ(도움말 주제와 한 줄 설명) */
  info?: { topic: string; line: string };
  /** 제목 줄 끝의 단추(고치기) */
  action?: ReactNode;
  /** 상태 칩(없으면 보이지 않음) */
  state?: PanelState;
  /** 자동의 이유 */
  why?: string;
  /** 이 패널의 문제 */
  problems: readonly Problem[];
  text: ProblemText;
  /** 고르기 창이 열림(이 패널이나 그 줄) */
  open?: boolean;
  /** 방금 바뀜 */
  flash?: boolean;
  /** 제목을 화면 읽기에만 */
  quiet?: boolean;
  /** 제목 수준(기본 h3 — VM 빌더) */
  level?: 2 | 3;
  className?: string;
  children?: ReactNode;
} & Omit<ComponentProps<"div">, "children">) {
  const { t } = useTranslation();
  const Heading = level === 2 ? "h2" : "h3";
  return (
    <div
      role="group"
      aria-label={
        problems.length
          ? t("composer.panel.problems", { name: label, count: problems.length })
          : label
      }
      {...rest}
      data-level={worst(problems)}
      data-open={open ? "" : undefined}
      data-flash={flash ? "" : undefined}
      className={cn("cx-panel", className)}
    >
      <div className={cn("flex min-h-7 items-center gap-1.5", quiet && "sr-only")}>
        <Heading
          id={headingId}
          tabIndex={-1}
          className="flex min-w-0 items-center gap-1.5 text-xs font-semibold tracking-wide text-muted-foreground uppercase outline-none"
        >
          {icon}
          <span className="truncate">{label}</span>
        </Heading>
        {info && <InfoButton topic={info.topic} label={label} line={info.line} />}
        <span className={cn("ml-auto flex shrink-0 items-center", state && "gap-1.5")}>
          {state && <StateChip state={state} why={why} />}
          {action}
        </span>
      </div>
      {children}
      <Problems list={problems} text={text} />
    </div>
  );
}

/** 이보다 긴 문제 글(서버의 원문 오류 등)은 두 줄로 줄이고 "자세히"로 펼친다(그림이 넘치지 않게). */
const LONG = 110;

export function Problems({ list, text }: { list: readonly Problem[]; text: ProblemText }) {
  return list.map((p, i) => <ProblemLine key={i} p={p} text={text(p)} />);
}

function ProblemLine({ p, text }: { p: Problem; text: string }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const long = text.length > LONG;
  return (
    <p className="cx-problem" data-level={p.level}>
      {p.level === "error" ? (
        <CircleX aria-hidden className="mt-px size-3.5 shrink-0" />
      ) : (
        <TriangleAlert aria-hidden className="mt-px size-3.5 shrink-0" />
      )}
      <span className="min-w-0 break-words">
        <span className="sr-only">{t(`composer.check.${p.level}`)}: </span>
        <span className={cn(long && !open && "cx-clamp")}>{text}</span>
        {long && (
          <button
            type="button"
            aria-expanded={open}
            className="underline"
            onClick={() => setOpen(!open)}
          >
            {open ? t("composer.check.less") : t("composer.check.detail")}
          </button>
        )}
      </span>
    </p>
  );
}

/** 패널의 값 단추(누르면 고르기 창): 지금 값을 크게, 끝에 › */
export const ValueButton = forwardRef<
  HTMLButtonElement,
  ComponentProps<"button"> & { label: string; empty?: boolean }
>(function ValueButton({ label, empty = false, children, className, ...rest }, ref) {
  return (
    <button
      ref={ref}
      type="button"
      aria-label={label}
      data-empty={empty ? "" : undefined}
      className={cn("cx-hit", className)}
      {...rest}
    >
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">{children}</span>
      <ChevronRight aria-hidden className="cx-chev size-4 shrink-0" />
    </button>
  );
});

/** 더하기 타일(점선 — 누르면 고르기 창). 비었을 때(`hint`)는 크게, 줄이 있으면 얇게 */
export const AddTile = forwardRef<
  HTMLButtonElement,
  ComponentProps<"button"> & { label: string; hint?: string }
>(function AddTile({ label, hint, className, ...rest }, ref) {
  return (
    <button
      ref={ref}
      type="button"
      className={cn("cx-add", hint && "cx-add-big", className)}
      {...rest}
    >
      <Plus aria-hidden className="size-4 shrink-0" />
      <span className="flex min-w-0 flex-col text-left">
        <span className="font-medium">{label}</span>
        {hint && <span className="text-xs font-normal text-muted-foreground">{hint}</span>}
      </span>
    </button>
  );
});

/**
 * 패널 묶음(서브넷·듣개·멤버·디스크): 줄들, 끝에 "＋"(`add` — 더할 수 없으면 없음), 줄도 "＋"도 없으면 `empty` 글.
 */
export function PanelGroup({
  rows,
  add,
  empty,
  footer,
  ...panel
}: {
  rows: ReactNode[];
  add?: ReactNode;
  empty?: string;
  footer?: ReactNode;
} & Omit<ComponentProps<typeof Panel>, "children">) {
  return (
    <Panel {...panel}>
      {rows.length > 0 && <div className="flex flex-col gap-1.5">{rows}</div>}
      {add ??
        (rows.length === 0 && empty && <p className="text-xs text-muted-foreground">{empty}</p>)}
      {footer}
    </Panel>
  );
}
