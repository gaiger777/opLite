// 계획 91-5 VM 쪽 SAN 조각(스냅샷 대화상자의 VG 예약 줄, 백업 대화상자의 공유 LVM raw 안내). VM 상세는 첫 화면 묶음에 미리 받으므로
// 이 조각과 문구(`san` 묶음)는 카드를 열 때 늦게 받는다(`backups/create/load.ts`의 스냅샷·지금 백업 빠른 카드).
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import { ApiError, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { Vm } from "@/api/types";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { hasSharedLvmQcow2, rawSharedLvmDisk } from "@/storage/san";
import { useSanStrings } from "@/storage/sanStrings";

/**
 * 공유 LVM qcow2 디스크의 VM이면 서버 미리 보기(`dry_run`)로 "VG에서 N GiB 더 잡음"을 보인다(계획 91 §7.3). 자리가 모자라면 507 글.
 * 메모리를 담는지에 따라 몫이 달라 그 값마다 다시 묻는다.
 */
export function SnapshotReserve({ vm, memory }: { vm: Vm; memory: boolean }) {
  const api = useApi();
  const { t } = useTranslation();
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const strings = useSanStrings();
  const shared =
    strings && !!volumes.data && !!pools.data && hasSharedLvmQcow2(vm, volumes.data, pools.data);
  const preview = useQuery({
    queryKey: ["snapshot-preview", vm.id, memory],
    // 이름은 검사만 지나면 되므로 아무 바른 이름(만들지 않는다)
    queryFn: () =>
      call(
        api.POST("/vms/{key}/snapshots", {
          params: { path: { key: vm.id }, query: { dry_run: true } },
          body: { name: "preview", memory },
        }),
      ) as unknown as Promise<components["schemas"]["SnapshotPreview"]>,
    enabled: shared,
    retry: false,
    refetchOnWindowFocus: false,
  });
  if (!shared) {
    return null;
  }
  const error = preview.error;
  return (
    <p
      role="status"
      data-snapshot-reserve
      className={
        error ? "basis-full! text-xs text-destructive" : "basis-full! text-xs text-muted-foreground"
      }
    >
      {error
        ? error instanceof ApiError && error.code === "insufficient_storage"
          ? t("san.snapshot.noRoom", { message: error.message })
          : errorMessage(t, error)
        : !preview.data
          ? t("san.snapshot.checking")
          : preview.data.reserve_bytes > 0
            ? t("san.snapshot.reserve", { size: formatBytes(preview.data.reserve_bytes) })
            : t("san.snapshot.reserved")}
    </p>
  );
}

/** 켜진 VM의 공유 LVM raw 디스크는 백업 풀로 갈 수 없다(서버 409 `vm_running` — 스냅샷이 없음): 저장소를 권한다(계획 91 §10) */
export function BackupRawHint({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const strings = useSanStrings();
  const raw = strings ? rawSharedLvmDisk(vm, volumes.data ?? [], pools.data ?? []) : undefined;
  if (!raw) {
    return null;
  }
  return (
    <p
      role="status"
      className="basis-full! rounded-md border border-warning/40 bg-warning-soft px-3 py-2 text-xs text-warning-fg"
    >
      {t("san.backup.rawRunning", { volume: raw })}
    </p>
  );
}
