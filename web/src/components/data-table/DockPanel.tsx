import { XIcon } from "lucide-react";
import { Dialog as DialogPrimitive } from "radix-ui";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";

/** 표 옆 상세 판을 둘 만큼 넓은 창(계획 110-5 — 그보다 좁으면 서랍) */
const WIDE = "(min-width: 1280px)";

export function useWide(): boolean {
  const [wide, setWide] = useState(() => window.matchMedia(WIDE).matches);
  useEffect(() => {
    const media = window.matchMedia(WIDE);
    const change = () => setWide(media.matches);
    media.addEventListener("change", change);
    return () => media.removeEventListener("change", change);
  }, []);
  return wide;
}

/**
 * 목록 옆 상세 판(계획 110-5, 설계 D2): 미리 보기 서랍과 같은 내용(`SheetHeader`·`SheetTitle`을 그대로 쓰도록 대화상자 문맥을
 * 주되 모달이 아니다)을 표 오른쪽에 붙여 둔다. 목록을 누르거나 `j`/`k`로 옮겨도 닫히지 않고, 초점을 빼앗지 않으며, `Esc`·닫기
 * 단추로 닫는다. `data-peek`이라 목록 단축키가 판이 열린 채로도 돈다.
 */
export function DockPanel({ children, onClose }: { children: React.ReactNode; onClose(): void }) {
  const { t } = useTranslation();
  return (
    <DialogPrimitive.Root open modal={false} onOpenChange={(open) => !open && onClose()}>
      <DialogPrimitive.Content
        data-peek=""
        data-dock-panel=""
        onOpenAutoFocus={(e) => e.preventDefault()}
        onCloseAutoFocus={(e) => e.preventDefault()}
        // 목록을 누르는 것은 바깥 누르기가 아니다(줄을 바꾼다)
        onInteractOutside={(e) => e.preventDefault()}
        className="sticky top-4 max-h-[calc(100dvh-7rem)] min-w-0 overflow-y-auto rounded-xl border bg-card shadow-sm outline-none"
      >
        {children}
        <DialogPrimitive.Close asChild>
          <Button
            variant="ghost"
            size="icon-sm"
            className="absolute top-3 right-3"
            aria-label={t("table.closeDetail")}
          >
            <XIcon />
          </Button>
        </DialogPrimitive.Close>
      </DialogPrimitive.Content>
    </DialogPrimitive.Root>
  );
}
