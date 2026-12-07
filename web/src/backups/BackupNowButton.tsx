// "지금 백업" 단추(만들기 개편 CX-6): 누르면 단추에 붙은 팝오버에 빠른 카드(`backups/create/BackupNow.tsx` — 작성기 조각과 문구는
// 처음 열 때 받는다). VM 상세(개요·백업 탭)는 그 VM, 백업 목록은 VM을 고르는 카드다.
import { Archive } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";

import type { Vm } from "@/api/types";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";

const BackupNowCard = lazy(() => import("@/backups/create/load").then((m) => m.loadBackupNow()));

export function BackupNowButton({
  vm,
  choices,
  disabled,
  variant = "outline",
  size,
}: {
  vm?: Vm;
  choices?: readonly Vm[];
  disabled?: boolean;
  variant?: "outline" | "default";
  size?: "sm";
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button variant={variant} size={size} disabled={disabled}>
          <Archive />
          {t("backups.create")}
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        aria-label={vm ? t("backups.createTitle", { name: vm.name }) : t("backups.nowTitle")}
        className="w-[min(26rem,calc(100vw-2rem))] p-3"
      >
        <Suspense fallback={null}>
          <BackupNowCard vm={vm} choices={choices} onClose={() => setOpen(false)} />
        </Suspense>
      </PopoverContent>
    </Popover>
  );
}
