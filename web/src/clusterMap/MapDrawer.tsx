import { useTranslation } from "react-i18next";

import InfraMap from "@/clusterMap/InfraMap";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";

/**
 * 큰 인프라 맵(계획 70)은 화면 이동 대신 홈 오른쪽에서 나오는 넓은 서랍이다(사용자 피드백 — 맵이 두 군데라 겹쳤다). 주소는
 * `/?map=1`(`&focus=`)라 뒤로 가기·링크 공유가 되고, 옛 `/cluster/map`은 이리로 넘긴다. 안은 `InfraMap`의 `page` 모양 그대로
 * (끌어 옮기기·확대·미리 보기 서랍). 늦게 읽는 조각이다.
 */
export function MapDrawer({ onClose }: { onClose(): void }) {
  const { t } = useTranslation();
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent
        side="right"
        data-map-drawer
        className="w-full overflow-y-auto sm:max-w-none md:w-[min(1200px,92vw)]"
        onEscapeKeyDown={(e) => {
          // 그림 안 단계(타일·포트·레일)의 Esc와 끌어 옮기기 취소의 Esc는 그림이 받는다 — 서랍은 그대로.
          // 초점이 서랍 밖이면 위에 겹친 서랍(VM·노드 서랍 등)의 Esc다: Radix는 겹친 층을 기본 우선순위의 다시 그리기에서야
          // 맨 위로 치므로, 막 연 서랍에 바로 온 Esc(느린 브라우저에서 마우스로 열 때)를 이 서랍도 받아 함께 닫혔다.
          const target = e.target instanceof Element ? e.target : null;
          if (
            document.documentElement.hasAttribute("data-dnd-held") ||
            target?.closest("[data-map-inner]") ||
            (target && target !== document.body && !target.closest("[data-map-drawer]"))
          ) {
            e.preventDefault();
          }
        }}
      >
        <SheetHeader className="pr-12">
          <SheetTitle>{t("nav.clusterMap")}</SheetTitle>
          <SheetDescription>{t("clusterMap.hint")}</SheetDescription>
        </SheetHeader>
        <div className="px-4 pb-6">
          <InfraMap variant="page" inSheet />
        </div>
      </SheetContent>
    </Sheet>
  );
}
