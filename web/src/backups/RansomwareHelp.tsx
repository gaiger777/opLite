import { ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";

import { ACTION_ICONS } from "@/components/icons";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { openHelp } from "@/help/help";

/**
 * 백업·저장소 화면 머리의 ⋯ 메뉴(계획 85-7 — 주 동작 자리는 "지금 백업"·"백업 저장소 만들기"): "랜섬웨어 대비"는 도움말 패널
 * (`helpInfo.ransomware.page`)에 위협 세 줄, 권하는 구성(S3 객체 잠금 버킷 + 불변 정책 + DR 받는 쪽 정책)과 그림을 연다(계획 78 §6).
 */
export function RansomwareHelpMenu() {
  const { t } = useTranslation();
  const More = ACTION_ICONS.more;
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger asChild>
        <Button variant="ghost" size="icon" aria-label={t("backups.moreActions")}>
          <More />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="min-w-52">
        <DropdownMenuItem
          aria-haspopup="dialog"
          onSelect={() =>
            openHelp({ topic: "ransomware.page", label: t("help.ransomware.button") })
          }
        >
          <ShieldCheck />
          {t("help.ransomware.button")}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
