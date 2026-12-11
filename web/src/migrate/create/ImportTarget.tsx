// OVA·ESXi 가져오기의 대상 맞추기(새 이전 작성기 — CX-10, `?import=<이름>`): 가져오기가 생기기를 기다리고(OVA는 다 올리고 서버가
// 풀어 본 뒤), 준비되면 대상 작성기(`target.tsx` — 이름·풀·VM 패널 묶음·장치·MAC)를 그린다. 실행하면 진행을 보는 가져오기
// 화면으로 간다. "나중에"는 이전·가져오기 목록으로(올리기는 알림에서 이어진다).
import { Loader2 } from "lucide-react";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";

import { useList } from "@/api/live";
import type { VmImport } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Composer } from "@/composer/Composer";
import { Button } from "@/components/ui/button";
import { useCpuModels } from "@/cpu/cpu";
import { ImportError, ImportPhaseBadge } from "@/imports/parts";
import { formatMib } from "@/lib/format";
import { targetSpec, type TargetWorld } from "@/migrate/create/target";
import { settled } from "@/networks/create/common";
import { choosablePoolsOn } from "@/storage/pools";
import type { UploadState } from "@/storage/upload";
import { usePoolNodes } from "@/storage/usePoolNodes";

function TargetCreate({ imp, onDone }: { imp: VmImport; onDone(): void }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const vms = useList("vm");
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const networks = useList("network");
  const nodes = useList("node");
  const poolNodes = usePoolNodes();
  // 가져온 VM은 가져오기 노드의 아키텍처다. 클러스터 기준이 있으면 `cluster`를 미리 고른다(옛 실행 폼 그대로).
  const arch = nodes.data?.find((n) => n.id === imp.spec.node)?.status.arch ?? undefined;
  const models = useCpuModels(arch);
  const world: TargetWorld = {
    imp,
    // Task는 가져오기가 있는 노드에서 돈다. 그 노드에서 준비된 풀만 고른다(노드를 읽지 못하면 모두).
    pools: choosablePoolsOn(pools.data ?? [], poolNodes, imp.spec.node),
    nodes: nodes.data ?? [],
    networks: networks.data ?? [],
    vms: (vms.data ?? []).map((v) => v.name),
    volumes: (volumes.data ?? []).map((v) => v.name),
    arch,
    clusterCpu: !!models.data?.models.find((m) => m.kind === "cluster")?.current,
  };
  const spec = useMemo(
    () => targetSpec(t, imp, onDone),
    // 문구가 바뀌면 다시(값은 작성기가 쥔다 — 가져오기의 상태가 바뀌어도 그대로)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language, imp.id],
  );
  const ready =
    settled(vms) &&
    settled(volumes) &&
    settled(pools) &&
    settled(networks) &&
    settled(nodes) &&
    settled(models);
  if (!ready) {
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("migrations.target.waiting", { name: imp.name })}
      </p>
    );
  }
  return (
    <Composer
      spec={spec}
      ctx={{ world, perms, folder: "", ready }}
      listHref="/migrations?source=import"
      action={t("imports.run")}
    />
  );
}

export function ImportTarget({
  name,
  upload,
  onRetry,
  onDone,
}: {
  name: string;
  /** OVA 올리기 상태(ESXi는 없음) */
  upload?: UploadState | null;
  /** 올리기가 실패·취소되었을 때 파일 패널로 */
  onRetry?(): void;
  /** 실행했음(원본 작성기의 남긴 초안을 지운다) */
  onDone(): void;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const imports = useList("vm-import");
  const imp = imports.data?.find((i) => i.name === name);
  const src = imp?.status.source_vm;
  const detail = `/imports/${encodeURIComponent(name)}`;
  const ready = imp?.status.phase === "ready" && src;

  return (
    <div className="flex min-w-0 flex-col gap-4">
      {!ready && (
        <div className="flex flex-col gap-1">
          <h1 className="flex min-h-(--control-h) items-center text-xl font-semibold">
            {t("migrations.target.title")}
          </h1>
          <p className="text-sm text-muted-foreground">{t("migrations.target.description")}</p>
        </div>
      )}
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
          {ready ? (
            <TargetCreate imp={imp} onDone={onDone} />
          ) : (
            <p className="text-sm text-muted-foreground">
              <Link to={detail} className="underline underline-offset-4">
                {t("migrations.target.open", { name })}
              </Link>
            </p>
          )}
        </>
      )}
      <div>
        <Button
          type="button"
          variant="outline"
          onClick={() => void navigate("/migrations?source=import")}
        >
          {t("migrations.target.later")}
        </Button>
      </div>
    </div>
  );
}
