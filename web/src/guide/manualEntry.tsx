// 도움말(웹 매뉴얼)의 입구: 열림 상태와 볼 단원을 드는 작은 저장소, 머리줄 단추, 처음 열 때 본문 조각을 받는 자리. 첫 화면 묶음에는
// 이 파일만 든다(사용자 2026-12-31 — "클라우드 배우기" 메뉴 대신 상단 도움말 단추와 레이어 팝업).
import { CircleHelp } from "lucide-react";
import { lazy, Suspense, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import { useLocation } from "react-router";

import { Button } from "@/components/ui/button";
import { navOf } from "@/layout/nav";

/** 보일 메뉴 화면의 주소(`/networks`). 매뉴얼에 없는 주소면 첫 단원, 닫혔으면 null */
let shown: string | null = null;
const listeners = new Set<() => void>();

/** 도움말을 화면 `nav`의 단원에서 연다(열려 있으면 단원만 바꾼다). */
export function openManual(nav: string) {
  shown = nav;
  for (const listener of listeners) listener();
}

export function closeManual() {
  shown = null;
  for (const listener of listeners) listener();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** 머리줄의 도움말 단추: 지금 보는 화면의 단원에서 연다. */
export function ManualButton() {
  const { t } = useTranslation();
  const { pathname } = useLocation();
  return (
    <Button
      variant="ghost"
      aria-label={t("help.title")}
      aria-haspopup="dialog"
      title={t("help.title")}
      onClick={() => openManual(navOf(pathname)?.page?.to ?? "/")}
    >
      <CircleHelp />
      <span className="hidden lg:inline">{t("help.title")}</span>
    </Button>
  );
}

const Manual = lazy(async () => {
  const [m, guide, help] = await Promise.all([
    import("@/guide/Manual"),
    import("@/guide/strings"),
    import("@/help/strings"),
  ]);
  await Promise.all([guide.loadPageGuideStrings(), help.loadHelpStrings()]);
  return { default: m.Manual };
});

/** 셸에 하나 */
export function ManualHost() {
  const nav = useSyncExternalStore(
    subscribe,
    () => shown,
    () => null,
  );
  return (
    nav !== null && (
      <Suspense fallback={null}>
        <Manual nav={nav} />
      </Suspense>
    )
  );
}
