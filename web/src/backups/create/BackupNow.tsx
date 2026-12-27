// 지금 백업 빠른 카드(만들기 개편 CX-6, 설계 §10 줄 22 — 동작 단추에 붙음): 이름 한 칸(비우면 서버가 `<VM>-<UTC 시각>`), 대상은
// 여유 가장 큰 백업 풀(없으면 첫 저장소)이 "자동" 칩, 증분은 칩. Enter 한 번. 백업할 곳이 없으면 그 자리에서 백업 풀을 만드는 빠른
// 카드(루트 관리자만 — 막다른 길, 설계 §6). VM을 정하지 않고 열면(백업 목록의 "지금 백업") 맨 앞 칸이 VM 고르기다. 요청은 옛
// 대화상자 그대로(`POST /vms/{key}/backups {pool|store, name?, incremental?}`).
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { backupPools } from "@/backups/backups";
import { bestTarget } from "@/backups/create/job";
import { type BackupStore, useBackupStores } from "@/backupStores/stores";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { BackupPoolCard } from "@/storage/create/BackupPoolCard";
import { BackupRawHint } from "@/storage/SanVmParts";
import { trackTask } from "@/tasks/tasks";
import { isBusy, isStopped } from "@/vms/actions";
import { strongContainer } from "@/vms/container";
import { validName } from "@/vms/form";

interface NowValues {
  /** 고른 VM id(VM을 정하고 열면 쓰지 않음) */
  vm: string;
  name: string;
  /** `pool:<이름>`·`store:<이름>`, 비면 자동 */
  target: string;
  incremental: boolean;
}

const two = (n: number) => String(n).padStart(2, "0");

/** 서버가 비운 이름에 붙이는 꼴(`web-20261104-030000`, UTC) — 칸의 보기 글 */
function serverName(vm: string, now = new Date()) {
  return `${vm}-${now.getUTCFullYear()}${two(now.getUTCMonth() + 1)}${two(now.getUTCDate())}-${two(
    now.getUTCHours(),
  )}${two(now.getUTCMinutes())}${two(now.getUTCSeconds())}`;
}

/** 지금 대화상자의 요청 본문 그대로 */
export function backupNowBody(target: string, name: string, incremental: boolean) {
  const colon = target.indexOf(":");
  const kind = target.slice(0, colon);
  const targetName = target.slice(colon + 1);
  return {
    ...(kind === "store" ? { store: targetName } : { pool: targetName }),
    // 비우면 서버가 `{VM 이름}-{UTC 시각}`으로 정한다.
    ...(name !== "" && { name }),
    // 증분은 청할 때만 보낸다(옛 서버는 모르는 필드를 거절한다).
    ...(incremental && { incremental }),
  };
}

export function BackupNowCard({
  vm: fixed,
  choices,
  onClose,
}: {
  vm?: Vm;
  /** VM을 고르게 할 때의 VM 목록 */
  choices?: readonly Vm[];
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const backups = useList("backup");
  const allPools = useList("storage-pool").data ?? [];
  const nodes = useList("node").data ?? [];
  // 백업을 받을 수 있는 저장소(계획 68 — 준비됐고 읽기 전용이 아님)
  const stores: BackupStore[] = (useBackupStores(perms.reads("backup-store")).data ?? []).filter(
    (s) => s.status.phase === "ready" && !s.spec.read_only,
  );
  const pools = backupPools(allPools);
  const best = bestTarget({ pools: allPools, nodes, stores });
  const blocked = (v: Vm) => isBusy(v) || !!v.status.live_restore;
  const pickable = (choices ?? []).filter((v) => perms.has("backup.create", objectTarget("vm", v)));
  const taken = (backups.data ?? []).map((b) => b.name);
  const vmOf = (v: NowValues) => fixed ?? pickable.find((x) => x.id === v.vm);
  const targetOf = (v: NowValues) => v.target || (best ? `${best.kind}:${best.name}` : "");
  const title = fixed ? t("backups.createTitle", { name: fixed.name }) : t("backups.nowTitle");
  const shown = fixed ?? pickable.find((v) => !blocked(v));
  return (
    <div className="flex flex-col gap-3">
      {!fixed && pickable.length === 0 && (
        <p role="status" className="text-sm text-muted-foreground">
          {t("protectCreate.backups.noVms")}
        </p>
      )}
      {!best && (
        <p role="status" className="text-sm text-muted-foreground">
          {t("backups.noPools")}
        </p>
      )}
      {!best && perms.has("cluster.admin") && (
        <BackupPoolCard taken={allPools.map((p) => p.name)} onMade={() => {}} />
      )}
      <QuickCreate<NowValues>
        title={title}
        openLabel={title}
        open
        onOpenChange={(o) => !o && onClose()}
        className="border-0 p-0 shadow-none"
        initial={() => ({
          vm: pickable.find((v) => !blocked(v))?.id ?? "",
          name: "",
          target: "",
          incremental: false,
        })}
        fields={(v, set) => (
          <>
            {!fixed && pickable.length > 0 && (
              <Field
                id="backup-vm"
                label={t("backups.vm")}
                help={t("protectCreate.backups.vmHint")}
              >
                {(a11y) => (
                  <NativeSelect
                    id="backup-vm"
                    className="w-full"
                    value={v.vm}
                    onChange={(e) => set({ vm: e.target.value })}
                    {...a11y}
                  >
                    <NativeSelectOption value="" disabled>
                      {t("protectCreate.backups.chooseVm")}
                    </NativeSelectOption>
                    {pickable.map((x) => (
                      <NativeSelectOption key={x.id} value={x.id} disabled={blocked(x)}>
                        {blocked(x) ? t("protectCreate.backups.vmBusy", { name: x.name }) : x.name}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
            )}
            {!fixed && vmOf(v) && blocked(vmOf(v)!) && (
              <p role="status" className="basis-full text-xs text-destructive">
                {t("protectCreate.backups.vmBecameBusy", { name: vmOf(v)!.name })}
              </p>
            )}
            <Field id="backup-name" label={t("protectCreate.backups.name")}>
              <Input
                id="backup-name"
                autoComplete="off"
                placeholder={vmOf(v) ? serverName(vmOf(v)!.name) : undefined}
                value={v.name}
                onChange={(e) => set({ name: e.target.value })}
              />
            </Field>
            {/* 켜진 VM의 공유 LVM raw 디스크는 백업 풀로 갈 수 없다(계획 91 — 저장소를 권함) */}
            {vmOf(v) && !isStopped(vmOf(v)!) && targetOf(v).startsWith("pool:") && (
              <BackupRawHint vm={vmOf(v)!} />
            )}
          </>
        )}
        chips={(v, set) => {
          const target = targetOf(v);
          const colon = target.indexOf(":");
          const store = target.startsWith("store:");
          return [
            ...(target === ""
              ? []
              : [
                  {
                    id: "target",
                    label: t(stores.length === 0 ? "backups.pool" : "backups.target"),
                    value: store
                      ? t("protectCreate.job.inStore", { name: target.slice(colon + 1) })
                      : target.slice(colon + 1),
                    why: v.target === "" && best ? t(`composer.why.${best.why}`) : undefined,
                    field: (
                      <Field
                        id="backup-target"
                        label={t(stores.length === 0 ? "backups.pool" : "backups.target")}
                        info={stores.length === 0 ? undefined : "backups.target"}
                        help={t(
                          stores.length === 0
                            ? "help.backups.pool"
                            : "protectCreate.backups.targetHint",
                        )}
                      >
                        {(a11y) => (
                          <NativeSelect
                            id="backup-target"
                            className="w-full"
                            value={target}
                            onChange={(e) => set({ target: e.target.value })}
                            {...a11y}
                          >
                            {pools.length > 0 && (
                              <optgroup label={t("protectCreate.backups.poolsGroup")}>
                                {pools.map((p) => (
                                  <NativeSelectOption key={p.id} value={`pool:${p.name}`}>
                                    {p.name}
                                  </NativeSelectOption>
                                ))}
                              </optgroup>
                            )}
                            {stores.length > 0 && (
                              <optgroup label={t("protectCreate.backups.storesGroup")}>
                                {stores.map((s) => (
                                  <NativeSelectOption key={s.id} value={`store:${s.name}`}>
                                    {s.spec.encryption
                                      ? t("protectCreate.backups.encryptedStore", { name: s.name })
                                      : s.name}
                                  </NativeSelectOption>
                                ))}
                              </optgroup>
                            )}
                          </NativeSelect>
                        )}
                      </Field>
                    ),
                  },
                ]),
            {
              id: "incremental",
              label: t("protectCreate.now.kind"),
              value: t(
                v.incremental ? "protectCreate.backups.incremental" : "protectCreate.now.full",
              ),
              field: (
                <div className="flex flex-col gap-1.5">
                  <div className="flex items-center gap-2">
                    <Checkbox
                      id="backup-incremental"
                      checked={v.incremental}
                      aria-describedby="backup-incremental-hint"
                      onCheckedChange={(on) => set({ incremental: on === true })}
                    />
                    <Label htmlFor="backup-incremental">
                      {t("protectCreate.backups.incremental")}
                    </Label>
                    <InfoButton
                      topic="backups.incremental"
                      label={t("protectCreate.backups.incremental")}
                    />
                  </div>
                  <p id="backup-incremental-hint" className="text-xs text-muted-foreground">
                    {t(
                      store
                        ? "protectCreate.backups.incrementalStoreHint"
                        : "protectCreate.backups.incrementalHint",
                    )}
                  </p>
                </div>
              ),
            },
          ];
        }}
        problem={(v) => {
          const vm = vmOf(v);
          if (!vm) {
            return t(
              pickable.length === 0
                ? "protectCreate.backups.noVms"
                : "protectCreate.backups.cannotNoVm",
            );
          }
          if (!fixed && blocked(vm)) {
            return t("protectCreate.backups.vmBecameBusy", { name: vm.name });
          }
          if (targetOf(v) === "") {
            return t("backups.noPools");
          }
          if (v.name !== "" && !validName(v.name)) {
            return t("forms.name");
          }
          if (taken.includes(v.name)) {
            return t("protectCreate.backups.errors.exists");
          }
          return null;
        }}
        onCreate={async (v) => {
          const vm = vmOf(v)!;
          const task = await call(
            api.POST("/vms/{key}/backups", {
              params: { path: { key: vm.id } },
              body: backupNowBody(targetOf(v), v.name, v.incremental),
            }),
          );
          trackTask(task, t("protectCreate.backups.op.create", { vm: vm.name }));
          onClose();
        }}
      />
      <p className="text-xs text-muted-foreground">
        {t(
          !shown || isStopped(shown)
            ? "protectCreate.backups.createDescription"
            : "protectCreate.backups.runningDescription",
        )}
        {shown &&
          strongContainer(shown) &&
          !isStopped(shown) &&
          ` ${t("vms.containerStrongGuest")}`}
      </p>
    </div>
  );
}
