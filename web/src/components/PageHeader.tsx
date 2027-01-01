import { cn } from "cn";
import { useContext, useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { InfoButton } from "@/components/InfoButton";
import { navOf, pageTitleKey } from "@/layout/nav";
import { TabsSlotContext } from "@/layout/PageTabs";
import { useRegisterPageTopic } from "@/help/pageTopic";

interface Common {
  /** 제목 옆 상태 칩(제목 글에는 넣지 않는다 — 홈의 클러스터 상태) */
  badge?: React.ReactNode;
  actions?: React.ReactNode;
  id?: string;
  /** 화면 이름(도움말 주제 `<help>.page`). `nav`를 준 화면은 메뉴 표의 주제가 기본이다. */
  help?: string;
  /** 화면 소개 한 단락 — ⓘ 패널의 맨 위에 보인다 */
  intro?: string;
}

/** 제목은 둘 가운데 하나로만 준다: 제 이름(`title`)이거나 메뉴 표의 화면(`nav`). */
type Props = Common &
  (
    | {
        /** 제목(상세·만들기·오류 화면의 제 이름) */
        title: React.ReactNode;
        nav?: never;
        /** 제목 아래 한 줄: 이 대상의 상태·사실 */
        description?: React.ReactNode;
      }
    | {
        /**
         * 이 화면의 목록 주소(`/networks`) — 사이드바·탭이 여는 화면은 이것을 준다. 제목을 메뉴 표(`nav.ts`)의 그 화면
         * 이름에서 읽어 화면 안 탭 = 제목 = 이동 경로 끝이 한 키에서 나온다(계획 85 이름 규칙,
         * `layout/naming.test.tsx`가 모든 화면을 지킨다). 메뉴 표에 없는 주소면 개발·시험에서 던진다.
         */
        nav: string;
        title?: never;
        /** 화면 안 탭의 자리가 화면마다 같게 제목 아래에 글을 두지 않는다. 설명은 `intro`(ⓘ 패널)로 준다(사용자 2027-01-01). */
        description?: never;
      }
  );

/** 제목과 단추 사이(`gap-2`) */
const GAP = 8;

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
 * 단추가 제목 줄에 들어가지 않는지(휴대폰의 단추 여럿). 그러면 단추를 탭 아래에 둔다 — 제목 아래로 넘기면 그 화면만 탭이 내려가
 * 메뉴 안에서 탭을 옮길 때 자리가 튄다.
 */
function useButtonsBelow(enabled: boolean) {
  const box = useRef<HTMLDivElement>(null);
  const name = useRef<HTMLDivElement>(null);
  const buttons = useRef<HTMLDivElement>(null);
  const [below, setBelow] = useState(false);
  useLayoutEffect(() => {
    if (!enabled) {
      return;
    }
    const all = [box.current!, name.current!, buttons.current!] as const;
    const measure = () => {
      const [outer, title, bar] = all;
      setBelow(title.offsetWidth + GAP + bar.offsetWidth > outer.clientWidth);
    };
    measure();
    const observer = new ResizeObserver(measure);
    all.forEach((el) => observer.observe(el));
    return () => observer.disconnect();
  }, [enabled]);
  return { box, name, buttons, below: enabled && below };
}

/**
 * 화면 머리: 제목(h1, 22px — 계획 80)과 오른쪽 동작 한 줄, 메뉴에 없는 화면은 밑에 상태 한 줄, 그 아래 화면 안 탭(셸이 이 자리에 그린다 —
 * 리뷰 1 중요 1). 이동 경로는 셸이 그리므로 화면은 이것만 둔다(설계 §6·§8.2 5). 화면 설명은 본문 자리를 쓰지 않고 제목 옆 ⓘ가 오른쪽
 * 도움말 패널(`helpInfo.<help>.page` — 그림 · 설명 · 시작 단계)로 연다(사용자 2026-12-31).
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
}: Props) {
  const { t } = useTranslation();
  const menu = nav !== undefined;
  const key = menu ? navTitleKey(nav) : undefined;
  const title = given ?? (key ? t(key) : "");
  const help = givenHelp ?? (nav === undefined ? undefined : navOf(nav)?.page?.help);
  const tabsSlot = useContext(TabsSlotContext);
  useRegisterPageTopic(help && `${help}.page`);
  const { box, name, buttons, below } = useButtonsBelow(menu && !!actions);
  return (
    <div ref={box} className="flex flex-col gap-1">
      {/* 줄 높이는 단추 높이 이상 — 오른쪽 동작이 있든 없든 제목 줄과 그 아래 탭의 자리가 화면마다 같다 */}
      <div
        className={cn(
          "flex min-h-(--control-h) flex-wrap items-center justify-between gap-2",
          below && "contents",
        )}
      >
        <div
          ref={name}
          className={cn(
            "flex min-w-0 items-center gap-1.5",
            below && "min-h-(--control-h) self-start",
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
        </div>
        {actions && (
          <div
            ref={buttons}
            className={cn("flex flex-wrap items-center gap-2", below && "order-1 mt-2 self-start")}
          >
            {actions}
          </div>
        )}
      </div>
      {description && <p className="text-[13.5px] text-muted-foreground">{description}</p>}
      {/* 화면 안 탭 자리: 제목·설명 아래(셸이 채운다, 없으면 비어 숨는다) */}
      <div ref={tabsSlot} className="mt-2 empty:hidden" />
    </div>
  );
}
