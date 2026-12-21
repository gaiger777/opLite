import { cn } from "cn";
import { ChevronDown, ChevronsLeft, ChevronsRight } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useLocation } from "react-router";

import { useNavUser } from "@/auth/usePermissions";
import { ACTION_ICONS, GROUP_ICONS, ITEM_ICONS, RAIL_ICON_SIZE } from "@/components/icons";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Kbd } from "@/components/ui/kbd";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { type Badges, useNavBadges } from "@/layout/badges";
import { useMenuGate } from "@/layout/menuGate";
import {
  ADMIN_GROUP,
  type Gate,
  isCurrentItem,
  itemHome,
  type NavGroup,
  type NavHit,
  type NavItem,
  navOf,
  visibleGroups,
  visibleItems,
} from "@/layout/nav";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { keyLabel } from "@/lib/shortcuts";

const RAIL_PREF = "nav.rail";
/** 이 폭부터 사이드바를 펼친 채 시작한다. 그 아래는 아이콘 레일 + 펼침 창이다(계획 77 설계). */
const WIDE = "(min-width: 1280px)";

/** 접은 레일인지. 사용자마다 고른 것을 기억하고(`{user}.nav.rail`), 고른 적이 없으면 화면 폭으로 정한다. */
export function readRail(user: string): boolean {
  const saved = readUserPref(user, RAIL_PREF);
  if (saved === "1" || saved === "0") {
    return saved === "1";
  }
  return !window.matchMedia(WIDE).matches;
}

/** 레일 접기 상태. 머리줄 단축키 `[`와 사이드바 단추가 함께 쓴다. */
export function useRail() {
  const { user } = useNavUser();
  const [rail, setRail] = useState(() => readRail(user));
  const toggle = () => {
    writeUserPref(user, RAIL_PREF, rail ? "0" : "1");
    setRail(!rail);
  };
  return { rail, toggle };
}

/** 예전 사이드바(계획 61)가 영역마다 남긴 마지막 탭 기억(`{user}.nav.last.*`)을 지운다. 이제 쓰지 않는다. */
function dropLastTabs(user: string) {
  try {
    const prefix = `opl.${user}.nav.last.`;
    for (const key of Object.keys(window.localStorage)) {
      if (key.startsWith(prefix)) {
        window.localStorage.removeItem(key);
      }
    }
  } catch {
    // 저장소를 못 쓰면 남은 것도 없다.
  }
}

/** 항목 옆 숫자의 뜻(화면 읽기 프로그램) */
const BADGE_TEXT: Record<NonNullable<NavItem["badge"]>, string> = {
  alerts: "nav.badgeAlerts",
  failedTasks: "nav.badgeFailedTasks",
  folders: "nav.badgeFolders",
};

/** 항목 옆 숫자. 숫자 자체는 화면 읽기 프로그램에 숨기고 뜻을 글로 준다. */
function BadgeCount({ item, badges }: { item: NavItem; badges: Badges }) {
  const { t } = useTranslation();
  const n = item.badge ? badges[item.badge] : 0;
  if (n <= 0) {
    return null;
  }
  if (item.badge === "failedTasks") {
    // 실패는 숫자 대신 점 — 해결할 일이 아니라 볼 것이 있다는 뜻, 활동 화면을 열면 꺼진다(사용자 2026-12-21)
    return (
      <>
        <span
          aria-hidden
          title={t(BADGE_TEXT.failedTasks, { n })}
          className="ml-auto size-2 shrink-0 rounded-full bg-danger-fg"
        />
        <span className="sr-only"> ({t(BADGE_TEXT.failedTasks, { n })})</span>
      </>
    );
  }
  return (
    <>
      <span
        aria-hidden
        // 숫자가 무엇인지 가리키면 보인다(읽어 주기는 아래 sr-only)
        title={t(BADGE_TEXT[item.badge!], { n })}
        className={cn(
          "ml-auto flex h-5 min-w-5 shrink-0 items-center justify-center rounded-full px-1.5 text-[11px] leading-none font-semibold tabular-nums",
          item.badge === "alerts"
            ? "bg-danger-fg text-background"
            : item.badge === "folders"
              ? // 개수일 뿐 주의가 아니다(계획 83 — 볼 수 있는 폴더 수)
                "font-medium text-muted-foreground"
              : "bg-danger-soft text-danger-fg",
        )}
      >
        {n > 99 ? "99+" : n}
      </span>
      <span className="sr-only"> ({t(BADGE_TEXT[item.badge!], { n })})</span>
    </>
  );
}

function ItemLink({
  item,
  gate,
  current,
  badges,
  onNavigate,
}: {
  item: NavItem;
  gate: Gate;
  current: boolean;
  badges: Badges;
  onNavigate?(): void;
}) {
  const { t } = useTranslation();
  const Icon = ITEM_ICONS[item.id];
  // 실패한 작업 숫자가 있으면 그 작업들만 걸러 연다(전체 활동에서 찾지 않게)
  const to =
    item.badge === "failedTasks" && badges.failedTasks > 0
      ? `${itemHome(item, gate)}?kind=task&result=failed`
      : itemHome(item, gate);
  return (
    <Link
      to={to}
      aria-current={current ? "page" : undefined}
      onClick={onNavigate}
      // 키가 낮은 창(1440×900 — 위 메뉴 18개, 계획 83의 폴더·87의 사용량·88의 쿠버네티스)에서는 한 줄을 26px로 줄여 스크롤 없이
      // 다 보이게 한다.
      className={cn(
        "flex h-[30px] items-center gap-2.5 [@media(min-width:768px)_and_(max-height:960px)]:h-[26px] rounded-lg px-2 text-[13.5px] text-sidebar-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring",
        "aria-[current=page]:bg-sidebar-accent aria-[current=page]:font-medium aria-[current=page]:text-sidebar-accent-foreground aria-[current=page]:shadow-sm aria-[current=page]:ring-1 aria-[current=page]:ring-border",
      )}
    >
      {Icon && <Icon aria-hidden className="size-4 shrink-0 opacity-85" />}
      <span className="min-w-0 truncate">{t(item.key)}</span>
      <BadgeCount item={item} badges={badges} />
    </Link>
  );
}

/**
 * 묶음 하나: 작은 이름표와 그 아래 항목들(계획 80 §1). 창이 낮으면(`onToggle` — 1280×720 등) 이름표가 접기 단추가 되어
 * 지금 화면의 묶음과 개요만 펼친 채 시작한다(묶음 이름은 모두 보이게, 리뷰 1 심각 1). 관리 묶음은 이름표를 화면에서 감춘다
 * (경계선이 나눈다 — 읽어 주기는 그대로).
 */
function NavSection({
  group,
  hit,
  badges,
  onNavigate,
  hideLabel = false,
  open = true,
  onToggle,
}: {
  group: NavGroup;
  hit: NavHit | null;
  badges: Badges;
  onNavigate?(): void;
  hideLabel?: boolean;
  open?: boolean;
  /** 있으면 이름표가 접기 단추다 */
  onToggle?(): void;
}) {
  const { t } = useTranslation();
  const gate = useMenuGate();
  const labelId = `nav-group-${group.id}`;
  const listId = `nav-list-${group.id}`;
  const label = "px-2 text-[11.5px] font-[550] text-muted-foreground";
  return (
    <div className={cn("first:pt-1", onToggle ? "pt-2" : "pt-2.5")}>
      {onToggle ? (
        <button
          type="button"
          id={labelId}
          aria-expanded={open}
          aria-controls={listId}
          onClick={onToggle}
          className={cn(
            label,
            "flex h-[22px] w-full items-center justify-between rounded-md outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring",
          )}
        >
          {t(group.key)}
          <ChevronDown
            aria-hidden
            className={cn("size-3.5 transition-transform", !open && "-rotate-90")}
          />
        </button>
      ) : (
        <p id={labelId} className={cn(label, "pb-0.5", hideLabel && "sr-only")}>
          {t(group.key)}
        </p>
      )}
      {open && (
        <ul id={listId} aria-labelledby={labelId} className="flex flex-col">
          {visibleItems(group, gate).map((item) => (
            <li key={item.id}>
              <ItemLink
                item={item}
                gate={gate}
                current={isCurrentItem(hit, item)}
                badges={badges}
                onNavigate={onNavigate}
              />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** 이 높이보다 낮은 창에서는 묶음을 접는다(모든 작업 메뉴를 펼치면 넘친다 — 1440×900은 펼친 채 다 보인다). */
const SHORT = "(max-height: 879px)";

function useShort() {
  const [short, setShort] = useState(() => window.matchMedia(SHORT).matches);
  useEffect(() => {
    const media = window.matchMedia(SHORT);
    const change = () => setShort(media.matches);
    media.addEventListener?.("change", change);
    return () => media.removeEventListener?.("change", change);
  }, []);
  return short;
}

/** 스크롤 칸의 위·아래에 더 있는지(흐림 마스크로 보인다 — 맥의 숨는 스크롤바 대신) */
function useScrollEdges(ref: React.RefObject<HTMLElement | null>) {
  const [edges, setEdges] = useState({ top: false, bottom: false });
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const measure = () =>
      setEdges((prev) => {
        const top = el.scrollTop > 1;
        const bottom = el.scrollTop + el.clientHeight < el.scrollHeight - 1;
        return prev.top === top && prev.bottom === bottom ? prev : { top, bottom };
      });
    measure();
    el.addEventListener("scroll", measure, { passive: true });
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
    observer?.observe(el);
    for (const child of Array.from(el.children)) observer?.observe(child);
    return () => {
      el.removeEventListener("scroll", measure);
      observer?.disconnect();
    };
  }, [ref]);
  return edges;
}

function fadeMask({ top, bottom }: { top: boolean; bottom: boolean }): React.CSSProperties {
  if (!top && !bottom) return {};
  const image = `linear-gradient(to bottom, ${top ? "transparent" : "#000"} 0, #000 28px, #000 calc(100% - 28px), ${bottom ? "transparent" : "#000"} 100%)`;
  return { maskImage: image, WebkitMaskImage: image };
}

/**
 * 사이드바 메뉴(계획 80 §1): 위 작업 메뉴는 이 칸만 스크롤되고, 관리(설정·사용자·권한·감사 로그·구독)는 아래에 고정돼
 * 스크롤되지 않는다. 지금 화면 항목은 위 메뉴 안에서 보이게 스크롤한다. 더 있으면 위·아래 끝이 흐려진다. 데스크톱 사이드바와
 * 휴대폰 서랍이 함께 쓴다.
 */
export function NavTree({ onNavigate }: { onNavigate?(): void }) {
  const { t } = useTranslation();
  const { user } = useNavUser();
  const gate = useMenuGate();
  useEffect(() => dropLastTabs(user), [user]);
  const { pathname } = useLocation();
  const hit = navOf(pathname);
  const badges = useNavBadges();
  const groups = visibleGroups(gate);
  const scroller = useRef<HTMLDivElement>(null);
  const edges = useScrollEdges(scroller);
  const short = useShort();
  const here = hit?.group.id;
  // 낮은 창: 지금 화면의 묶음은 늘 펼친다(접기 단추가 아니다). 다른 묶음은 하나만 펼친다 — 하나를 열면 먼저 연 묶음이
  // 닫힌다(사용자 요청 12/6). 누른 값은 화면을 옮겨도 그대로이고(리뷰 2 심각 1 — 펼친 묶음의 항목을 누르면 다시 접히던 것),
  // 누른 적이 없으면 개요만 펼친다. `null`은 모두 접음.
  const [chosen, setChosen] = useState<string | null | undefined>(undefined);
  const isOpen = (id: string) =>
    id === here || (chosen === undefined ? id === "overview" : chosen === id);
  useEffect(() => {
    const current = scroller.current?.querySelector<HTMLElement>('a[aria-current="page"]');
    // jsdom에는 scrollIntoView가 없다.
    current?.scrollIntoView?.({ block: "nearest" });
  }, [pathname]);
  const toggle = (id: string) => setChosen(isOpen(id) ? null : id);
  const admin = groups.filter((group) => group.id === ADMIN_GROUP);
  return (
    <nav aria-label={t("nav.main")} className="flex min-h-0 flex-1 flex-col">
      <div
        ref={scroller}
        data-sidebar-scroll
        data-fade-top={edges.top || undefined}
        data-fade-bottom={edges.bottom || undefined}
        style={fadeMask(edges)}
        // 아래 여백은 포커스 고리(2px)만큼 — 1440×900에서 위 메뉴 18개가 스크롤 없이 든다(계획 87-5 사용량·88-10 쿠버네티스 항목)
        className="min-h-0 flex-1 overflow-y-auto px-2 pb-1 [scrollbar-width:thin]"
      >
        {groups
          .filter((group) => group.id !== ADMIN_GROUP)
          .map((group) => (
            <NavSection
              key={group.id}
              group={group}
              hit={hit}
              badges={badges}
              onNavigate={onNavigate}
              open={!short || isOpen(group.id)}
              onToggle={short && group.id !== here ? () => toggle(group.id) : undefined}
            />
          ))}
      </div>
      {admin.length > 0 && (
        // 관리는 스크롤 없이 고정이다. 아주 낮거나 확대한 창에서만 잘리지 않게 이 칸이 스크롤한다(WCAG 2.4.11).
        <div
          data-sidebar-admin
          className="max-h-[45svh] shrink-0 overflow-y-auto border-t px-2 pb-1.5 [&>div]:pt-1.5"
        >
          {admin.map((group) => (
            <NavSection
              key={group.id}
              group={group}
              hit={hit}
              badges={badges}
              onNavigate={onNavigate}
              hideLabel
            />
          ))}
        </div>
      )}
    </nav>
  );
}

/**
 * 접은 레일의 묶음 아이콘 하나. 펼침 창(메뉴)이 그 묶음의 항목을 보인다. 메뉴라서 Enter·Space·↓로 열고 ↑·↓로 고르고
 * Esc면 아이콘으로 포커스가 돌아간다. 마우스를 올리거나 키보드로 오면 툴팁이 묶음 이름을 보인다(메뉴가 열린 동안은
 * 숨긴다). 지금 화면의 묶음인지와 숫자(경보·실패)는 설명(aria-describedby)으로 읽어 준다.
 */
function RailGroup({
  group,
  gate,
  hit,
  badges,
}: {
  group: NavGroup;
  gate: Gate;
  hit: ReturnType<typeof navOf>;
  badges: Badges;
}) {
  const { t } = useTranslation();
  const [menu, setMenu] = useState(false);
  const [tip, setTip] = useState(false);
  const descId = useId();
  const Icon = GROUP_ICONS[group.id];
  const items = visibleItems(group, gate);
  const here = hit?.group.id === group.id;
  // 접은 레일은 주의할 수만 알린다(폴더 수는 빼고)
  const counts = items.flatMap((item) =>
    item.badge && item.badge !== "folders" && badges[item.badge] > 0
      ? [
          t(BADGE_TEXT[item.badge], {
            n: badges[item.badge],
          }),
        ]
      : [],
  );
  const description = [...(here ? [t("nav.currentGroup")] : []), ...counts].join(", ");
  const name = t(group.key);
  return (
    <li>
      <DropdownMenu open={menu} onOpenChange={setMenu}>
        <Tooltip open={tip && !menu} onOpenChange={setTip}>
          <DropdownMenuTrigger asChild>
            <TooltipTrigger asChild aria-describedby={description ? descId : undefined}>
              <button
                type="button"
                data-flyout-trigger
                data-current={here || undefined}
                aria-label={t("nav.groupMenu", { group: name })}
                className={cn(
                  "relative flex h-10 w-full items-center justify-center rounded-md text-sidebar-foreground/80 hover:bg-sidebar-accent hover:text-sidebar-foreground",
                  "data-[current]:bg-sidebar-accent data-[current]:text-brand data-[state=open]:bg-sidebar-accent",
                )}
              >
                <Icon className={RAIL_ICON_SIZE} aria-hidden />
                {counts.length > 0 && (
                  <span
                    aria-hidden
                    className="absolute top-1.5 right-2.5 size-2 rounded-full bg-danger-fg"
                  />
                )}
              </button>
            </TooltipTrigger>
          </DropdownMenuTrigger>
          <TooltipContent side="right">{name}</TooltipContent>
        </Tooltip>
        <DropdownMenuContent side="right" align="start" className="min-w-56">
          <DropdownMenuLabel>{name}</DropdownMenuLabel>
          {items.map((item) => (
            <DropdownMenuItem key={item.id} asChild>
              <Link
                to={itemHome(item, gate)}
                aria-current={isCurrentItem(hit, item) ? "page" : undefined}
                className="aria-[current=page]:font-medium aria-[current=page]:text-brand"
              >
                <span className="min-w-0 flex-1">{t(item.key)}</span>
                <BadgeCount item={item} badges={badges} />
              </Link>
            </DropdownMenuItem>
          ))}
        </DropdownMenuContent>
      </DropdownMenu>
      {description && (
        <span id={descId} hidden>
          {description}
        </span>
      )}
    </li>
  );
}

/** 레일 아래 고정 관리 항목: 아이콘 링크 하나씩(툴팁에 이름) */
function RailItem({ item, gate, current }: { item: NavItem; gate: Gate; current: boolean }) {
  const { t } = useTranslation();
  const Icon = ITEM_ICONS[item.id]!;
  const name = t(item.key);
  return (
    <li>
      <Tooltip>
        <TooltipTrigger asChild>
          <Link
            to={itemHome(item, gate)}
            aria-label={name}
            aria-current={current ? "page" : undefined}
            className={cn(
              "flex h-10 w-full items-center justify-center rounded-lg text-sidebar-foreground hover:bg-muted hover:text-foreground",
              "aria-[current=page]:bg-sidebar-accent aria-[current=page]:text-brand aria-[current=page]:shadow-sm",
            )}
          >
            <Icon className={RAIL_ICON_SIZE} aria-hidden />
          </Link>
        </TooltipTrigger>
        <TooltipContent side="right">{name}</TooltipContent>
      </Tooltip>
    </li>
  );
}

/** 접은 레일: 묶음 아이콘들(스크롤), 관리 항목 아이콘은 맨 아래 고정 */
function RailNav() {
  const { t } = useTranslation();
  const gate = useMenuGate();
  const { pathname } = useLocation();
  const hit = navOf(pathname);
  const badges = useNavBadges();
  const groups = visibleGroups(gate);
  const admin = groups.find((group) => group.id === ADMIN_GROUP);
  return (
    <nav aria-label={t("nav.main")} className="flex min-h-0 flex-1 flex-col">
      <ul
        data-sidebar-scroll
        className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto px-2 pb-2"
      >
        {groups
          .filter((group) => group.id !== ADMIN_GROUP)
          .map((group) => (
            <RailGroup key={group.id} group={group} gate={gate} hit={hit} badges={badges} />
          ))}
      </ul>
      {admin && (
        <ul data-sidebar-admin className="flex shrink-0 flex-col gap-1 border-t px-2 py-2">
          {visibleItems(admin, gate).map((item) => (
            <RailItem key={item.id} item={item} gate={gate} current={isCurrentItem(hit, item)} />
          ))}
        </ul>
      )}
    </nav>
  );
}

/** 사이드바 맨 위의 "찾기·명령 ⌘K"(명령 팔레트를 연다). 레일에서는 아이콘 단추다. */
export function SidebarSearch({ rail = false, onOpen }: { rail?: boolean; onOpen(): void }) {
  const { t } = useTranslation();
  const Icon = ACTION_ICONS.search;
  return (
    <div className={cn("px-2 pb-2", rail && "flex justify-center")}>
      <Button
        variant="outline"
        size={rail ? "icon" : "default"}
        onClick={onOpen}
        aria-label={t("palette.open")}
        aria-keyshortcuts="Meta+K Control+K"
        className={cn("text-muted-foreground", !rail && "w-full justify-start")}
      >
        <Icon />
        {!rail && (
          <>
            <span>{t("nav.search")}</span>
            <Kbd className="ml-auto">{keyLabel("mod+k")}</Kbd>
          </>
        )}
      </Button>
    </div>
  );
}

/** 사이드바 머리의 제품 표시(로고 + 이름). 누르면 홈(대시보드)으로 간다. */
function Brand({ rail }: { rail: boolean }) {
  return (
    <Link
      to="/"
      className={cn(
        "flex h-14 shrink-0 items-center gap-2.5 px-4 outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
        rail && "justify-center px-0",
      )}
    >
      <span
        aria-hidden
        className="grid size-7 shrink-0 place-items-center rounded-lg bg-[linear-gradient(135deg,oklch(0.6_0.2_264),oklch(0.55_0.19_300))] text-[13px] font-bold text-white"
      >
        O
      </span>
      {rail ? (
        <span className="sr-only">Orbivisor</span>
      ) : (
        <span className="text-[15px] font-semibold text-foreground">Orbivisor</span>
      )}
    </Link>
  );
}

/**
 * 768px 이상에서 보이는 왼쪽 사이드바(계획 80 §1). 머리(로고·찾기, 고정) · 작업 메뉴(스크롤) · 관리(아래 고정, 스크롤
 * 없음) · 사용자 줄(고정). 펼치면 248px, 접으면 56px 아이콘 레일 + 펼침 창이다.
 */
export function Sidebar({
  rail,
  onToggle: toggle,
  onSearch,
  user,
}: {
  rail: boolean;
  onToggle(): void;
  onSearch(): void;
  /** 사용자 줄(사용자 메뉴 단추) */
  user?: React.ReactNode;
}) {
  const { t } = useTranslation();
  const Chevron = rail ? ChevronsRight : ChevronsLeft;
  return (
    <aside
      data-rail={rail || undefined}
      className={cn(
        "sticky top-0 hidden h-svh shrink-0 flex-col border-r bg-sidebar text-sidebar-foreground transition-[width] duration-(--duration-normal) ease-out md:flex",
        rail ? "w-14" : "w-62",
      )}
    >
      <Brand rail={rail} />
      <SidebarSearch rail={rail} onOpen={onSearch} />
      {rail ? <RailNav /> : <NavTree />}
      <div
        data-sidebar-user
        className={cn("flex shrink-0 items-center gap-1 border-t px-2 py-2", rail && "flex-col")}
      >
        <div className="min-w-0 flex-1">{user}</div>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={rail ? t("nav.expand") : t("nav.collapse")}
          aria-keyshortcuts="["
          onClick={toggle}
          className="text-muted-foreground"
        >
          <Chevron />
        </Button>
      </div>
    </aside>
  );
}
