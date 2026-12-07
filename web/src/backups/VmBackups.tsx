import { Archive } from "lucide-react";
import { lazy, type RefObject, Suspense, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions, useVmCan } from "@/auth/usePermissions";
import { backupPools, newestFirst } from "@/backups/backups";
import { BackupTable } from "@/backups/BackupTable";
import { type BackupStore, useBackupStores } from "@/backupStores/stores";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { trackTask } from "@/tasks/tasks";
import { isBusy, isStopped } from "@/vms/actions";
import { validName } from "@/vms/form";

// 켜진 VM의 공유 LVM raw 디스크 안내(계획 91): 부품·문구는 백업 풀을 고를 때 받는다(VM 상세는 첫 화면에 미리 받음).
const BackupRawHint = lazy(() =>
  import("@/storage/SanVmParts").then((m) => ({ default: m.BackupRawHint })),
);

/** VM 상세의 백업 탭: 이 VM의 백업 목록과 지금 백업하기 */
export function VmBackups({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const can = useVmCan(vm);
  const backups = useList("backup");
  const pools = useList("storage-pool");
  const [creating, setCreating] = useState(false);
  const opener = useRef<HTMLElement | null>(null);
  const mine = newestFirst((backups.data ?? []).filter((b) => b.spec.vm === vm.id));
  // 서버는 시작·정지 중인 VM을 백업하지 않는다(vm_busy). 라이브 복원 중에도 받지 않는다(vm_restoring, 계획 68).
  const restoring = !!vm.status.live_restore;
  const busy = isBusy(vm) || restoring;

  return (
    <section className="flex flex-col gap-4 pt-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 id="vm-backups" className="font-medium">
          {t("vms.tab.backups")}
        </h2>
        {can("backup.create") && (
          <div className="flex flex-wrap items-center gap-2 text-sm">
            {/* 풀 목록을 읽어야 백업 풀을 고른다. */}
            {!pools.isSuccess && <ListPending error={pools.error} />}
            <Button
              variant="outline"
              size="sm"
              disabled={busy || !pools.isSuccess || !backups.isSuccess}
              onClick={(e) => {
                opener.current = e.currentTarget;
                setCreating(true);
              }}
            >
              <Archive />
              {t("backups.create")}
            </Button>
          </div>
        )}
      </div>
      {can("backup.create") && busy && (
        <p className="text-sm text-muted-foreground">
          {t(restoring ? "liveRestore.blockedBackup" : "backups.busy")}
        </p>
      )}
      <BackupTable
        backups={mine}
        query={backups}
        labelledBy="vm-backups"
        emptyState={
          <EmptyState
            title={t("backups.empty")}
            description={t("help.backups.vmEmpty")}
            diagram="backupChain"
            help="backups.page"
            action={
              can("backup.create") && (
                <Button
                  variant="outline"
                  disabled={busy || !pools.isSuccess || !backups.isSuccess}
                  onClick={(e) => {
                    opener.current = e.currentTarget;
                    setCreating(true);
                  }}
                >
                  <Archive />
                  {t("backups.create")}
                </Button>
              )
            }
          />
        }
      />
      {creating && (
        <CreateBackupDialog
          vm={vm}
          taken={(backups.data ?? []).map((b) => b.name)}
          returnFocus={opener}
          onClose={() => setCreating(false)}
        />
      )}
    </section>
  );
}

/**
 * 지금 백업하기. `vm`이 없으면(백업 목록의 "지금 백업" — 계획 85-7) 맨 위에서 VM을 고른다: 고를 수 있는 것은 `choices`
 * 가운데 이 사람이 백업할 수 있는 VM이고, 시작·정지·라이브 복원 중인 VM은 흐리게 까닭과 함께 둔다(서버가 받지 않는다).
 */
export function CreateBackupDialog({
  vm: fixed,
  choices,
  taken,
  returnFocus,
  onClose,
}: {
  vm?: Vm;
  /** VM을 고르게 할 때의 VM 목록 */
  choices?: readonly Vm[];
  /** 클러스터의 백업 이름(이름은 VM마다가 아니라 클러스터에서 고유하다) */
  taken: string[];
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const blocked = (v: Vm) => isBusy(v) || !!v.status.live_restore;
  const pickable = (choices ?? []).filter((v) => perms.has("backup.create", objectTarget("vm", v)));
  const [picked, setPicked] = useState(() => pickable.find((v) => !blocked(v))?.id ?? "");
  // 고른 VM이 그사이 바빠졌으면(시작·정지·라이브 복원) 고르지 않은 것으로 돌리고 까닭을 말한다
  const candidate = fixed ?? pickable.find((v) => v.id === picked);
  const becameBusy =
    !fixed && candidate !== undefined && blocked(candidate) ? candidate : undefined;
  const vm = becameBusy ? undefined : candidate;
  const pools = backupPools(useList("storage-pool").data ?? []);
  // 백업을 받을 수 있는 저장소(계획 68 — 준비됐고 읽기 전용이 아님). 없으면 대상 고르기는 지금처럼 백업 풀만이다.
  const stores: BackupStore[] = (useBackupStores(perms.reads("backup-store")).data ?? []).filter(
    (s) => s.status.phase === "ready" && !s.spec.read_only,
  );
  const [chosen, setChosen] = useState<string | null>(null);
  // 고르지 않았으면 첫 백업 풀(없으면 첫 저장소)이다. 값은 `pool:<이름>`·`store:<이름>`이다.
  const target =
    chosen ?? (pools[0] ? `pool:${pools[0].name}` : stores[0] ? `store:${stores[0].name}` : "");
  const colon = target.indexOf(":");
  const kind = target.slice(0, colon);
  const targetName = target.slice(colon + 1);
  const [name, setName] = useState("");
  const [incremental, setIncremental] = useState(false);
  const [errors, setErrors] = useState<Record<string, string>>({});

  async function submit() {
    const found: Record<string, string> = {};
    // 비우면 서버가 `{VM 이름}-{UTC 시각}`으로 정한다.
    if (name !== "" && !validName(name)) {
      found.name = "forms.name";
    } else if (taken.includes(name)) {
      found.name = "backups.errors.exists";
    }
    setErrors(found);
    if (Object.keys(found).length > 0 || !vm) {
      return false;
    }
    const task = await call(
      api.POST("/vms/{key}/backups", {
        params: { path: { key: vm.id } },
        // 증분은 청할 때만 보낸다(옛 서버는 모르는 필드를 거절한다).
        body: {
          ...(kind === "store" ? { store: targetName } : { pool: targetName }),
          ...(name !== "" && { name }),
          ...(incremental && { incremental }),
        },
      }),
    );
    trackTask(task, t("backups.op.create", { vm: vm.name }));
  }

  return (
    <FormDialog
      title={fixed ? t("backups.createTitle", { name: fixed.name }) : t("backups.nowTitle")}
      description={t(
        !vm || isStopped(vm) ? "backups.createDescription" : "backups.runningDescription",
      )}
      submitLabel={t("backups.create")}
      submitDisabled={target === "" || !vm}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {!fixed && pickable.length === 0 && (
        // 고를 VM이 없으면 빈 고르기 칸 대신 그 까닭
        <p role="status" className="text-sm text-muted-foreground">
          {t("backups.noVms")}
        </p>
      )}
      {!fixed && pickable.length > 0 && (
        <Field
          id="backup-vm"
          label={t("backups.vm")}
          help={t("backups.vmHint")}
          error={becameBusy ? "backups.vmBecameBusy" : undefined}
          errorValues={becameBusy ? { name: becameBusy.name } : undefined}
        >
          {(a11y) => (
            <NativeSelect
              id="backup-vm"
              className="w-full"
              value={vm ? picked : ""}
              onChange={(e) => setPicked(e.target.value)}
              {...a11y}
            >
              {/* 고르지 않음(백업할 수 있는 VM이 없을 때 첫 VM처럼 보이는 가짜 고름 대신) */}
              <NativeSelectOption value="" disabled>
                {t("backups.chooseVm")}
              </NativeSelectOption>
              {pickable.map((v) => (
                <NativeSelectOption key={v.id} value={v.id} disabled={blocked(v)}>
                  {blocked(v) ? t("backups.vmBusy", { name: v.name }) : v.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      {target === "" ? (
        <p className="text-sm text-muted-foreground">{t("backups.noPools")}</p>
      ) : (
        // 백업 풀만 있으면 "백업 풀", 저장소도 있으면 백업 풀 | 저장소(계획 68 §14 웹) — 칸 하나
        <Field
          id={stores.length === 0 ? "backup-pool" : "backup-target"}
          label={t(stores.length === 0 ? "backups.pool" : "backups.target")}
          help={t(stores.length === 0 ? "help.backups.pool" : "backups.targetHint")}
          info={stores.length === 0 ? undefined : "backups.target"}
        >
          {(a11y) => (
            <NativeSelect
              id={stores.length === 0 ? "backup-pool" : "backup-target"}
              className="w-full"
              value={target}
              onChange={(e) => setChosen(e.target.value)}
              {...a11y}
            >
              {stores.length === 0
                ? pools.map((p) => (
                    <NativeSelectOption key={p.id} value={`pool:${p.name}`}>
                      {p.name}
                    </NativeSelectOption>
                  ))
                : [
                    pools.length > 0 && (
                      <optgroup key="pools" label={t("backups.poolsGroup")}>
                        {pools.map((p) => (
                          <NativeSelectOption key={p.id} value={`pool:${p.name}`}>
                            {p.name}
                          </NativeSelectOption>
                        ))}
                      </optgroup>
                    ),
                    <optgroup key="stores" label={t("backups.storesGroup")}>
                      {stores.map((s) => (
                        <NativeSelectOption key={s.id} value={`store:${s.name}`}>
                          {s.spec.encryption
                            ? t("backups.encryptedStore", { name: s.name })
                            : s.name}
                        </NativeSelectOption>
                      ))}
                    </optgroup>,
                  ]}
            </NativeSelect>
          )}
        </Field>
      )}
      {vm && !isStopped(vm) && kind === "pool" && (
        <Suspense fallback={null}>
          <BackupRawHint vm={vm} />
        </Suspense>
      )}
      <Field
        id="backup-name"
        label={t("backups.name")}
        error={errors.name}
        help={t("backups.nameHint")}
      >
        {(a11y) => (
          <Input
            id="backup-name"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      {/* 할 수 없으면(꺼진 VM, 첫 백업 등) 서버가 전체로 하고 이유를 백업에 적는다. */}
      <div className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2">
          <Checkbox
            id="backup-incremental"
            checked={incremental}
            aria-describedby="backup-incremental-hint"
            onCheckedChange={(on) => setIncremental(on === true)}
          />
          <Label htmlFor="backup-incremental">{t("backups.incremental")}</Label>
          <InfoButton topic="backups.incremental" label={t("backups.incremental")} />
        </div>
        <p id="backup-incremental-hint" className="text-xs text-muted-foreground">
          {t(kind === "store" ? "backups.incrementalStoreHint" : "backups.incrementalHint")}
        </p>
      </div>
      {/* 백업 단추가 막힌 까닭(백업할 곳이 없는 것은 위에서 말한다) */}
      {target !== "" && !vm && pickable.length > 0 && (
        <p role="status" data-submit-reason="" className="text-sm text-muted-foreground">
          {t(becameBusy ? "backups.cannotBusy" : "backups.cannotNoVm")}
        </p>
      )}
    </FormDialog>
  );
}
