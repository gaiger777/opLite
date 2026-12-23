import { ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import { openHelp } from "@/help/help";

/**
 * 백업·저장소 화면 머리의 "랜섬웨어 대비" 단추(계획 85-7 — 주 동작 자리는 "지금 백업"·"백업 저장소 만들기"; 항목 하나뿐인 ⋯ 메뉴
 * 대신 바로 보이는 단추): 도움말 패널(`helpInfo.ransomware.page`)에 위협 세 줄, 권하는 구성(S3 객체 잠금 버킷 + 불변 정책 + DR
 * 받는 쪽 정책)과 그림을 연다(계획 78 §6).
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
