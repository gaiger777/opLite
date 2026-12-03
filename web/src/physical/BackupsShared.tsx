// 조용한 주의 한 줄: 백업 풀이 VM 디스크 풀과 같은 디스크(파일시스템)에 있다 — 디스크가 고장 나면 VM 디스크와 그 백업을 함께
// 잃는다. 홈 스토리지 카드·노드 카드·노드 자세히·풀 목록이 같은 글을 쓴다.
import { cn } from "cn";
import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";

export function BackupsShared({ className }: { className?: string }) {
  const { t } = useTranslation();
  return (
    <p
      data-backups-shared
      className={cn(
        "flex min-w-0 items-start gap-1 text-[11px] leading-4 text-muted-foreground",
        className,
      )}
    >
      <TriangleAlert aria-hidden className="mt-px size-3 shrink-0 text-warning" />
      <span>{t("disk.backupsShared")}</span>
    </p>
  );
}
