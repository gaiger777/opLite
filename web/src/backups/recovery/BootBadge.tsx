import { CircleAlert, CircleCheck } from "lucide-react";
import { useTranslation } from "react-i18next";

import type { Backup } from "@/api/types";
import { formatUtc } from "@/backups/jobs";
import { StatusChip } from "@/components/StatusChip";

/**
 * 부팅 검증 배지(계획 108): 마지막 복구 시험에서 이 백업이 부팅했는지. 시각과 까닭은 툴팁과 화면 읽기용 글에 둔다. 검증한 적이
 * 없으면 "—"다.
 */
export function BootBadge({ backup }: { backup: Backup }) {
  const { t } = useTranslation();
  const boot = backup.status.boot_check;
  if (!boot) {
    return <>—</>;
  }
  const ok = boot.state === "ok";
  const title = t("recoveryChecks.boot.title", { at: formatUtc(boot.at), detail: boot.detail });
  return (
    <span title={title}>
      <StatusChip tone={ok ? "success" : "danger"} icon={ok ? CircleCheck : CircleAlert}>
        {t(ok ? "recoveryChecks.boot.ok" : "recoveryChecks.boot.failed")}
      </StatusChip>
      <span className="sr-only">{title}</span>
    </span>
  );
}
