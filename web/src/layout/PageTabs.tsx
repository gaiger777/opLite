import { cn } from "cn";
import { createContext } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { Link, useLocation } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { useMenuGate } from "@/layout/menuGate";
import { type NavPage, navOf, onListPage, visiblePages } from "@/layout/nav";
import { type PageViews, viewHref } from "@/layout/pageViews";

/**
 * 화면 머리(`PageHeader`)가 제목·설명 아래에 탭 자리를 알린다(리뷰 1 중요 1 — 모든 화면이 제목 → 설명 → 탭 → 도구 줄 차례).
 * 셸이 그 자리에 화면 안 탭을 그리고, 머리가 없는 화면이면 셸의 제자리(본문 위)다.
 */
export const TabsSlotContext = createContext<(slot: HTMLElement | null) => void>(() => {});

/** 항목 탭 하나 */
export interface AreaTab {
  to: string;
  /** 번역 키 */
  key: string;
  current: boolean;
}

/**
 * 주소 `pathname`의 항목 탭(사이드바 항목 하나에 화면이 둘 이상일 때 — 라우터 | 유동 IP). **같은 항목의 어느 화면에서 보아도
 * 같은 탭·같은 차례다**(계획 116 — 사용자: "노드와 용량 계획의 탭 개수가 달라 헷갈려"). 한 화면의 보기(`usePageViews`)는 여기에
 * 끼우지 않고 [`PageViewsBar`]가 따로 그린다. 상세 화면·화면이 하나뿐인 항목·목차 항목(설정)은 없다(null).
 */
export function areaTabs(
  pathname: string,
  gate: Parameters<typeof visiblePages>[1],
  present?: (what: NonNullable<NavPage["present"]>) => boolean,
): AreaTab[] | null {
  const hit = navOf(pathname);
  if (!hit?.page || !onListPage(pathname, hit) || hit.item.toc) {
    return null;
  }
  // 없는 기능의 탭은 뺀다(계획 110-4 `NavPage.present`) — 주소로 연 지금 화면의 탭은 남긴다
  const pages = visiblePages(hit.item, gate).filter(
    (page) => page === hit.page || !page.present || !present || present(page.present),
  );
  if (pages.length < 2) {
    return null;
  }
  return pages.map((page) => ({ to: page.to, key: page.key, current: page === hit.page }));
}

const TAB =
  "flex h-10 items-center border-b-2 border-transparent px-3 text-sm whitespace-nowrap text-muted-foreground hover:text-foreground aria-[current=page]:border-brand aria-[current=page]:font-medium aria-[current=page]:text-foreground";

/**
 * 화면 안 탭: 사이드바 항목 하나에 화면이 둘 이상일 때(라우터 | 유동 IP) 그 목록 화면 위에 보인다. 경로가 바뀌므로
 * `role=tablist`가 아니라 `<nav>`이고 지금 화면은 `aria-current="page"`다. 상세 화면과 보이는 화면이 하나뿐이면 없다.
 * 밑줄은 목록 안쪽 그림자다(스크롤 상자에 테두리를 겹치면 1px 넘쳐 세로 스크롤바가 생겼다). 이 화면의 보기들(계획 110-7)은
 * 탭 줄 아래 보기 고르기(`PageViewsBar`)다 — 탭 줄은 항목의 모든 화면에서 같다(계획 116).
 */
export function PageTabs({
  into,
  views,
}: {
  into?: HTMLElement | null;
  /** 지금 화면의 보기들(`usePageViews`) — 탭 줄 아래 보기 고르기로 */
  views?: PageViews | null;
}) {
  const { t } = useTranslation();
  const gate = usePermissions();
  const { present } = useMenuGate();
  const { pathname, search } = useLocation();
  const hit = navOf(pathname);
  const tabs = areaTabs(pathname, gate, present);
  if (!hit || (!tabs && !views)) {
    return null;
  }
  const content = (
    <div className="flex flex-col gap-3">
      {tabs && (
        <nav aria-label={t("nav.pageTabs", { item: t(hit.item.key) })} className="overflow-x-auto">
          <ul className="flex min-w-max gap-1 shadow-[inset_0_-1px_0_var(--color-border)]">
            {tabs.map((tab) => (
              <li key={tab.to}>
                <Link to={tab.to} aria-current={tab.current ? "page" : undefined} className={TAB}>
                  {t(tab.key)}
                </Link>
              </li>
            ))}
          </ul>
        </nav>
      )}
      {views && <PageViewsBar pathname={pathname} search={search} views={views} />}
    </div>
  );
  return into ? createPortal(content, into) : content;
}

/**
 * 한 화면의 보기 고르기(계획 116): 탭 줄 아래 작은 세그먼트(예측 | HA 대비 | 시뮬레이션). 항목 탭과 모양이 달라 "이 화면 안의
 * 보기"임이 보인다. 보기는 주소(`?tab=`)로 바뀐다.
 */
function PageViewsBar({
  pathname,
  search,
  views,
}: {
  pathname: string;
  search: string;
  views: PageViews;
}) {
  const { t } = useTranslation();
  return (
    <nav aria-label={t("nav.pageViews")} className="overflow-x-auto" data-page-views>
      <ul className="inline-flex min-w-max gap-0.5 rounded-lg bg-muted p-0.5">
        {views.views.map((view) => (
          <li key={view.id}>
            <Link
              to={viewHref(pathname, search, views, view.id)}
              aria-current={view.id === views.current ? "page" : undefined}
              className={cn(
                "flex h-7 items-center rounded-md px-3 text-[13px] whitespace-nowrap text-muted-foreground hover:text-foreground",
                "aria-[current=page]:bg-background aria-[current=page]:font-medium aria-[current=page]:text-foreground aria-[current=page]:shadow-sm",
              )}
            >
              {view.label}
            </Link>
          </li>
        ))}
      </ul>
    </nav>
  );
}
