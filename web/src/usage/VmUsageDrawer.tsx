import { useTranslation } from "react-i18next";

import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import type { Period } from "@/usage/api";
import { VmUsageView } from "@/usage/VmUsageView";

/**
 * 지운 VM의 사용량(설계 §10.2·§7.2 — VM 상세가 없으므로): VM 모니터 › 사용량과 같은 부품을 넓은 서랍(T2)에. 기간은 사용량 화면의
 * 기간 그대로다. 주소 `?vm=<id>`로 열려 링크를 나눌 수 있다.
 */
export function VmUsageDrawer({
  vm,
  name,
  period,
  onClose,
}: {
  vm: string;
  name: string;
  period: Period;
  onClose(): void;
}) {
  const { t } = useTranslation();
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="xl" className="gap-0 overflow-y-auto">
        <SheetHeader>
          <SheetTitle className="pr-8">{t("usage.openVm", { name })}</SheetTitle>
          <SheetDescription>{t("usage.vm.drawerDescription")}</SheetDescription>
        </SheetHeader>
        <div className="px-4 pb-6">
          <VmUsageView vmKey={vm} period={period} />
        </div>
      </SheetContent>
    </Sheet>
  );
}
