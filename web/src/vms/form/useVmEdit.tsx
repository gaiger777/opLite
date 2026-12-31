import { useState } from "react";
import { flushSync } from "react-dom";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { useApi } from "@/api/client";
import type { Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { StatusChip } from "@/components/StatusChip";
import { isEncrypted } from "@/encryption/model";
import { choosableIsos } from "@/isos/isos";
import { ownUse } from "@/numa/numa";
import { ipamNetworkNamed } from "@/sdn/ips";
import { clusterHas } from "@/storage/san";
import { isStopped } from "@/vms/actions";
import { fromVm, haActive, type NicRow, tcMissing, validate, type VmFormValues } from "@/vms/form";
import { BootOrderSection } from "@/vms/form/BootOrderSection";
import { CdromsSection } from "@/vms/form/CdromsSection";
import { type FormChange, formChanges } from "@/vms/form/changes";
import { CloudInitSection } from "@/vms/form/CloudInitSection";
import { DisksSection } from "@/vms/form/DisksSection";
import { GuestAgentSection, SecuritySection } from "@/vms/form/FirmwareSection";
import { GeneralSection } from "@/vms/form/GeneralSection";
import { NicsSection } from "@/vms/form/NicsSection";
import { ReplicationSection } from "@/vms/form/ReplicationSection";
import { ScheduleSection } from "@/vms/form/ScheduleSection";
import type { FormStep } from "@/vms/form/steps";
import { updateVm } from "@/vms/form/submit";
import { HARDENED_VM } from "@/vms/hardened";
import { holdsFt } from "@/vms/ft/model";
import { haEnabled } from "@/vms/ha";
import { haToggleReady } from "@/vms/haList";
import { deviceMode } from "@/vms/hotplug";
import { LIVE_NIC_IP } from "@/vms/nicIp";
import { firstLocalDisk } from "@/vms/replication";
import { formSnapshotSupport } from "@/vms/snapshots";

/**
 * VM 고치기 폼의 상태와 보내기 — 편집 화면(`/vms/:name/edit`)과 하드웨어 탭의 구획 서랍이 함께 쓴다. 둘 다 같은 값에서 같은
 * `PUT /vms/{key}` 본문을 만든다(서랍은 폼 전체 값 가운데 한 구획만 보여 줄 뿐이다). `prepare`는 열 때 값에 얹을 것("+ 디스크"가
 * 빈 줄을 더해 둔다).
 */
export function useVmEdit(vm: Vm, prepare?: (values: VmFormValues) => VmFormValues) {
  const client = useApi();
  const perms = usePermissions();
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const networks = useList("network");
  const securityGroups = useList("security-group");
  const volumes = useList("volume");
  const groups = useList("ha-group");
  const [base, setBase] = useState(() => fromVm(vm));
  const [values, setValues] = useState(() => (prepare ? prepare(base) : base));
  // 폼이 딛고 선 VM: 읽은 revision과 그때의 설정(spec·labels). 상태(status)만 바뀌어도 revision은 오른다(Raft 로그 번호) —
  // 설정이 그대로면 새 revision을 조용히 받아들이고(If-Match가 낡아 저장이 막히지 않게), 설정이 바뀌었으면 `stale`이다.
  const [seen, setSeen] = useState(() => ({ revision: vm.revision, config: configOf(vm) }));
  if (vm.revision !== seen.revision && configOf(vm) === seen.config) {
    setSeen({ ...seen, revision: vm.revision });
  }
  const stale = vm.revision !== seen.revision && configOf(vm) !== seen.config;
  /** 다시 불러오며 서버 값으로 되돌린 내 변경의 수(같은 값을 그 사이 다른 사람도 바꿨다) */
  const [dropped, setDropped] = useState(0);
  // NIC마다 SDN 네트워크인지(계획 65 — 주소 칸과 cloud-init 주소). 목록을 읽기 전에는 모른다(빈 목록 → 단순으로 본다).
  const sdnNics = values.nics.map((n) => ipamNetworkNamed(networks.data, n.network));
  const noTc = tcMissing(nodes.data, values.node || (vm.status.node ?? ""));
  const [errors, setErrors] = useState<Record<string, string>>({});
  // 멈추지 않은 VM(서버의 `is_stopped`가 아닌)의 노드는 서버가 바꾸지 않는다.
  const locked = !isStopped(vm);
  // 실행 중인 VM의 디스크·NIC: 핫플러그 배치로 켰으면 끝에 붙이기·실행 중 붙인 것 떼기, 아니면 잠금
  const mode = deviceMode(vm);
  const layout = vm.status.hardware?.layout;

  const change = (patch: Partial<VmFormValues>) => setValues((v) => ({ ...v, ...patch }));
  // 행을 넣거나 빼면 행 번호로 단 오류가 다른 행을 가리키므로 지운다.
  const changeRows = (
    patch:
      | Pick<VmFormValues, "disks">
      | Pick<VmFormValues, "cdroms">
      | Pick<VmFormValues, "nics" | "cloudInit">
      | Pick<VmFormValues, "replication">,
  ) => {
    change(patch);
    setErrors({});
  };
  // NIC를 빼면 cloud-init의 그 NIC 주소도 뺀다(주소는 NIC 순번을 따른다).
  const changeNics = (nics: NicRow[]) => {
    const removed = values.nics.findIndex((n, i) => nics[i] !== n);
    const networks =
      nics.length < values.nics.length && removed !== -1
        ? values.cloudInit.networks.filter((_, i) => i !== removed)
        : values.cloudInit.networks;
    changeRows({
      nics,
      cloudInit: { ...values.cloudInit, networks },
    });
  };

  // 이 VM에 붙어 있거나 아무 데도 붙지 않은 준비된 디스크 볼륨(ISO는 CD-ROM에만 넣는다). 공유 볼륨(계획 121)은 다른 VM이
  // 써도 붙인다.
  const freeVolumes = (volumes.data ?? []).filter(
    (v) =>
      v.spec.content !== "iso" &&
      v.status.phase === "ready" &&
      !v.spec.replica_of &&
      (v.spec.shared || !v.status.attached_to || v.status.attached_to === vm.id),
  );
  // CD-ROM에 넣을 ISO. HA·복제 VM은 공유 풀의 ISO만(서버의 400)
  const isos = choosableIsos(
    volumes.data ?? [],
    pools.data,
    haActive(values) || values.replication.length > 0,
  );

  // 디스크의 스냅샷 가능 여부(예약 스냅샷). 볼륨·풀 목록을 다 읽어야 안다.
  const support = formSnapshotSupport(
    values,
    volumes.isSuccess ? volumes.data : undefined,
    pools.isSuccess ? pools.data : undefined,
  );

  // 활성 HA인데 노드 로컬 풀의 디스크가 있고 복제가 없으면 그 디스크(그 노드가 죽으면 다른 노드에서 켤 수 없다).
  // 볼륨·풀 목록을 다 읽어야 안다.
  const liveHa = haToggleReady(nodes.data, perms.reads("node"));
  const noReplica =
    haActive(values) &&
    !holdsFt(vm) &&
    values.replication.length === 0 &&
    volumes.isSuccess &&
    pools.isSuccess
      ? firstLocalDisk(
          values.disks.map((d) => ({
            volume: d.volume,
            ...(d.kind === "new" && { pool: d.pool }),
          })),
          volumes.data,
          pools.data,
        )
      : null;

  const changes = formChanges(vm, base, values, sdnNics);

  /**
   * 다른 사람이 바꾼 VM을 다시 읽는다(`vm`은 watch로 늘 최신이다 — 지워지면 이 폼은 사라진다). 내가 바꾼 값은 남기되, 같은 값을
   * 그 사이 서버에서도 바꿨으면 서버 값으로 되돌리고 그 수를 `dropped`로 알린다(조용히 잃지 않는다).
   */
  function reload() {
    const fresh = fromVm(vm);
    const merged = rebase(base, values, fresh);
    setBase(fresh);
    setValues(merged.values);
    setDropped(merged.dropped);
    setSeen({ revision: vm.revision, config: configOf(vm) });
    setErrors({});
  }

  /** 입력을 살핀다. 오류를 바로 그려 그 입력에 포커스를 줄 수 있게 한다. */
  function check(): Record<string, string> {
    const found = validate(
      values,
      false,
      (volumes.data ?? []).map((v) => v.name),
      sdnNics,
    );
    flushSync(() => setErrors(found));
    return found;
  }

  /** 보낸다(`PUT /vms/{key}`, 읽은 revision으로). 서버가 핫플러그 Task를 만들었으면 그 id */
  const send = () => updateVm(vm, seen.revision, values, sdnNics, client);

  /** 구획 하나의 칸들(지금 `vms/form/*` 부품 그대로) */
  function section(step: FormStep) {
    switch (step) {
      case "general":
        return (
          <GeneralSection
            values={values}
            errors={errors}
            onChange={change}
            nodes={nodes.data}
            groups={groups.data?.map((g) => g.name).sort()}
            creating={false}
            container={vm.spec.container != null}
            locked={locked}
            // 켜진 VM의 HA 켜기(계획 135)는 모든 노드가 `ha-live-enable`을 알 때만. 켜면 노드가 확인할 때까지 보호 준비 중.
            haLocked={locked && !haEnabled(vm.spec) && !liveHa}
            haLive={locked && !haEnabled(vm.spec) && liveHa}
            live={mode === "live" || mode === "restart"}
            autoMachine={false}
            onMachineChosen={() => undefined}
            noReplica={noReplica}
            vmId={vm.id}
            own={ownUse(vm, (id) => nodes.data?.find((n) => n.id === id)?.name)}
          />
        );
      case "disks":
        return (
          <DisksSection
            values={values}
            errors={errors}
            onChange={change}
            onRowsChange={(disks) => changeRows({ disks })}
            volumes={freeVolumes}
            pools={pools.data}
            creating={false}
            mode={mode}
            saved={(vm.spec.disks ?? []).map((d) => d.volume)}
            boot={layout?.boot_disks ?? 0}
          />
        );
      case "nics":
        return (
          <NicsSection
            values={values}
            errors={errors}
            onChange={change}
            onRowsChange={changeNics}
            networks={networks.data}
            securityGroups={securityGroups.data}
            mode={mode}
            saved={vm.spec.nics ?? []}
            boot={layout?.boot_nics ?? 0}
            template={vm.spec.template === true}
            noTc={noTc}
            liveIps={clusterHas(nodes.data, LIVE_NIC_IP)}
          />
        );
      case "cdroms":
        return (
          <CdromsSection
            values={values}
            errors={errors}
            onChange={change}
            onRowsChange={(cdroms) => changeRows({ cdroms })}
            isos={isos}
            mode={mode}
          />
        );
      case "boot":
        return (
          <BootOrderSection
            values={values}
            errors={errors}
            onChange={change}
            locked={mode !== "free"}
          />
        );
      case "security":
        return (
          <SecuritySection
            values={values}
            errors={errors}
            onChange={change}
            nodes={nodes.data}
            stopped={isStopped(vm)}
            firmwareNode={vm.status.firmware_node ?? null}
            live={mode !== "free"}
            hardened={{
              encrypted: isEncrypted(vm),
              ready: clusterHas(nodes.data, HARDENED_VM),
            }}
            gpus={(vm.spec.gpus?.length ?? 0) > 0}
          />
        );
      case "agent":
        return <GuestAgentSection values={values} onChange={change} live={mode !== "free"} />;
      case "cloudInit":
        return (
          <CloudInitSection
            values={values}
            errors={errors}
            onChange={change}
            running={mode !== "free"}
            sdn={sdnNics}
          />
        );
      case "schedule":
        return (
          <ScheduleSection
            values={values}
            errors={errors}
            onChange={change}
            support={support}
            container={vm.spec.container != null}
          />
        );
      case "replication":
        return (
          <ReplicationSection
            values={values}
            errors={errors}
            onChange={change}
            onRowsChange={(replication) => changeRows({ replication })}
            nodes={nodes.data}
            pools={pools.data}
            ownNode={values.node || (vm.status.node ?? "")}
          />
        );
    }
  }

  return { values, errors, mode, changes, stale, dropped, reload, check, send, section };
}

/** 폼이 딛고 선 설정: spec(전원 상태는 빼고 — 켜고 끄는 것은 폼이 보내는 값이 아니다)과 레이블 */
function configOf(vm: Vm): string {
  return JSON.stringify([{ ...vm.spec, power: undefined }, vm.labels ?? {}]);
}

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/**
 * 읽은 값 `base`에서 `mine`으로 고치던 폼을 새로 읽은 `fresh` 위로 옮긴다(칸마다): 내가 바꾼 칸은 남기고 나머지는 새 값. 내가 바꾼
 * 칸을 서버에서도 바꿨으면(다른 값으로) 새 값을 받고 `dropped`로 센다.
 */
export function rebase(
  base: VmFormValues,
  mine: VmFormValues,
  fresh: VmFormValues,
): { values: VmFormValues; dropped: number } {
  const values: Record<string, unknown> = { ...fresh };
  let dropped = 0;
  for (const key of Object.keys(fresh) as (keyof VmFormValues)[]) {
    const edited = !same(mine[key], base[key]);
    const moved = !same(fresh[key], base[key]);
    if (edited && !moved) {
      values[key] = mine[key];
    } else if (edited && !same(mine[key], fresh[key])) {
      dropped += 1;
    }
  }
  return { values: values as unknown as VmFormValues, dropped };
}

/** 실행 중인 VM을 고칠 때의 안내(어디까지 켠 채로 되는지) */
export function RunningNotes({
  mode,
  container,
}: {
  mode: ReturnType<typeof deviceMode>;
  container: boolean;
}) {
  const { t } = useTranslation();
  if (mode === "free") {
    return null;
  }
  if (container && mode === "live") {
    return <p className="text-sm text-muted-foreground">{t("vmForm.runningNoteContainer")}</p>;
  }
  return (
    <div className="flex flex-col gap-1 text-sm text-muted-foreground">
      {mode === "locked" && <p>{t("vmForm.runningNote")}</p>}
      {(mode === "live" || mode === "restart") && <p>{t("vmForm.runningNoteLive")}</p>}
      {mode === "restart" && <p>{t("vmForm.restartForHotplug")}</p>}
    </div>
  );
}

/** 바뀐 것 목록: 이름 + "곧바로 적용"·"재시작 뒤 적용" 칩 */
export function ChangeList({ changes, className }: { changes: FormChange[]; className?: string }) {
  const { t } = useTranslation();
  return (
    <ul className={className}>
      {changes.map((c) => (
        <li key={c.field} className="flex items-center justify-between gap-3 py-0.5">
          <span className="min-w-0 truncate">{t(`vms.change.${c.field}`)}</span>
          <StatusChip
            tone={c.apply === "now" ? "success" : c.apply === "boot" ? "neutral" : "warning"}
          >
            {t(`vms.apply.${c.apply}`)}
          </StatusChip>
        </li>
      ))}
    </ul>
  );
}
