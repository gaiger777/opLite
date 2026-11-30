import { Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";

import { useList } from "@/api/live";
import { Button } from "@/components/ui/button";
import { ImportRun } from "@/imports/ImportPage";
import { ImportError, ImportPhaseBadge } from "@/imports/parts";
import { formatMib } from "@/lib/format";
import { WizardActions } from "@/migrate/WizardSteps";
import type { UploadState } from "@/storage/upload";

/**
 * OVA·ESXi 원본의 마지막 단계 "대상 맞추기"(계획 80 리뷰 1 — 마법사 안에서 끝난다): 가져오기 `name`이 생기기를 기다리고
 * (OVA는 다 올리고 서버가 풀어 본 뒤), 준비되면 가져오기 화면과 같은 실행 폼(이름·풀·네트워크·CPU)을 보인다. 실행하면
 * 진행을 보는 가져오기 화면으로 간다. "나중에"는 이전·가져오기 목록으로 간다(올리기는 알림에서 이어진다).
 */
export function ImportTargetStep({
  name,
  upload,
  onRetry,
}: {
  name: string;
  /** OVA 올리기 상태(ESXi는 없음) */
  upload?: UploadState | null;
  /** 올리기가 실패·취소되었을 때 파일 올리기 단계로 */
  onRetry?(): void;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const imports = useList("vm-import");
  const imp = imports.data?.find((i) => i.name === name);
  const src = imp?.status.source_vm;
  const detail = `/imports/${encodeURIComponent(name)}`;

  return (
    <div className="flex min-w-0 flex-col gap-4">
      <div className="flex flex-col gap-1">
        <h2 id="migrate-step-title" className="text-base font-semibold">
          {t("migrations.target.title")}
        </h2>
        <p className="text-sm text-muted-foreground">{t("migrations.target.description")}</p>
      </div>
      {!imp ? (
        upload?.kind === "failed" || upload?.kind === "cancelled" ? (
          <div className="flex flex-col items-start gap-2">
            <p role="alert" className="text-sm text-destructive">
              {upload.kind === "failed"
                ? t("migrations.target.failed", { name, error: upload.error })
                : t("migrations.target.cancelled", { name })}
            </p>
            {onRetry && (
              <Button type="button" variant="outline" size="sm" onClick={onRetry}>
                {t("migrations.target.retry")}
              </Button>
            )}
          </div>
        ) : upload?.kind === "sending" ? (
          <div className="flex max-w-md flex-col gap-1.5">
            <p role="status" className="text-sm text-muted-foreground">
              {t("migrations.target.uploading", { name })}
            </p>
            <div
              role="progressbar"
              aria-label={t("migrations.target.progress", { name })}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={upload.percent}
              className="h-1.5 overflow-hidden rounded-full bg-muted"
            >
              <div className="h-full bg-brand" style={{ width: `${upload.percent}%` }} />
            </div>
          </div>
        ) : (
          <p role="status" className="flex items-center gap-2 text-sm text-muted-foreground">
            <Loader2 aria-hidden className="size-4 animate-spin" />
            {t(
              upload?.kind === "processing"
                ? "migrations.target.processing"
                : "migrations.target.waiting",
              { name },
            )}
          </p>
        )
      ) : (
        <>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 rounded-lg border bg-card p-3 text-sm">
            <ImportPhaseBadge phase={imp.status.phase} />
            {src && (
              <span>
                {t("migrations.target.sourceVm", {
                  name: src.name,
                  vcpus: src.vcpus,
                  memory: formatMib(src.memory_mib),
                  disks: src.disks.length,
                })}
              </span>
            )}
            <ImportError imp={imp} />
          </div>
          {imp.status.phase === "ready" && src ? (
            <ImportRun imp={imp} onStarted={() => void navigate(detail)} />
          ) : (
            <p className="text-sm text-muted-foreground">
              <Link to={detail} className="underline underline-offset-4">
                {t("migrations.target.open", { name })}
              </Link>
            </p>
          )}
        </>
      )}
      <WizardActions>
        <Button
          type="button"
          variant="outline"
          onClick={() => void navigate("/migrations?source=import")}
        >
          {t("migrations.target.later")}
        </Button>
      </WizardActions>
    </div>
  );
}
