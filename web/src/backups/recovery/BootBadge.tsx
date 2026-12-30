import { CircleAlert, CircleCheck } from "lucide-react";
import { useTranslation } from "react-i18next";

import type { Backup } from "@/api/types";
import { formatUtc } from "@/backups/jobs";
import { HintText } from "@/components/Hint";
import { StatusChip } from "@/components/StatusChip";
import { stateHint } from "@/stateHints/stateHint";

/**
 * 부팅 검증 배지(계획 108): 마지막 복구 시험에서 이 백업이 부팅했는지. 시각과 까닭은 툴팁에 둔다. 검증한 적이 없으면
 * "—"다.
 */
export function BootBadge({ backup }: { backup: Backup }) {
  const { t } = useTranslation();
  const boot = backup.status.boot_check;
  if (!boot) {
    return <HintText hint={stateHint("backup.bootNever")}>—</HintText>;
  }
  const ok = boot.state === "ok";
  const title = t("recoveryChecks.boot.title", { at: formatUtc(boot.at), detail: boot.detail });
  return (
    <StatusChip
      tone={ok ? "success" : "danger"}
      icon={ok ? CircleCheck : CircleAlert}
      hint={
        ok ? (
          title
        ) : (
          <>
            {title} {stateHint("backup.bootFailed")}
          </>
        )
      }
    >
      {t(ok ? "recoveryChecks.boot.ok" : "recoveryChecks.boot.failed")}
    </StatusChip>
  );
}
