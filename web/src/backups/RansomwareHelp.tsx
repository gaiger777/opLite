import { ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { openHelp } from "@/help/help";

/**
 * 백업·저장소 화면 머리의 "랜섬웨어 대비"(계획 78 §6): 도움말 패널(`helpInfo.ransomware.page`)에 위협 세 줄, 권하는 구성
 * (S3 객체 잠금 버킷 + 불변 정책 + DR 받는 쪽 정책)과 그림을 연다.
 */
export function RansomwareHelpButton() {
  const { t } = useTranslation();
  return (
    <Button
      variant="outline"
      aria-haspopup="dialog"
      onClick={() => openHelp({ topic: "ransomware.page", label: t("help.ransomware.button") })}
    >
      <ShieldCheck />
      {t("help.ransomware.button")}
    </Button>
  );
}
