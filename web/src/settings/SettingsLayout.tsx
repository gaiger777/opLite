import { cn } from "cn";
import {
  BadgeCheck,
  Bell,
  Code,
  Cpu,
  Lock,
  ShieldCheck,
  SlidersHorizontal,
  Upload,
} from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, Outlet, useLocation } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { GROUPS, pageVisible } from "@/layout/nav";

/** 목차 한 칸: 설정 화면의 카드(`card`) 또는 다른 설정 화면(`to`) */
interface TocEntry {
  key: string;
  icon: typeof Bell;
  card?: string;
  to?: string;
}

/** 설계 §6 목차: 클러스터(설정 화면의 카드) / 연결 / 보안 */
const TOC: { key: string; entries: TocEntry[] }[] = [
  {
    key: "cluster",
    entries: [
      { key: "general", icon: SlidersHorizontal, card: "general" },
      { key: "updates", icon: Upload, card: "updates" },
      { key: "ha", icon: ShieldCheck, card: "ha" },
      { key: "cpu", icon: Cpu, card: "cpu" },
    ],
  },
  {
    key: "connect",
    entries: [
      { key: "notifications", icon: Bell, to: "/settings/notifications" },
      { key: "monitoring", icon: Code, card: "monitoring" },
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

/** 설정 화면에서 지금 보이는 카드(위에서 처음 보이는 것). 관찰을 못 하는 환경(jsdom)에서는 주소의 해시다. */
function useCurrentCard(enabled: boolean) {
  const { hash } = useLocation();
  const [card, setCard] = useState<string | null>(null);
  useEffect(() => {
    if (!enabled || typeof IntersectionObserver === "undefined") {
      return;
    }
    const seen = new Map<string, boolean>();
    const observer = new IntersectionObserver(
      (records) => {
        for (const r of records) {
          seen.set((r.target as HTMLElement).dataset.settingsCard!, r.isIntersecting);
        }
        const first = [...document.querySelectorAll<HTMLElement>("[data-settings-card]")].find(
          (el) => seen.get(el.dataset.settingsCard!),
        );
        setCard(first?.dataset.settingsCard ?? null);
      },
      { rootMargin: "0px 0px -60% 0px" },
    );
    // 카드는 설정을 읽은 뒤에 그려진다 — 잠깐 뒤에 찾는다.
    const timer = window.setTimeout(() => {
      document.querySelectorAll("[data-settings-card]").forEach((el) => observer.observe(el));
    }, 300);
    return () => {
      window.clearTimeout(timer);
      observer.disconnect();
    };
  }, [enabled]);
  return card ?? (hash.startsWith("#card-") ? hash.slice(6) : null);
}

/**
 * 설정 화면들(일반 `/settings`·알림 받을 곳·보안·인증서)의 틀(계획 80-8 — 설계 §6): 왼쪽 목차가 화면 안 탭을 대신한다.
 * 클러스터 카드는 `/settings`의 카드로 가고, 다른 화면은 그 화면으로 간다. 휴대폰에서는 위의 가로 칩 줄이다.
 */
export function SettingsLayout() {
  const { t } = useTranslation();
  const gate = usePermissions();
  const { pathname } = useLocation();
  const onGeneral = pathname.replace(/\/+$/, "") === "/settings";
  const current = useCurrentCard(onGeneral);
  const generalVisible = pageVisible(SETTINGS_PAGES[0]!, gate);
  const visible = (entry: TocEntry) => {
    if (entry.card) {
      return generalVisible;
    }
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
                  // 다른 화면으로 가는 항목은 메뉴 표의 화면 이름을 그대로 쓴다(목차 = 제목 = 이동 경로 끝 — 계획 85)
                  const page = SETTINGS_PAGES.find((p) => p.to === entry.to);
                  const label = page ? t(page.key) : t(`settingsUi.toc.${entry.key}`);
                  const body = (
                    <>
                      <Icon aria-hidden className="size-4" />
                      {label}
                    </>
                  );
                  if (entry.card) {
                    const here = onGeneral && current === entry.card;
                    return (
                      <li key={entry.key} className="shrink-0">
                        {onGeneral ? (
                          <a
                            href={`#card-${entry.card}`}
                            aria-current={here ? "location" : undefined}
                            className={link}
                          >
                            {body}
                          </a>
                        ) : (
                          <Link to={`/settings#card-${entry.card}`} className={link}>
                            {body}
                          </Link>
                        )}
                      </li>
                    );
                  }
                  return (
                    <li key={entry.key} className="shrink-0">
                      <Link
                        to={entry.to!}
                        aria-current={pathname.startsWith(entry.to!) ? "page" : undefined}
                        className={link}
                      >
                        {body}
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
