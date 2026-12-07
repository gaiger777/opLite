// 폴더 만들기 단추(만들기 개편 CX-5): 누르면 단추에 붙은 팝오버에 빠른 카드(`folder.tsx` — 작성기 조각과 문구는 처음 열 때 받는다).
import { lazy, type ReactNode, Suspense, useState } from "react";

import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import type { QuickFolder as Card } from "@/folders/create/folder";

const QuickFolder = lazy(() => import("@/accounts/create/load").then((m) => m.quickFolder()));

export function FolderButton({
  label,
  icon,
  ...card
}: { label: string; icon: ReactNode } & Omit<Parameters<typeof Card>[0], "onClose">) {
  const [open, setOpen] = useState(false);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button variant="outline">
          {icon}
          {label}
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        aria-label={card.title}
        className="w-[min(24rem,calc(100vw-2rem))] p-0"
      >
        <Suspense fallback={null}>
          <QuickFolder {...card} onClose={() => setOpen(false)} />
        </Suspense>
      </PopoverContent>
    </Popover>
  );
}
