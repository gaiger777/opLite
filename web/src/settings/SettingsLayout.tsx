import { cn } from "cn";
import { BadgeCheck, Bell, Lock, SlidersHorizontal, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, Outlet, useLocation } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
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
  { key: "cluster", entries: [{ key: "general", icon: SlidersHorizontal, to: "/settings" }] },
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
      { key: "certificates", icon: BadgeCheck, to: "/settings/certificates" },
    ],
  },
];

const SETTINGS_PAGES = GROUPS.flatMap((g) => g.items).find((i) => i.id === "settings")!.pages;

/**
 * 설정 화면들(일반 `/settings`·알림 받을 곳·보안·인증서)의 틀(계획 80-8 — 설계 §6): 왼쪽 목차가 화면 안 탭을 대신한다.
 * 화면마다 한 칸이다. 휴대폰에서는 위의 가로 칩 줄이다.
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
  return (
    <div className="grid grid-cols-1 gap-4 lg:grid-cols-[200px_minmax(0,1fr)] lg:gap-7">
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
      <div className="min-w-0">
        <Outlet />
      </div>
    </div>
  );
}
