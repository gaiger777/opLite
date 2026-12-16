import { cn } from "cn";
import { createContext } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { Link, useLocation } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { useMenuGate } from "@/layout/menuGate";
import { navOf, onListPage, visiblePages } from "@/layout/nav";
import { type PageViews, viewHref } from "@/layout/pageViews";

/**
 * 화면 머리(`PageHeader`)가 제목·설명 아래에 탭 자리를 알린다(리뷰 1 중요 1 — 모든 화면이 제목 → 설명 → 탭 → 도구 줄 차례).
 * 셸이 그 자리에 화면 안 탭을 그리고, 머리가 없는 화면이면 셸의 제자리(본문 위)다.
 */
export const TabsSlotContext = createContext<(slot: HTMLElement | null) => void>(() => {});

/**
 * 화면 안 탭: 사이드바 항목 하나에 화면이 둘 이상일 때(라우터 | 유동 IP) 그 목록 화면 위에 보인다. 경로가 바뀌므로
 * `role=tablist`가 아니라 `<nav>`이고 지금 화면은 `aria-current="page"`다. 상세 화면과 보이는 화면이 하나뿐이면 없다.
 * 밑줄은 목록 안쪽 그림자다(스크롤 상자에 테두리를 겹치면 1px 넘쳐 세로 스크롤바가 생겼다).
 */
export function PageTabs({
  into,
  views,
}: {
  into?: HTMLElement | null;
  /** 지금 화면의 보기들(`usePageViews`) — 이 화면의 탭 자리에 들어간다(계획 110-7) */
  views?: PageViews | null;
}) {
  const { t } = useTranslation();
  const gate = usePermissions();
  // 없는 기능의 탭은 뺀다(계획 110-4 `NavPage.present`) — 주소로 연 지금 화면의 탭은 남긴다
  const { present } = useMenuGate();
  const { pathname, search } = useLocation();
  const hit = navOf(pathname);
  const listed = !!hit?.page && onListPage(pathname, hit);
  const pages = listed
    ? visiblePages(hit.item, gate).filter(
        (page) => page === hit.page || !page.present || !present || present(page.present),
      )
    : [];
  // 설정은 화면 왼쪽 목차가 화면들을 잇는다(`SettingsLayout`, 계획 80-8).
  const siblings = pages.length > 1 && !hit?.item.toc;
  if (!hit || (!siblings && !views)) {
    return null;
  }
  // 이 화면의 보기들(계획 110-7)은 이 화면의 탭 자리에 — 형제 화면이 없으면 보기들만
  const tabs: { to: string; label: string; current: boolean }[] = (
    siblings ? pages : [hit.page!]
  ).flatMap((page) =>
    page === hit.page && views
      ? views.views.map((view, i) => ({
          to: viewHref(pathname, search, views, view.id),
          // 형제 화면 사이에서는 첫 보기에 화면 이름을 붙인다(노드 | … | 용량 계획 · 예측 | HA 대비) — 같으면 하나만
          label:
            siblings && i === 0 && view.label !== t(page.key)
              ? `${t(page.key)} · ${view.label}`
              : view.label,
          current: view.id === views.current,
        }))
      : [{ to: page.to, label: t(page.key), current: page === hit.page }],
  );
  const nav = (
    <nav aria-label={t("nav.pageTabs", { item: t(hit.item.key) })} className="overflow-x-auto">
      <ul className="flex min-w-max gap-1 shadow-[inset_0_-1px_0_var(--color-border)]">
        {tabs.map((tab) => (
          <li key={tab.to}>
            <Link
              to={tab.to}
              aria-current={tab.current ? "page" : undefined}
              className={cn(
                "flex h-10 items-center border-b-2 border-transparent px-3 text-sm whitespace-nowrap text-muted-foreground hover:text-foreground",
                "aria-[current=page]:border-brand aria-[current=page]:font-medium aria-[current=page]:text-foreground",
              )}
            >
              {tab.label}
            </Link>
          </li>
        ))}
      </ul>
    </nav>
  );
  return into ? createPortal(nav, into) : nav;
}
