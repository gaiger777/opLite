import { Bell, House, ListChecks, Menu, Monitor, RefreshCw, ShieldOff } from "lucide-react";
import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, Outlet, useLocation, useNavigate } from "react-router";
import { toast } from "sonner";

import { useLiveStatus } from "@/api/LiveProvider";
import { useNavUser, usePermissionsReady } from "@/auth/usePermissions";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { SetupModeProvider } from "@/components/setupMode";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetTitle, SheetTrigger } from "@/components/ui/sheet";
import {
  AssistantButton,
  AssistantHost,
  toggleAssistant,
  useAssistantAllowed,
} from "@/layout/assistantEntry";
import { ManualButton, ManualHost } from "@/guide/manualEntry";
import { Breadcrumbs } from "@/layout/Breadcrumbs";
import { ClusterSwitch, CreateMenu, SearchButton } from "@/layout/HeaderTools";
import {
  crumbsOf,
  pageTitleKey,
  GROUPS,
  hitVisible,
  isFullWidth,
  isLegacyPath,
  itemHome,
  navOf,
  placeOf,
  OLD_OPEN_KEY,
  pageVisible,
} from "@/layout/nav";
import { PageTabs, TabsSlotContext } from "@/layout/PageTabs";
import { RestoreHoldBanner } from "@/layout/RestoreHoldBanner";
import { type PageViews, PageViewsContext } from "@/layout/pageViews";
import { NavProgress } from "@/layout/RouteError";
import { NotificationBell } from "@/layout/NotificationBell";
import { TaskDrawer } from "@/tasks/TaskDrawer";
import { HelpPanel } from "@/help/HelpPanel";
import { ShortcutsHelp } from "@/layout/ShortcutsHelp";
import { NavTree, Sidebar, useRail } from "@/layout/Sidebar";
import { UserMenu } from "@/layout/UserMenu";
import { readPref, removePref } from "@/lib/prefs";
import { type ShortcutId, useShortcuts } from "@/lib/shortcuts";
import { setCenterOpen } from "@/tasks/center";

/** 명령 팔레트(⌘K)는 처음 열 때 받고 그 뒤로는 붙여 둔다(단축키는 이 틀이 듣는다 — 첫 화면 묶음 밖) */
const CommandPalette = lazy(() =>
  import("@/palette/CommandPalette").then((m) => ({ default: m.CommandPalette })),
);

/** `g` 다음 키가 가는 사이드바 항목(계획 80 — 묶음이 할 일 이름으로 바뀌어 키는 그대로 두고 항목으로 간다) */
const GO_TARGETS: Partial<Record<ShortcutId, string>> = {
  "go.overview": "dashboard",
  "go.vms": "vms",
  "go.images": "media",
  "go.storage": "storage",
  "go.network": "network",
  "go.cluster": "hosts",
  "go.backup": "backups",
  "go.records": "activity",
  "go.admin": "settings",
};

const DESKTOP = "(min-width: 768px)";

/** 미디어 질의가 맞는지(바뀌면 다시 그린다) */
function useMatches(query: string) {
  const [matches, setMatches] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const media = window.matchMedia(query);
    const change = () => setMatches(media.matches);
    media.addEventListener?.("change", change);
    return () => media.removeEventListener?.("change", change);
  }, [query]);
  return matches;
}

/**
 * 첫 화면 묶음에서 뺀 자주 가는 화면(VM 목록·작업)과 ⌘K 팔레트를 첫 그림 뒤 쉬는 틈에 미리 받는다 — 옮길 때 기다리지
 * 않는다(첫 그림은 기다리지 않는다).
 */
function usePrefetchCommonScreens() {
  useEffect(() => {
    const load = () => {
      void import("@/vms/VmListPage");
      void import("@/tasks/TasksPage");
      void import("@/palette/CommandPalette");
    };
    if ("requestIdleCallback" in window) {
      const id = window.requestIdleCallback(load, { timeout: 5000 });
      return () => window.cancelIdleCallback(id);
    }
    const id = setTimeout(load, 2000);
    return () => clearTimeout(id);
  }, []);
}

/**
 * 계획 77 사이드바를 쓰던 사용자(펼친 묶음 기억이 있는 사용자)에게 바뀐 메뉴를 한 번 알린다(계획 80 위험 — "관리는
 * 아래에"). 알린 뒤 옛 기억을 지운다.
 */
function useMenuChangedNotice(user: string) {
  const { t } = useTranslation();
  useEffect(() => {
    const key = `${user}.${OLD_OPEN_KEY}`;
    if (readPref(key) === null) {
      return;
    }
    removePref(key);
    toast.info(t("nav.changed"), { description: t("nav.changedDetail"), duration: 10_000 });
    // 사용자마다 한 번
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [user]);
}

/**
 * 앱의 틀: 왼쪽 2단 사이드바(묶음 → 항목, 계획 77), 머리줄(☰·이동 경로·+ 만들기·클러스터 전환·종·실시간·사용자 메뉴),
 * 본문 위 화면 안 탭(한 항목에 화면이 둘 이상일 때), ⌘K 팔레트와 단축키(§5.2·§5.7). 경로가 바뀌면 본문 제목으로
 * 포커스를 옮긴다.
 */
export function AppLayout() {
  const { t } = useTranslation();
  const me = useNavUser();
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const main = useRef<HTMLElement>(null);
  const [announce, setAnnounce] = useState("");
  const full = isFullWidth(pathname);
  // 화면 머리가 알린 탭 자리(없으면 탭은 본문 위 제자리)
  const [tabsSlot, setTabsSlot] = useState<HTMLElement | null>(null);
  const [pageViews, setPageViews] = useState<PageViews | null>(null);
  // 숨긴 탭의 주소를 바로 열면(`/nodes` 등) 그 화면은 묻지 않는 목록을 끝없이 기다린다. 권한을 받은 뒤 안내로 바꾼다.
  const ready = usePermissionsReady();
  const hit = navOf(pathname);
  const denied = ready && hit !== null && !isLegacyPath(pathname) && !hitVisible(hit, me.gate);
  const { rail, toggle: toggleRail } = useRail();
  usePrefetchCommonScreens();
  const [palette, setPalette] = useState(false);
  // 한 번이라도 열었는지(그 뒤로는 닫아도 붙여 두어 닫히는 움직임과 다시 열기가 그대로다)
  const [paletteUsed, setPaletteUsed] = useState(false);
  if (palette && !paletteUsed) {
    setPaletteUsed(true);
  }
  const [help, setHelp] = useState(false);
  const [creating, setCreating] = useState(false);
  // 팔레트를 연 곳(닫으면 돌아간다)
  const opener = useRef<HTMLElement | null>(null);
  const openPalette = () => {
    if (!palette) {
      opener.current =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
    }
    setPalette(!palette);
  };
  const desktop = useMatches(DESKTOP);
  const assistant = useAssistantAllowed();
  const [menu, setMenu] = useState(false);
  useMenuChangedNotice(me.user);
  // `g` 다음 키는 그 항목의 보이는 첫 화면으로 간다(볼 수 있는 화면이 없으면 가만히 있다).
  const items = GROUPS.flatMap((group) => group.items);
  const goTo = Object.fromEntries(
    Object.entries(GO_TARGETS).map(([id, itemId]) => [
      id,
      () => {
        const item = items.find((i) => i.id === itemId);
        if (item && item.pages.some((page) => pageVisible(page, me.gate))) {
          void navigate(itemHome(item, me.gate));
        }
      },
    ]),
  ) as Partial<Record<ShortcutId, () => void>>;
  // 콘솔 화면에서는 키를 모두 게스트에 넘긴다.
  useShortcuts(
    {
      ...goTo,
      palette: openPalette,
      help: () => setHelp(true),
      rail: toggleRail,
      create: () => setCreating(true),
      search: () => main.current?.querySelector<HTMLElement>("[data-list-search]")?.focus(),
      favorite: () => main.current?.querySelector<HTMLElement>("[data-pin-toggle]")?.click(),
      center: () => setCenterOpen(true),
      ...(assistant && { assistant: toggleAssistant }),
    },
    !full,
  );

  // 첫 화면은 그대로 두고, 화면이 바뀔 때만 본문 제목(없으면 본문)으로 포커스를 옮기고 화면 이름을 읽어 준다.
  const shown = useRef(pathname);
  useEffect(() => {
    if (shown.current === pathname) {
      return;
    }
    shown.current = pathname;
    const target = main.current?.querySelector("h1") ?? main.current;
    if (target) {
      target.setAttribute("tabindex", "-1");
      target.focus({ preventScroll: true });
    }
    setAnnounce(
      crumbsOf(pathname, me.gate, t)
        .map((crumb) => crumb.label)
        .join(" › "),
    );
    // 화면 이름은 경로가 바뀔 때만 읽는다(언어를 바꿨다고 다시 읽지 않는다).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pathname]);

  return (
    <div className="flex min-h-svh">
      <NavProgress />
      <a
        href="#main"
        className="sr-only z-50 rounded-md bg-background px-3 py-2 text-sm focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus:ring-2 focus:ring-ring"
      >
        {t("nav.skipToContent")}
      </a>
      <Sidebar
        rail={rail}
        onToggle={toggleRail}
        onSearch={openPalette}
        user={
          desktop && <UserMenu place={rail ? "rail" : "sidebar"} onHelp={() => setHelp(true)} />
        }
      />
      <div className="flex min-w-0 flex-1 flex-col">
        <header className="flex h-14 items-center justify-between gap-2 border-b px-4">
          <div className="flex min-w-0 items-center gap-2">
            <MobileNav open={menu} onOpenChange={setMenu} />
            <Breadcrumbs />
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {/* 768px 이상에서는 사이드바 맨 위에 있다. */}
            <div className="md:hidden">
              <SearchButton onOpen={openPalette} />
            </div>
            <CreateMenu open={creating} onOpenChange={setCreating} />
            <AssistantButton />
            <ManualButton />
            <ClusterSwitch />
            <NotificationBell />
            <LiveBadge />
            {/* 768px 이상에서는 사이드바 아래 사용자 줄이다. */}
            {!desktop && <UserMenu onHelp={() => setHelp(true)} />}
          </div>
        </header>
        <main
          id="main"
          ref={main}
          tabIndex={-1}
          className="flex min-w-0 flex-1 flex-col gap-(--gap) p-4 pb-24 outline-none md:p-6 lg:px-7"
        >
          <OfflineBanner />
          <RestoreHoldBanner />
          {!full && <PageTabs into={tabsSlot} views={pageViews} />}
          <PageViewsContext.Provider value={setPageViews}>
            <TabsSlotContext.Provider value={setTabsSlot}>
              <div className="min-w-0">
                {denied ? (
                  <div className="flex flex-col gap-4">
                    <PageHeader title={t(pageTitleKey(hit))} />
                    <EmptyState
                      icon={ShieldOff}
                      title={t("nav.noAccess")}
                      description={t("nav.noAccessHint")}
                    />
                  </div>
                ) : (
                  // 처음 설정 도우미가 연 만들기 대화상자(`?setup=`)의 마법사 모드(계획 80-8)
                  <SetupModeProvider>
                    <Outlet />
                  </SetupModeProvider>
                )}
              </div>
            </TabsSlotContext.Provider>
          </PageViewsContext.Provider>
        </main>
        {!full && <PhoneTabBar onMenu={() => setMenu(true)} menuOpen={menu} />}
        <div aria-live="polite" className="sr-only">
          {announce}
        </div>
        {paletteUsed && (
          <Suspense fallback={null}>
            <CommandPalette
              open={palette}
              onOpenChange={setPalette}
              returnFocus={opener}
              onHelp={() => setHelp(true)}
            />
          </Suspense>
        )}
        <ShortcutsHelp open={help} onOpenChange={setHelp} />
        <TaskDrawer />
        <HelpPanel />
        <ManualHost />
        <AssistantHost />
      </div>
    </div>
  );
}

/** 768px 아래: 사이드바 대신 머리줄의 ☰(와 아래 탭 막대의 "메뉴")가 같은 메뉴 서랍을 연다. */
function MobileNav({ open, onOpenChange }: { open: boolean; onOpenChange(v: boolean): void }) {
  const { t } = useTranslation();
  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetTrigger asChild>
        <Button variant="ghost" size="icon" className="md:hidden" aria-label={t("nav.openMenu")}>
          <Menu />
        </Button>
      </SheetTrigger>
      <SheetContent
        side="left"
        className="flex w-72 flex-col gap-0 bg-sidebar p-0"
        aria-describedby={undefined}
      >
        <SheetTitle className="flex h-14 shrink-0 text-lg">
          {/* 사이드바 머리처럼 누르면 홈으로 가고 서랍을 닫는다. */}
          <Link
            to="/"
            onClick={() => onOpenChange(false)}
            className="flex flex-1 items-center px-4 outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
          >
            Orbivisor
          </Link>
        </SheetTitle>
        <NavTree onNavigate={() => onOpenChange(false)} />
      </SheetContent>
    </Sheet>
  );
}

/**
 * 768px 아래의 아래 떠 있는 탭 막대(계획 80 §1 — 한 손 이동): 홈·VM·경보·작업·메뉴. 지금 화면의 항목에 브랜드 색.
 */
function PhoneTabBar({ onMenu, menuOpen }: { onMenu(): void; menuOpen: boolean }) {
  const { t } = useTranslation();
  const hit = navOf(placeOf(useLocation()));
  const tabs = [
    { id: "dashboard", to: "/", label: t("nav.tab.home"), Icon: House },
    { id: "vms", to: "/vms", label: t("nav.tab.vms"), Icon: Monitor },
    { id: "alerts", to: "/alerts", label: t("nav.tab.alerts"), Icon: Bell },
    { id: "activity", to: "/activity", label: t("nav.item.activity"), Icon: ListChecks },
  ];
  const tab =
    "flex min-w-0 flex-1 flex-col items-center gap-0.5 rounded-xl py-1 text-[10.5px] text-muted-foreground outline-none focus-visible:text-foreground focus-visible:ring-2 focus-visible:ring-ring aria-[current=page]:font-semibold aria-[current=page]:text-brand";
  return (
    <nav
      aria-label={t("nav.tabBar")}
      className="fixed inset-x-4 bottom-3 z-40 flex h-14 items-center rounded-2xl border bg-card shadow-lg md:hidden"
    >
      {tabs.map(({ id, to, label, Icon }) => (
        <Link
          key={id}
          to={to}
          className={tab}
          aria-current={hit?.item.id === id || hit?.item.parent === id ? "page" : undefined}
        >
          <Icon aria-hidden className="size-5" />
          {label}
        </Link>
      ))}
      <button type="button" className={tab} aria-expanded={menuOpen} onClick={onMenu}>
        <Menu aria-hidden className="size-5" />
        {t("nav.tab.menu")}
      </button>
    </nav>
  );
}

/**
 * 실시간 연결이 끊긴 동안 본문 위의 띠(설계 §5.5). 화면 읽기 프로그램에는 머리줄 `LiveBadge`(role=status)가
 * 이미 알리므로 여기는 역할을 두지 않는다. 무슨 일인지(화면이 최신이 아닐 수 있음)와 새로고침 단추를 둔다 — 단추만 있으면 왜
 * 떴는지 모른다. "다시 연결하는 중"처럼 연결되고 있다고 말하지는 않는다.
 */
function OfflineBanner() {
  const { t } = useTranslation();
  if (useLiveStatus() !== "offline") {
    return null;
  }
  return (
    <div
      data-offline-banner
      className="flex items-center justify-between gap-3 rounded-md bg-warning-soft px-3 py-2 text-sm text-warning-fg"
    >
      <span>{t("live.offlineDetail")}</span>
      <button
        type="button"
        onClick={() => window.location.reload()}
        className="flex shrink-0 items-center gap-1 rounded px-2 py-1 font-medium hover:bg-warning-fg/10"
      >
        <RefreshCw aria-hidden className="size-4" />
        {t("live.reload")}
      </button>
    </div>
  );
}

/**
 * 머리줄의 연결 상태 알림 자리. 눈에는 보이지 않는다(계획 85 §3.12 — 평소의 "실시간" 점은 뜻이 약하고, 끊김은 본문 위 띠의
 * 새로고침 단추가 보인다). `role=status` 자리는 늘 있어 끊김·다시 이어짐을 화면 읽기 프로그램이 읽는다.
 */
function LiveBadge() {
  const { t } = useTranslation();
  const status = useLiveStatus();
  return (
    <span role="status" data-live={status}>
      <span className="sr-only">{t(`live.${status}`)}</span>
    </span>
  );
}
