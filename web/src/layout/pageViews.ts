import { createContext, useContext, useLayoutEffect } from "react";

/** 화면 하나의 보기(주소 `?tab=<id>` — 첫 보기는 `?tab` 없이) */
export interface PageView {
  id: string;
  label: string;
}

export interface PageViews {
  views: readonly PageView[];
  current: string;
  /** 보기를 바꿔도 남길 주소 키(사용량의 기간·기준) — 나머지(찾기·정렬·거름·서랍)는 지운다 */
  keep?: readonly string[];
}

/** 셸이 화면 탭 줄에 그릴 보기를 받는다(계획 110-7) */
export const PageViewsContext = createContext<(views: PageViews | null) => void>(() => {});

/**
 * 화면 안의 작은 탭을 두지 않고 그 보기들을 화면 탭 줄에 올린다(계획 110-7, 설계 D3 — 탐색은 사이드바 → 화면 탭 두 겹까지).
 * 같은 항목의 다른 화면이 있으면 이 화면의 탭 자리에 보기들이 들어가고(네트워크 · 영역 · 라우터 …), 없으면 보기들만 탭 줄이다.
 * 보기가 하나뿐이면 탭 줄이 없다. 보기는 주소(`?tab=`)로 바뀐다 — 앞 보기의 찾기·정렬·거름은 따라오지 않는다.
 */
export function usePageViews(
  views: readonly PageView[],
  current: string,
  keep?: readonly string[],
) {
  const set = useContext(PageViewsContext);
  const key = [...views.map((v) => `${v.id}=${v.label}`), ...(keep ?? [])].join("\n");
  useLayoutEffect(() => {
    set(views.length > 1 ? { views, current, keep } : null);
    // 글이 같으면 다시 알리지 않는다(화면이 그릴 때마다 새 배열)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [set, key, current]);
  useLayoutEffect(() => () => set(null), [set]);
}

/** 보기의 주소(`search`는 지금 주소의 것 — `keep` 키만 남긴다) */
export function viewHref(pathname: string, search: string, views: PageViews, id: string): string {
  const now = new URLSearchParams(search);
  const next = new URLSearchParams();
  if (id !== views.views[0]?.id) {
    next.set("tab", id);
  }
  for (const key of views.keep ?? []) {
    for (const value of now.getAll(key)) {
      next.append(key, value);
    }
  }
  const query = next.toString();
  return query ? `${pathname}?${query}` : pathname;
}
