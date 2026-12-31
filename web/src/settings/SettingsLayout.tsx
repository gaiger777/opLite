import { cn } from "cn";
import {
  BadgeCheck,
  Bell,
  Cpu,
  DatabaseBackup,
  HeartPulse,
  KeyRound,
  Lock,
  RefreshCw,
  ShieldCheck,
  ShieldHalf,
  SlidersHorizontal,
  Sparkles,
  X,
} from "lucide-react";
import { Suspense, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, Outlet, useLocation } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { useSideColumn } from "@/components/resize";
import { Button } from "@/components/ui/button";
import { closeHelp, dockHelp, useHelpTopic } from "@/help/help";
import { HelpBody } from "@/help/HelpPanel";
import { useCurrentPageTopic } from "@/help/pageTopic";
import { loadHelpStrings } from "@/help/strings";
import { GROUPS, pageVisible } from "@/layout/nav";

/** 목차 한 칸: 설정 화면 하나(제 주소가 있는 것만 — 한 화면 안의 구획은 목차에 두지 않는다) */
interface TocEntry {
  key: string;
  icon: typeof Bell;
  to: string;
}

/**
 * 설계 §6 목차: 클러스터 / 연결 / 보안. **제 화면이 있는 것만** 둔다(2026-12-02 사용자 — 업데이트·고가용성·CPU·모니터링 연동은
 * 눌러도 같은 "일반" 화면이라 따로 있는 메뉴처럼 보이면 헷갈린다). 그 구획들은 일반 화면 안의 카드이고, 옛 주소
 * `/settings#card-updates` 등은 그대로 그 카드로 간다(`SettingsPage`).
 */
const TOC: { key: string; entries: TocEntry[] }[] = [
  {
    key: "cluster",
    entries: [
      { key: "general", icon: SlidersHorizontal, to: "/settings" },
      // 설정의 장(계획 110-9)
      // 업데이트 채널·클러스터 업그레이드(계획 118)
      { key: "updates", icon: RefreshCw, to: "/settings/updates" },
      { key: "ha", icon: HeartPulse, to: "/settings/ha" },
      // 클러스터 상태 백업(계획 143-2c)
      { key: "stateBackup", icon: DatabaseBackup, to: "/settings/state-backup" },
      { key: "resources", icon: Cpu, to: "/settings/resources" },
      // 라이선스(계획 119 — 설정 목차의 한 항목, 사이드바 "라이선스"도 이 주소)
      { key: "subscription", icon: KeyRound, to: "/settings/license" },
    ],
  },
  {
    key: "connect",
    entries: [
      { key: "notifications", icon: Bell, to: "/settings/notifications" },
      { key: "ai", icon: Sparkles, to: "/settings/ai" },
    ],
  },
  {
    key: "security",
    entries: [
      { key: "login", icon: Lock, to: "/settings/security" },
      { key: "hardening", icon: ShieldHalf, to: "/settings/hardening" },
      { key: "certificates", icon: BadgeCheck, to: "/settings/certificates" },
      // 디스크 암호화 키 공급자(계획 103)
      { key: "keyProviders", icon: KeyRound, to: "/settings/key-providers" },
      // 보안 기준 점검(계획 104)
      { key: "baseline", icon: ShieldCheck, to: "/security" },
    ],
  },
];

const SETTINGS_PAGES = GROUPS.flatMap((g) => g.items).find((i) => i.id === "settings")!.pages;

// 격자(`min-[120rem]:`)와 같은 단위 — px로 따로 재면 글꼴 크기를 바꾼 브라우저에서 칸과 격자가 어긋난다
const WIDE = "(min-width: 120rem)";

/** 1920px 넘는 창인지(설정 틀의 오른쪽 도움말 칸) */
function useWide(): boolean {
  const [wide, setWide] = useState(() => window.matchMedia(WIDE).matches);
  useEffect(() => {
    const media = window.matchMedia(WIDE);
    const change = () => setWide(media.matches);
    media.addEventListener("change", change);
    return () => media.removeEventListener("change", change);
  }, []);
  return wide;
}

/**
 * 설정 화면들(일반 `/settings`·구독·알림 받을 곳·AI·보안·인증서)의 틀(계획 80-8 — 설계 §6, 계획 85-7): 왼쪽 목차가 화면 안 탭을
 * 대신한다(화면마다 한 칸 — 휴대폰에서는 위의 가로 칩 줄). 본문은 760px, 1920px 넘는 창에서는 880px에 오른쪽 도움말 칸(고른 줄의
 * 설명, ⓘ가 연 도움말 — 떠 있는 패널 대신 그 자리에).
 */
export function SettingsLayout() {
  const { t } = useTranslation();
  const gate = usePermissions();
  const { pathname } = useLocation();
  const path = pathname.replace(/\/+$/, "");
  const visible = (entry: TocEntry) => {
    const page = SETTINGS_PAGES.find((p) => p.to === entry.to);
    return !page || pageVisible(page, gate);
  };
  const groups = TOC.map((g) => ({ ...g, entries: g.entries.filter(visible) })).filter(
    (g) => g.entries.length > 0,
  );
  const link = cn(
    "flex shrink-0 items-center gap-2 rounded-md px-2.5 py-1.5 text-[13.5px] whitespace-nowrap text-muted-foreground outline-none hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring",
    "aria-[current]:bg-muted aria-[current]:font-medium aria-[current]:text-foreground",
  );
  const wide = useWide();
  const [body, setBody] = useState<HTMLElement | null>(null);
  const side = useSideColumn("help", { gap: 28, className: "flex" });
  return (
    // 오른쪽 도움말 칸의 원래 폭은 본문 880px을 뺀 나머지다
    <div
      className="relative grid grid-cols-1 gap-4 [--side:calc(100%-1136px)] lg:grid-cols-[200px_minmax(0,1fr)] lg:gap-7 min-[120rem]:grid-cols-[200px_minmax(0,1fr)_var(--side-w,var(--side))]"
      style={side.style}
    >
      <nav aria-label={t("settings.toc")} className="min-w-0 self-start lg:sticky lg:top-4">
        <ul className="-mx-1 flex gap-1 overflow-x-auto px-1 pb-1 lg:mx-0 lg:flex-col lg:gap-0.5 lg:overflow-visible lg:px-0">
          {groups.map((group, index) => (
            <li key={group.key} className="contents">
              <span
                className={cn(
                  "hidden px-2.5 pb-1 text-[11.5px] font-semibold text-muted-foreground lg:block",
                  index > 0 && "pt-4",
                )}
              >
                {t(`settingsUi.toc.${group.key}`)}
              </span>
              <ul className="contents">
                {group.entries.map((entry) => {
                  const Icon = entry.icon;
                  // 첫 화면은 "일반"(제목은 사이드바 이름 "설정"), 다른 화면은 메뉴 표의 화면 이름 그대로
                  // (목차 = 제목 = 이동 경로 끝 — 계획 85)
                  const page = SETTINGS_PAGES.find((p) => p.to === entry.to);
                  const label =
                    page && page !== SETTINGS_PAGES[0]
                      ? t(page.key)
                      : t(`settingsUi.toc.${entry.key}`);
                  return (
                    <li key={entry.key} className="shrink-0">
                      <Link
                        to={entry.to}
                        aria-current={path === entry.to ? "page" : undefined}
                        className={link}
                      >
                        <Icon aria-hidden className="size-4" />
                        {label}
                      </Link>
                    </li>
                  );
                })}
              </ul>
            </li>
          ))}
        </ul>
      </nav>
      <div
        ref={setBody}
        data-settings-body
        className="min-w-0 max-w-[760px] min-[120rem]:max-w-none"
      >
        <Outlet />
      </div>
      {wide && side.edge}
      {wide && <HelpColumn body={body} />}
    </div>
  );
}

/** 고른 설정 줄(포커스·누름이 들어간 줄)의 이름과 설명, 그 화면 */
interface PickedRow {
  path: string;
  name: string;
  description: string;
}

/**
 * 1920 설정 틀의 오른쪽 도움말 칸: ⓘ가 연 도움말(떠 있는 패널 대신 여기 — 대화상자 안에서 연 것은 그대로 뜬다), 없으면 고른 줄의
 * 이름·설명, 없으면 그 화면의 자세한 도움말(있을 때), 그것도 없으면 쓰는 법 한 줄. 화면에 있는 동안 도움말을 이 칸에 붙이고,
 * 다른 설정 화면으로 가거나 떠나면 연 도움말을 닫는다(2026-12-23 사용자 — 목차를 바꾸면 그 화면 도움말로 바뀐다).
 */
function HelpColumn({ body }: { body: HTMLElement | null }) {
  const { t, i18n } = useTranslation();
  const topic = useHelpTopic();
  const { pathname } = useLocation();
  const pageTopic = useCurrentPageTopic();
  // 화면 도움말이 있는지 보려면 늦게 받는 문구가 있어야 한다
  const [strings, setStrings] = useState(false);
  useEffect(() => {
    let live = true;
    void loadHelpStrings().then(() => live && setStrings(true));
    return () => {
      live = false;
    };
  }, []);
  const pageHelp =
    strings &&
    pageTopic !== undefined &&
    ["what", "how", "when"].some((k) => i18n.exists(`helpInfo.${pageTopic}.${k}`))
      ? pageTopic
      : undefined;
  // 다른 설정 화면으로 가면 앞 화면에서 연 도움말을 닫는다
  const openedAt = useRef(pathname);
  useEffect(() => {
    if (openedAt.current !== pathname) {
      openedAt.current = pathname;
      closeHelp();
    }
  }, [pathname]);
  const [chosen, setPicked] = useState<PickedRow | null>(null);
  // 다른 설정 화면으로 가면 고른 줄을 잊는다
  const picked = chosen?.path === pathname ? chosen : null;
  const where = useRef(pathname);
  useEffect(() => {
    where.current = pathname;
  });
  useEffect(() => {
    const undock = dockHelp();
    return () => {
      undock();
      closeHelp();
    };
  }, []);
  useEffect(() => {
    if (!body) {
      return;
    }
    const pick = (e: Event) => {
      const row = e.target instanceof Element ? e.target.closest("[data-setting]") : null;
      if (!row) {
        return;
      }
      setPicked({
        path: where.current,
        name: row.querySelector("[data-setting-name]")?.textContent ?? "",
        description: row.querySelector("[data-setting-description]")?.textContent ?? "",
      });
    };
    body.addEventListener("focusin", pick);
    body.addEventListener("click", pick);
    return () => {
      body.removeEventListener("focusin", pick);
      body.removeEventListener("click", pick);
    };
  }, [body]);
  const docked = topic !== null && topic.floating !== true;
  return (
    <aside
      aria-label={t("settingsUi.help.label")}
      data-settings-help
      className="sticky top-4 flex max-h-[calc(100svh-6rem)] min-w-0 flex-col self-start overflow-y-auto rounded-xl bg-card text-sm shadow-sm ring-1 ring-border"
    >
      <div className="flex min-h-12 items-center gap-2 border-b px-4 py-2.5">
        <h2 className="min-w-0 flex-1 truncate text-sm font-semibold">
          {docked
            ? topic.label
            : (picked?.name ?? (pageHelp ? t("help.aboutPage") : t("settingsUi.help.title")))}
        </h2>
        {docked && (
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("settingsUi.help.close")}
            onClick={closeHelp}
          >
            <X />
          </Button>
        )}
      </div>
      {docked ? (
        <Suspense fallback={<p className="p-4 text-muted-foreground">{t("common.loading")}</p>}>
          <HelpBody topic={topic} />
        </Suspense>
      ) : !picked && pageHelp ? (
        <Suspense fallback={<p className="p-4 text-muted-foreground">{t("common.loading")}</p>}>
          <HelpBody topic={{ topic: pageHelp, label: t("help.aboutPage") }} />
        </Suspense>
      ) : (
        <p className="px-4 py-3 text-[13px] text-muted-foreground">
          {picked?.description || t("settingsUi.help.empty")}
        </p>
      )}
    </aside>
  );
}
