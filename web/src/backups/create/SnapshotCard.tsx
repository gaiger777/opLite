// 스냅샷 빠른 카드(만들기 개편 CX-6, 설계 §10 줄 23 — 동작 단추에 붙음): 이름은 지금 시각(`YYYYMMDD-HHMM`, 겹치지 않게)으로 채워
// 있고 Enter 한 번이면 찍는다. 메모리는 담을 수 있을 때만 칸이 있고(실행 중이면 기본 켬), 담을 수 없으면 그 까닭 한 줄. 요청은 옛
// 대화상자 그대로(`POST /vms/{key}/snapshots {name, description, memory}`).
import { useTranslation } from "react-i18next";

import { ApiError, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { QuickCreate } from "@/composer/QuickCreate";
import { nameFrom } from "@/composer/suggest";
import { SnapshotReserve } from "@/storage/SanVmParts";
import { trackTask } from "@/tasks/tasks";
import { isConfidential } from "@/vms/confidential";
import { strongContainer } from "@/vms/container";
import { memoryMatchesBoot } from "@/vms/hotplug";
import { descriptionError, snapshotNameError, snapshotSupport, volumeDisk } from "@/vms/snapshots";

/** 스냅샷 만들기의 거절 가운데 번역 대신 서버의 설명을 보이는 code */
const SERVER_REASONS = ["snapshot_unsupported", "vm_busy"];

interface SnapValues {
  name: string;
  description: string;
  memory: boolean;
}

/** 메모리를 담을 수 없는 까닭(번역 키) — 담을 수 있으면 null */
export function memoryReason(vm: Vm, block: boolean): string | null {
  // 서버는 실행 중이고 디스크가 있는 VM만 메모리를 담는다. 블록 스냅샷(LVM-thin·ZFS·RBD)은 담지 못한다(409). 실행 중에
  // 하드웨어를 바꿨거나 다음 재시작 때 적용할 변경이 있는 VM도 디스크만 담는다(되돌리기가 켤 때 모양으로 켠다).
  // 기밀 VM(계획 106)은 메모리를 담지 않는다(409 `confidential_state_not_savable`)
  if (isConfidential(vm)) {
    return "protectCreate.snapshot.memoryConfidential";
  }
  if (vm.spec.container) {
    return "vms.reason.containerUnsupported";
  }
  if (vm.status.phase !== "running") {
    return "protectCreate.snapshot.memoryStopped";
  }
  if ((vm.spec.disks ?? []).length === 0) {
    return "protectCreate.snapshot.memoryNoDisks";
  }
  if (block) {
    return "snapshots.blockHint";
  }
  return memoryMatchesBoot(vm) ? null : "protectCreate.snapshots.hotplugHint";
}

export function SnapshotCard({ vm, onClose }: { vm: Vm; onClose(): void }) {
  const api = useApi();
  const { t, i18n } = useTranslation();
  const snapshots = useList("snapshot");
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const taken = (snapshots.data ?? []).filter((s) => s.spec.vm === vm.id).map((s) => s.spec.name);
  const support =
    volumes.data && pools.data
      ? snapshotSupport(
          (vm.spec.disks ?? []).flatMap((d) => {
            const volume = volumes.data.find((v) => v.name === d.volume);
            return volume ? [volumeDisk(volume, pools.data)] : [];
          }),
        )
      : undefined;
  const block = support?.kind === "ok" && support.block;
  const reason = memoryReason(vm, block);
  const title = t("snapshots.createTitle", { name: vm.name });
  return (
    <div className="flex flex-col gap-3">
      <QuickCreate<SnapValues>
        title={title}
        openLabel={title}
        open
        onOpenChange={(o) => !o && onClose()}
        className="border-0 p-0 shadow-none"
        initial={() => ({ name: nameFrom("snapshot", { taken }), description: "", memory: true })}
        fields={(v, set) => (
          <>
            <Field id="snapshot-name" label={t("common.name")}>
              <Input
                id="snapshot-name"
                autoComplete="off"
                value={v.name}
                onChange={(e) => set({ name: e.target.value })}
              />
            </Field>
            <Field id="snapshot-description" label={t("snapshots.description")}>
              <Input
                id="snapshot-description"
                autoComplete="off"
                value={v.description}
                onChange={(e) => set({ description: e.target.value })}
              />
            </Field>
            {reason === null && (
              <div className="flex basis-full flex-col gap-1">
                <div className="flex items-center gap-2">
                  <Checkbox
                    id="snapshot-memory"
                    checked={v.memory}
                    aria-describedby="snapshot-memory-hint"
                    onCheckedChange={(on) => set({ memory: on === true })}
                  />
                  <Label htmlFor="snapshot-memory">{t("snapshots.includeMemory")}</Label>
                </div>
                <p id="snapshot-memory-hint" className="text-xs text-muted-foreground">
                  {t("protectCreate.snapshots.includeMemoryHint")}
                </p>
              </div>
            )}
            {reason !== null && (
              <p className="basis-full text-xs text-muted-foreground">{t(reason)}</p>
            )}
            {strongContainer(vm) && vm.status.phase === "running" && (
              <p className="basis-full text-xs text-muted-foreground">
                {t("vms.containerStrongGuest")}
              </p>
            )}
            {/* 공유 LVM qcow2 디스크면 VG에서 더 잡을 몫(계획 91 — 서버 dry_run, 메모리마다 다시 물음) */}
            <SnapshotReserve vm={vm} memory={reason === null && v.memory} />
          </>
        )}
        problem={(v) => {
          const key = snapshotNameError(v.name, taken) ?? descriptionError(v.description);
          return key ? t(key) : null;
        }}
        onCreate={async (v) => {
          let task;
          try {
            task = await call(
              api.POST("/vms/{key}/snapshots", {
                params: { path: { key: vm.id } },
                body: {
                  name: v.name,
                  description: v.description,
                  memory: reason === null && v.memory,
                },
              }),
            );
          } catch (err) {
            // 메모리·바쁨 거절은 서버가 까닭을 말한다(목록의 VM이 늦어 핫플러그 중인 것을 모를 수 있다).
            if (err instanceof ApiError && SERVER_REASONS.includes(err.code)) {
              throw new Error(err.message, { cause: err });
            }
            // VG에 스냅샷 자리가 없다(507 — 계획 91): 서버의 셈(필요·남음)을 보인다
            if (err instanceof ApiError && err.code === "insufficient_storage") {
              const known = i18n.exists("san.snapshot.noRoom");
              throw new Error(
                known ? t("san.snapshot.noRoom", { message: err.message }) : err.message,
                { cause: err },
              );
            }
            throw err;
          }
          trackTask(task, t("protectCreate.snapshots.op.create", { vm: vm.name, name: v.name }));
          onClose();
        }}
      />
    </div>
  );
}
