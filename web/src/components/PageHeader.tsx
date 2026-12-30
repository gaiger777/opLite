import { cn } from "cn";
import { BookOpen, Info, X } from "lucide-react";
import { lazy, Suspense, useContext, useState } from "react";
import { useTranslation } from "react-i18next";

import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { InfoButton } from "@/components/InfoButton";
import { navOf, pageTitleKey } from "@/layout/nav";
import { TabsSlotContext } from "@/layout/PageTabs";
import { loadPageGuideStrings } from "@/guide/strings";
import { useRegisterPageTopic } from "@/help/pageTopic";
import { loadHelpStrings } from "@/help/strings";
import { readPref, readUserPref, removePref, writePref, writeUserPref } from "@/lib/prefs";

/** "이 화면" 안내(계획 116): 문구와 함께 늦게 받는다(첫 화면 묶음에 넣지 않음) */
const PageGuide = lazy(() =>
  Promise.all([import("@/guide/PageGuide"), loadPageGuideStrings(), loadHelpStrings()]).then(
    ([m]) => ({
      default: m.PageGuide,
    }),
  ),
);

/** 화면 소개를 접었는지(사용자별 — 한 브라우저를 여럿이 써도 남의 것이 넘어가지 않게) */
function useIntroClosed(help: string | undefined) {
  const user = useOptionalPrincipal()?.user;
  const key = `intro.${help}`;
  const [closed, setClosed] = useState(
    () => help !== undefined && (user ? readUserPref(user, key) : readPref(key)) === "closed",
  );
  const close = () => {
    setClosed(true);
    if (user) {
      writeUserPref(user, key, "closed");
    } else {
      writePref(key, "closed");
    }
  };
  return [closed, close] as const;
}

/**
 * "이 화면" 안내를 접었는지(사용자별 — 처음엔 펼침, 접으면 기억, 다시 열 수 있음). 값 `closed`는 한 줄 안내이던 때(계획 116)에 접은
 * 것이라 그림과 설명이 든 새 안내(계획 198)는 한 번 다시 펼친다 — 새로 접은 것은 `hidden`이다.
 */
function useGuideClosed(nav: string | undefined) {
  const user = useOptionalPrincipal()?.user;
  const key = `guide.${nav}`;
  const read = () => (user ? readUserPref(user, key) : readPref(key)) === "hidden";
  const [closed, setClosed] = useState(read);
  const set = (value: boolean) => {
    setClosed(value);
    if (user) {
      writeUserPref(user, key, value ? "hidden" : "open");
    } else if (value) {
      writePref(key, "hidden");
    } else {
      removePref(key);
    }
  };
  return [closed, set] as const;
}

interface Common {
  /** 제목 옆 상태 칩(제목 글에는 넣지 않는다 — 홈의 클러스터 상태) */
  badge?: React.ReactNode;
  description?: React.ReactNode;
  actions?: React.ReactNode;
  id?: string;
  /** 화면 이름(도움말 주제 `<help>.page`, 소개 접기 기억의 키). `nav`를 준 화면은 메뉴 표의 주제가 기본이다. */
  help?: string;
  /** "이 화면은?" 소개 한 단락: 무엇을 하는 화면이고 언제 쓰나 */
  intro?: string;
}

/** 제목은 둘 가운데 하나로만 준다: 제 이름(`title`)이거나 메뉴 표의 화면(`nav`). */
type Props = Common &
  (
    | {
        /** 제목(상세·만들기·오류 화면의 제 이름) */
        title: React.ReactNode;
        nav?: never;
        /** 메뉴 표의 이름을 제목으로 쓰지 않지만 안내는 보이는 화면의 주소(홈 — 제목이 클러스터 이름, 흐름·제안 탭) */
        guide?: string;
      }
    | {
        /**
         * 이 화면의 목록 주소(`/networks`) — 사이드바·탭이 여는 화면은 이것을 준다. 제목을 메뉴 표(`nav.ts`)의 그 화면
         * 이름에서 읽어 화면 안 탭 = 제목 = 이동 경로 끝이 한 키에서 나온다(계획 85 이름 규칙,
         * `layout/naming.test.tsx`가 모든 화면을 지킨다). 메뉴 표에 없는 주소면 개발·시험에서 던진다.
         */
        nav: string;
        title?: never;
        /** `false`면 안내를 두지 않는다(그 화면이 곧 안내인 학습 경로) */
        guide?: false;
      }
  );

/** `nav` 주소의 화면 이름(번역 키). 메뉴 표에 그 화면이 없으면 개발·시험에서는 던진다(오타로 빈 제목이 나가지 않게). */
export function navTitleKey(nav: string): string | undefined {
  const hit = navOf(nav);
  if (hit?.page?.to === nav) {
    return pageTitleKey(hit);
  }
  if (import.meta.env.DEV || import.meta.env.MODE === "test") {
    throw new Error(`PageHeader nav="${nav}" is not a page in layout/nav.ts`);
  }
  return hit ? pageTitleKey(hit) : undefined;
}

/**
 * 화면 머리: 제목(h1, 22px — 계획 80)과 오른쪽 동작 한 줄, 밑에 짧은 설명, 그 아래 화면 안 탭(셸이 이 자리에 그린다 —
 * 리뷰 1 중요 1). 이동 경로는 셸이 그리므로 화면은 이것만 둔다(설계 §6·§8.2 5). `help`(화면 이름)를 주면 제목 옆 ⓘ가 "이 화면은?" 도움말(`helpInfo.<help>.page`)을
 * 열고, `intro`는 처음에 펼친 소개 한 단락이다 — 접으면 기억한다(계획 77-4).
 */
export function PageHeader({
  title: given,
  nav,
  badge,
  description,
  actions,
  id,
  help: givenHelp,
  intro,
  guide: givenGuide,
}: Props) {
  const { t } = useTranslation();
  const key = nav === undefined ? undefined : navTitleKey(nav);
  const title = given ?? (key ? t(key) : "");
  const guideOf = givenGuide === false ? undefined : (givenGuide ?? nav);
  const help = givenHelp ?? (guideOf === undefined ? undefined : navOf(guideOf)?.page?.help);
  const [closed, close] = useIntroClosed(help);
  const [guideClosed, setGuideClosed] = useGuideClosed(guideOf);
  const tabsSlot = useContext(TabsSlotContext);
  useRegisterPageTopic(help && `${help}.page`);
  // 부제가 있으면 소개 띠는 두지 않는다(같은 말을 두 번 — 리뷰 1 중요 1). 소개는 제목 옆 ⓘ에 남는다.
  // 메뉴 화면은 소개 띠 대신 "이 화면" 안내(계획 116·198 — 그림 · 설명 · 시작 단계)
  const band = nav === undefined && guideOf === undefined && intro && !closed && !description;
  return (
    <div className="flex flex-col gap-1">
      {/* 줄 높이는 단추 높이 이상 — 오른쪽 동작이 있든 없든 제목 줄과 그 아래 탭의 자리가 화면마다 같다 */}
      <div className="flex min-h-(--control-h) flex-wrap items-center justify-between gap-2">
        <div
          className={cn(
            "flex min-w-0 items-center gap-1.5",
            // 상태 칩이 있으면 좁은 폭에서 다음 줄로 넘긴다(다른 화면의 머리는 그대로)
            badge != null && badge !== false && "flex-wrap gap-x-2 gap-y-1",
          )}
        >
          <h1 id={id} className="text-[22px] leading-tight font-[650] tracking-[-0.015em]">
            {title}
          </h1>
          {badge}
          {help && (
            <InfoButton
              topic={`${help}.page`}
              label={
                typeof title === "string"
                  ? t("help.aboutPageOf", { name: title })
                  : t("help.aboutPage")
              }
              line={intro}
            />
          )}
          {guideOf !== undefined && guideClosed && (
            <button
              type="button"
              data-guide-open
              onClick={() => setGuideClosed(false)}
              className="flex items-center gap-1 rounded px-1.5 py-0.5 text-xs text-muted-foreground outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <BookOpen aria-hidden className="size-3.5" />
              {t("help.pageGuide")}
            </button>
          )}
        </div>
        {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
      </div>
      {description && <p className="text-[13.5px] text-muted-foreground">{description}</p>}
      {/* 화면 안 탭 자리: 제목·설명 아래(셸이 채운다, 없으면 비어 숨는다) */}
      <div ref={tabsSlot} className="mt-2 empty:hidden" />
      {guideOf !== undefined && help && !guideClosed && (
        <Suspense fallback={null}>
          <PageGuide nav={guideOf} help={help} onClose={() => setGuideClosed(true)} />
        </Suspense>
      )}
      {band && (
        // 중립 회색 한 줄(브랜드 파랑과 다투지 않게 — 리뷰 1 중요 1). 접으면 기억한다.
        <div
          data-page-intro
          className="mt-1 flex items-start gap-2 rounded-md bg-muted/70 px-3 py-2 text-[13px] text-muted-foreground"
        >
          <Info aria-hidden className="mt-0.5 size-3.5 shrink-0" />
          <p className="min-w-0 flex-1">{intro}</p>
          {help && (
            <button
              type="button"
              aria-label={t("help.closeIntro")}
              onClick={close}
              className="-m-1 rounded p-1 outline-none hover:bg-foreground/5 focus-visible:ring-2 focus-visible:ring-ring"
            >
              <X aria-hidden className="size-3.5" />
            </button>
          )}
        </div>
      )}
    </div>
  );
}
