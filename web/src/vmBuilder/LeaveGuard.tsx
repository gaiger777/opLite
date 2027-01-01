// 만들기 화면을 떠나면 입력한 값이 사라지므로 먼저 묻는다(왼쪽 메뉴·취소·VM↔컨테이너). 탭 닫기·새로 고침은 브라우저가 묻는다.
import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { useBlocker } from "react-router";

import { ConfirmDialog } from "@/components/ConfirmDialog";

/** `when`이 참인 동안(입력한 값이 있고 보내는 중이 아님) 다른 화면으로 가기 전에 묻는다. */
export function LeaveGuard({ when }: { when: boolean }) {
  const { t } = useTranslation();
  const blocker = useBlocker(({ currentLocation: now, nextLocation: next }) => {
    const kind = (search: string) => new URLSearchParams(search).get("kind");
    return (
      when &&
      // 세션이 끝나 로그인으로 보내는 것은 막지 않는다
      !next.pathname.startsWith("/login") &&
      (now.pathname !== next.pathname || kind(now.search) !== kind(next.search))
    );
  });
  useEffect(() => {
    if (!when) return;
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [when]);
  return (
    <ConfirmDialog
      open={blocker.state === "blocked"}
      onOpenChange={(open) => {
        if (!open && blocker.state === "blocked") blocker.reset();
      }}
      title={t("forms.discardTitle")}
      description={t("vmBuilder.page.leave")}
      confirmLabel={t("forms.discard")}
      onConfirm={async () => blocker.proceed?.()}
    />
  );
}
