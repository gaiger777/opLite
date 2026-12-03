import { X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { usePermissions } from "@/auth/usePermissions";
import { Button } from "@/components/ui/button";
import { useNudge } from "@/overcommit/model";

/**
 * 오버커밋 권유 한 줄(계획 86-4 — 설계 §4.4): 업그레이드한 클러스터(`overcommit_suggested` — 모든 노드가 기능을 아는데 한도가
 * 없음)의 홈 자원 줄 아래. 설정을 바꿀 수 있는 사람에게만, 닫으면 이 사용자에게 다시 보이지 않는다(설정 화면의 권유와 같은 열쇠).
 */
export function OvercommitNudge({ suggested }: { suggested: boolean | undefined }) {
  const { t } = useTranslation();
  const nudge = useNudge(suggested);
  const write = usePermissions().can("write", "settings");
  if (!nudge.shown || !write) return null;
  return (
    <div
      data-overcommit-nudge
      className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg border border-dashed px-3 py-2 text-xs"
    >
      <p className="min-w-0 flex-1 basis-64 text-muted-foreground">{t("home.oc.nudge")}</p>
      <Link
        to="/settings#card-overcommit"
        className="font-medium text-brand-fg underline-offset-4 hover:underline"
      >
        {t("home.oc.nudgeOpen")}
      </Link>
      <Button
        type="button"
        variant="ghost"
        size="icon-xs"
        aria-label={t("home.oc.nudgeDismiss")}
        title={t("home.oc.nudgeDismiss")}
        onClick={nudge.dismiss}
      >
        <X />
      </Button>
    </div>
  );
}
