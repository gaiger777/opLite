// "용어 그림 설명" 단추: 누르면 네트워크 쉽게 보기 창을 주제 `topic`에서 연다. 창(그림·문구)은 처음 누를 때 받는다.
// 창은 단추의 React 자식이라 고르기 창(팝오버)·작성기 서랍 안에서 열어도 그 창을 닫지 않는다.
import { CircleHelp } from "lucide-react";
import { lazy, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { loadNetGuideStrings } from "@/networks/guide/strings";
import type { GuideTopic } from "@/networks/guide/topics";

const NetworkGuide = lazy(async () => {
  const [module] = await Promise.all([
    import("@/networks/guide/NetworkGuide"),
    loadNetGuideStrings(),
  ]);
  return { default: module.NetworkGuide };
});

export function NetworkGuideButton({ topic }: { topic: GuideTopic }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  // 연 횟수: 열 때마다 창을 새로 그려 주제를 `topic`으로 되돌린다. 닫은 뒤에도 그려 둔다(닫기가 초점을 단추로 돌린다).
  const [opened, setOpened] = useState(0);
  const ref = useRef<HTMLButtonElement>(null);
  return (
    <>
      <button
        ref={ref}
        type="button"
        aria-haspopup="dialog"
        className="flex items-center gap-1.5 self-start rounded-md px-2 py-1 text-sm font-medium text-muted-foreground hover:bg-muted hover:text-foreground"
        onClick={() => {
          setOpen(true);
          setOpened((n) => n + 1);
        }}
      >
        <CircleHelp className="size-4" aria-hidden />
        {t("networks.guideOpen")}
      </button>
      {opened > 0 && (
        <Suspense fallback={null}>
          <NetworkGuide
            key={opened}
            open={open}
            topic={topic}
            onClose={() => setOpen(false)}
            returnFocus={ref}
          />
        </Suspense>
      )}
    </>
  );
}
