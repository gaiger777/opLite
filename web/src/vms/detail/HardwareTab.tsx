// VM 상세 "하드웨어" 탭(계획 85-2, 진단 C3): 보는 곳이자 고치는 곳. 구획마다 "고치기", 디스크·네트워크 카드는 "+ 디스크"·
// "+ 네트워크 카드"가 옆 서랍(`HardwareSheet`)을 연다 — 서랍 안은 편집 화면과 같은 `vms/form/*` 구획 부품이고 같은 요청을 보낸다.
import { useQueryClient } from "@tanstack/react-query";
import { Plus, Unlink } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList, useSettings } from "@/api/live";
import type { NicSpec, Vm, Volume } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions, useVmCan } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { percentText } from "@/components/UsageMeter";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { describeResolved, describeSpec } from "@/cpu/cpu";
import { errorMessage, HOTPLUG_ERROR_CODES, serverErrorMessage } from "@/i18n/errors";
import { choosableIsos } from "@/isos/isos";
import { formatBytes, formatMib, formatStamp } from "@/lib/format";
import { useNow } from "@/lib/useNow";
import { VmPlacement } from "@/numa/VmPlacement";
import { fipOn, isOverlay, refreshRouting, useFloatingIps } from "@/routing/routing";
import { PortOffChip } from "@/sdn/chips";
import { formatIps, portOff } from "@/sdn/ips";
import { useVmMirrors } from "@/sdn/mirrors/vm";
import { sizedByLv, reservedText } from "@/storage/san";
import { bootList } from "@/vms/boot";
import { sharesKernel } from "@/vms/container";
import { bootLine, Field, useSize } from "@/vms/detail/facts";
import { PendingChanges } from "@/vms/detail/PendingChanges";
import { changeCdrom, trackHotplug } from "@/vms/form/submit";
import type { FormStep } from "@/vms/form/steps";
import { haEnabled } from "@/vms/ha";
import { agentChannel, useGuest } from "@/vms/guest";
import { guaranteedMib } from "@/vms/guarantee";
import { guestUptake, isHotAdded, type Uptake } from "@/vms/hotplug";
import { liveTransition } from "@/vms/nicIp";
import { VmSecurity } from "@/vms/VmFirmware";

// 서랍(폼 구획 부품 전부)은 열 때 받는다.
const HardwareSheet = lazy(async () => ({
  default: (await import("@/vms/detail/HardwareSheet")).HardwareSheet,
}));

// USB 장치(계획 187)는 문구와 함께 따로 받는다.
const VmUsbSection = lazy(async () => {
  const [section] = await Promise.all([
    import("@/usb/VmUsbSection"),
    import("@/usb/strings").then((x) => x.loadUsbStrings()),
  ]);
  return section;
});

// 공유 폴더(계획 194)도 문구와 함께 따로 받는다.
const VmSharesSection = lazy(async () => {
  const [section] = await Promise.all([
    import("@/shares/VmSharesSection"),
    import("@/shares/strings").then((x) => x.loadShareStrings()),
  ]);
  return section;
});

/** 핫플러그한 vCPU·메모리를 게스트가 켰는지(계획 129). 모르면 아무것도 보이지 않는다. */
function GuestUptake({
  uptake,
  format,
  what,
}: {
  uptake: Uptake | null;
  format: (n: number) => string;
  what: "vcpus" | "memory";
}) {
  const { t } = useTranslation();
  if (!uptake) {
    return null;
  }
  return uptake.ok ? (
    <span className="block text-xs text-muted-foreground">{t("vms.guestTook")}</span>
  ) : (
    <span className="block text-xs text-warning-fg">
      {t(`vms.guestShort.${what}`, { seen: format(uptake.seen), want: format(uptake.want) })}
    </span>
  );
}

export function HardwareTab({ vm }: { vm: Vm }) {
  // SDN NIC의 포트가 꺼졌는지 보려고(서브넷이 있는데 주소 없음 — 리뷰 2 웹 I-1)
  const networks = useList("network");
  const volumes = useList("volume");
  const { t } = useTranslation();
  const can = useVmCan(vm);
  const write = can("vm.config");
  const size = useSize(vm);
  const hw = vm.status.hardware;
  // 핫플러그 상한을 둔 실행 중 VM이면 게스트가 자원을 받았는지 본다(계획 129 — Orbivisor 에이전트 지표, 게스트 탭과 같은 질의)
  const hotpluggable =
    hw != null && (hw.cpu.max_vcpus != null || hw.layout?.max_memory_mib != null);
  const guest = useGuest(vm, hotpluggable && agentChannel(vm));
  const uptake = hw ? guestUptake(hw, guest.data?.info?.metrics) : { vcpus: null, memory: null };
  // 열린 서랍: 구획, "+"로 열었으면 빈 줄을 더해 둘지, 제목(연 단추의 이름 그대로)
  const [sheet, setSheet] = useState<{ step: FormStep; add: boolean; title: string } | null>(null);
  const opener = useOpener();
  /** "고치기" 단추. `what`은 서랍이 여는 것의 이름("디스크") — 단추의 읽어 주기 이름과 서랍 제목이 같다. `label`은 보이는 글. */
  const edit = (step: FormStep, what: string, label = t("vms.hw.edit")) => {
    const title = t("vms.hw.editNamed", { name: what });
    return (
      write && (
        <Button
          variant="outline"
          size="sm"
          aria-label={title}
          onClick={(e) => opener.from(e.currentTarget, () => setSheet({ step, add: false, title }))}
        >
          {label}
        </Button>
      )
    );
  };
  const add = (step: FormStep, label: string, title: string) =>
    write && (
      <Button
        variant="outline"
        size="sm"
        aria-label={title}
        onClick={(e) => opener.from(e.currentTarget, () => setSheet({ step, add: true, title }))}
      >
        <Plus />
        {label}
      </Button>
    );
  // 유동 IP(계획 66)는 오버레이 SDN NIC에만 붙는다(공급자 네트워크에 곧바로 붙은 NIC는 아니다 — 리뷰 2 웹 m3). 그런
  // NIC가 있을 때만 목록을 읽고 칸을 보인다.
  const sdnNics = (vm.spec.nics ?? []).some((nic) => {
    const network = networks.data?.find((n) => n.name === nic.network);
    return network !== undefined && isOverlay(network);
  });
  const fips = useFloatingIps(sdnNics);
  const mirrored = useVmMirrors(vm);
  // NIC QoS(계획 67)가 하나라도 있으면 칸을 보인다.
  const qos = (vm.spec.nics ?? []).some((nic) => nic.qos);
  const { cpu } = vm.spec;
  // 컨테이너(계획 175)에는 가상 하드웨어가 없다: 자원·루트 볼륨·네트워크만 보인다.
  const container = vm.spec.container != null;
  // 메모리 회수(계획 188)를 켠 클러스터에서만 보장 메모리를 보인다.
  const reclaim = useSettings().data?.spec.memory_reclaim?.enabled === true;
  const guaranteed = guaranteedMib(vm);
  return (
    <div className="flex w-full max-w-[1440px] flex-col gap-6 pt-2">
      <PendingChanges vm={vm} />
      <Section
        title={t("vms.hw.compute")}
        card
        actions={
          <>
            {edit("general", t("vms.hw.general"))}
            {write && (
              <Button variant="ghost" size="sm" asChild>
                <Link to={`/vms/${encodeURIComponent(vm.name)}/edit`}>{t("vms.hw.editAll")}</Link>
              </Button>
            )}
          </>
        }
      >
        <dl className="grid grid-cols-1 gap-4 sm:grid-cols-2 lg:grid-cols-4">
          <Field label={t("vms.cpu")} help={t("help.vms.cpu")} info="cpu.mode">
            {t("vms.cpuValue", {
              sockets: cpu.sockets ?? 1,
              cores: cpu.cores,
              model: sharesKernel(vm) ? t("vms.containerCpu") : describeSpec(cpu),
            })}
            {/* 켤 때 실제로 쓴 CPU(기준·숨김 목록을 적용한 것, 계획 63) */}
            {hw?.cpu_resolved && (
              <span className="block text-xs text-muted-foreground">
                {t("cpu.running", { cpu: describeResolved(hw.cpu_resolved) })}
              </span>
            )}
          </Field>
          <Field label={t("vms.vcpus")} help={t("help.vms.vcpus")} info="vmForm.maxVcpus">
            {size.vcpus}
            <GuestUptake uptake={uptake.vcpus} format={String} what="vcpus" />
          </Field>
          <Field label={t("vms.memory")} help={t("help.vms.memory")} info="vmForm.maxMemory">
            {size.memory}
            <GuestUptake uptake={uptake.memory} format={formatMib} what="memory" />
            {reclaim && (
              <span className="block text-xs text-muted-foreground">
                {guaranteed === null
                  ? t("vms.neverReclaimed")
                  : t("vms.guaranteed", { size: formatMib(guaranteed) })}
              </span>
            )}
          </Field>
          {hw && (
            <Field label={t("vms.hotplug")} help={t("help.vms.hotplug")} info="vms.hotplug">
              {size.ports
                ? t("vms.hotplugPorts", { ...size.ports, free: size.ports.ports - size.ports.used })
                : t("vms.hotplugOff")}
            </Field>
          )}
        </dl>
      </Section>
      <Section
        title={t("vms.disks")}
        actions={
          <>
            {!container && add("disks", t("vms.hw.addDisk"), t("vms.hw.addDiskLabel"))}
            {!container && edit("disks", t("vms.disks"))}
          </>
        }
      >
        <Table aria-label={t("vms.disks")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("vms.volume")}</TableHead>
              <TableHead>{t("vms.hw.size")}</TableHead>
              <TableHead>{t("disk.actualCol")}</TableHead>
              <TableHead>{t("vms.hw.pool")}</TableHead>
              <TableHead>{t("vms.bus")}</TableHead>
              <TableHead>{t("vms.bootOrder")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {(vm.spec.disks ?? []).length === 0 && (
              <TableRow>
                <TableCell colSpan={6} className="text-center text-muted-foreground">
                  {t("vms.noDisks")}
                </TableCell>
              </TableRow>
            )}
            {(vm.spec.disks ?? []).map((disk, i) => {
              const volume = volumes.data?.find((v) => v.name === disk.volume);
              return (
                <TableRow key={disk.volume}>
                  <TableCell>
                    {disk.volume}
                    <HotAdded vm={vm} kind="disk" index={i} />
                  </TableCell>
                  <TableCell className="tabular-nums">
                    {volume ? formatBytes(volume.spec.size_bytes) : "—"}
                  </TableCell>
                  <TableCell className="tabular-nums">
                    <ActualUse volume={volume} />
                  </TableCell>
                  <TableCell>{volume?.spec.pool ?? "—"}</TableCell>
                  <TableCell>{disk.bus}</TableCell>
                  <TableCell>{disk.boot_order ?? "—"}</TableCell>
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      </Section>
      {!container && <Cdroms vm={vm} action={edit("cdroms", t("vms.cdroms"))} />}
      <Section
        title={t("vms.nics")}
        actions={
          <>
            {add("nics", t("vms.hw.addNic"), t("vms.hw.addNicLabel"))}
            {edit("nics", t("vms.nics"))}
          </>
        }
      >
        <Table aria-label={t("vms.nics")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("vms.network")}</TableHead>
              <TableHead>{t("vms.model")}</TableHead>
              <TableHead>{t("vms.mac")}</TableHead>
              <TableHead>{t("vms.addresses")}</TableHead>
              <TableHead>{t("vmForm.securityGroups")}</TableHead>
              {qos && <TableHead>{t("vmForm.qos.column")}</TableHead>}
              {sdnNics && <TableHead>{t("fip.column")}</TableHead>}
            </TableRow>
          </TableHeader>
          <TableBody>
            {(vm.spec.nics ?? []).length === 0 && (
              <TableRow>
                <TableCell colSpan={5} className="text-center text-muted-foreground">
                  {t("vms.noNics")}
                </TableCell>
              </TableRow>
            )}
            {(vm.spec.nics ?? []).map((nic, i) => (
              <TableRow key={i}>
                <TableCell>
                  {nic.network}
                  <HotAdded vm={vm} kind="nic" index={i} />
                  {mirrored.has(i) && (
                    <Badge variant="secondary" title={mirrored.get(i)}>
                      {t("vms.mirrored")}
                    </Badge>
                  )}
                </TableCell>
                <TableCell>{nic.model}</TableCell>
                <TableCell className="font-mono text-xs">{nic.mac ?? "—"}</TableCell>
                {/* SDN NIC의 IPAM 주소(계획 65). 단순 네트워크 NIC는 Orbivisor가 주소를 모른다. */}
                <TableCell className="font-mono text-xs">
                  {portOff(
                    networks.data?.find((n) => n.name === nic.network),
                    nic.ips,
                  ) ? (
                    <PortOffChip />
                  ) : (
                    formatIps(nic.ips) || "—"
                  )}
                  <NicTransition vm={vm} nic={nic} index={i} write={write} />
                </TableCell>
                <TableCell>
                  {nic.security_groups?.length ? nic.security_groups.join(", ") : "—"}
                </TableCell>
                {qos && (
                  <TableCell>
                    <QosChip qos={nic.qos} />
                  </TableCell>
                )}
                {sdnNics && (
                  <TableCell className="font-mono text-xs">
                    <NicFip vm={vm} fip={fipOn(fips.data, vm.id, nic.mac)} />
                  </TableCell>
                )}
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </Section>
      {!container && (
        <>
          <Suspense fallback={null}>
            <VmUsbSection vm={vm} />
            <VmSharesSection vm={vm} />
          </Suspense>
          <Section
            title={t("vms.hw.firmware")}
            description={write ? t("vms.hw.firmwareNote") : undefined}
            card
            actions={edit(
              "boot",
              t("vms.bootOrder"),
              t("vms.hw.editNamed", { name: t("vms.bootOrder") }),
            )}
          >
            <dl className="grid grid-cols-1 gap-4 sm:grid-cols-3">
              <Field label={t("vms.firmware")} help={t("help.vms.firmware")} info="vmForm.firmware">
                {(vm.spec.firmware ?? "uefi").toUpperCase()}
              </Field>
              <Field label={t("vms.machine")} help={t("help.vms.machine")} info="vms.machine">
                {vm.spec.machine}
              </Field>
              <Field label={t("vms.bootOrder")} help={t("help.vms.bootOrder")} info="vms.bootOrder">
                {bootLine(vm) || t("vms.bootNone")}
              </Field>
            </dl>
          </Section>
          <VmSecurity vm={vm} action={edit("security", t("vms.security.title"))} />
          <VmPlacement vm={vm} />
        </>
      )}
      {sheet && (
        <Suspense fallback={null}>
          <HardwareSheet
            vm={vm}
            step={sheet.step}
            add={sheet.add}
            title={sheet.title}
            returnFocus={opener.ref}
            onClose={() => setSheet(null)}
          />
        </Suspense>
      )}
    </div>
  );
}

/** NIC QoS 칩: `↑100 ↓200 Mbit/s · DSCP 46`(계획 67) */
/**
 * 볼륨의 실제 사용(할당 대비 %)과 측정 시각(해까지 — 노드가 5분마다 다시 재어 바뀌었으면 쓴다). 모르면 "—".
 */
function ActualUse({ volume }: { volume?: Volume }) {
  const { t } = useTranslation();
  const pools = useList("storage-pool");
  const used = volume?.status.allocated_bytes;
  if (!volume || used == null) return "—";
  if (sizedByLv(volume, pools.data ?? [])) return reservedText(t, volume, used);
  const size = volume.spec.size_bytes;
  const at = volume.status.allocated_at;
  return (
    <span className="flex flex-col">
      <span>
        {formatBytes(used)}
        {size > 0 && <span className="text-muted-foreground"> ({percentText(used, size)})</span>}
      </span>
      {at !== undefined && (
        <span className="text-xs text-muted-foreground">
          {t("disk.measuredAt", { time: formatStamp(new Date(at)) })}
        </span>
      )}
    </span>
  );
}

function QosChip({ qos }: { qos: NicSpec["qos"] }) {
  const { t } = useTranslation();
  if (!qos) {
    return <span className="text-muted-foreground">—</span>;
  }
  return <Badge variant="secondary">{qosText(t, qos)}</Badge>;
}

/** QoS 한 줄 */
function qosText(
  t: (key: string, values?: Record<string, unknown>) => string,
  qos: NonNullable<NicSpec["qos"]>,
): string {
  const parts: string[] = [];
  if (qos.out_mbps !== undefined) {
    parts.push(t("vmForm.qos.outShort", { mbps: qos.out_mbps }));
  }
  if (qos.in_mbps !== undefined) {
    parts.push(t("vmForm.qos.inShort", { mbps: qos.in_mbps }));
  }
  if (qos.dscp !== undefined) {
    parts.push(t("vmForm.qos.dscpShort", { dscp: qos.dscp }));
  }
  return parts.join(" · ");
}

/**
 * NIC에 붙은 유동 IP: 유동 IP 보기로 가는 링크와 떼기 단추(계획 67 — VM의 `vm.config`나 유동 IP의 `network.config`면 뗀다.
 * 붙이기는 유동 IP 보기에서).
 */
function NicFip({ vm, fip }: { vm: Vm; fip: ReturnType<typeof fipOn> }) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const [detaching, setDetaching] = useState(false);
  if (!fip) {
    return <span className="text-muted-foreground">—</span>;
  }
  const detachable =
    perms.has("vm.config", objectTarget("vm", vm)) ||
    perms.has("network.config", objectTarget("floating-ip", fip));
  return (
    <span className="flex items-center gap-1">
      <Link
        to="/floating-ips"
        className="underline"
        aria-label={t("fip.onNic", { address: fip.spec.address ?? fip.name })}
      >
        {fip.spec.address ?? fip.name}
      </Link>
      {detachable && (
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("fip.detachNamed", { name: fip.spec.address ?? fip.name })}
          onClick={() => setDetaching(true)}
        >
          <Unlink />
        </Button>
      )}
      <ConfirmDialog
        open={detaching}
        onOpenChange={setDetaching}
        title={t("fip.detachTitle", { name: fip.spec.address ?? fip.name })}
        description={t("fip.detachDescription")}
        confirmLabel={t("fip.detach")}
        onConfirm={async () => {
          await call(
            api.PATCH("/floating-ips/{key}", {
              params: { path: { key: fip.id }, header: { "If-Match": fip.revision } },
              body: { target: null },
            }),
          );
          await refreshRouting(queryClient);
          toast.success(t("fip.detached", { name: fip.spec.address ?? fip.name }));
        }}
      />
    </span>
  );
}

/**
 * 켜진 채 주소를 바꾼 NIC의 전환(계획 128): "옛 주소 함께 허용 중 · n분 남음"(끝나는 조건은 풀이 글)과, 게스트 에이전트가
 * 있으면 "에이전트로 적용"(서버가 정한 명령만 — 거절되면 까닭과 콘솔 안내).
 */
function NicTransition({
  vm,
  nic,
  index,
  write,
}: {
  vm: Vm;
  nic: NicSpec;
  index: number;
  write: boolean;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  // 남은 분은 30초마다 다시 센다.
  const now = useNow(30_000);
  const live = liveTransition(nic, vm.status.started_at, now);
  if (!live) {
    return null;
  }
  const n = index + 1;
  async function apply() {
    setBusy(true);
    try {
      const r = await call(
        api.POST("/vms/{key}/nics/{index}/guest-apply", {
          params: { path: { key: vm.id, index } },
        }),
      );
      toast.success(
        t(r.persistent ? "vms.hw.guestApplied" : "vms.hw.guestAppliedTemporary", {
          n,
          method: r.method,
        }),
      );
    } catch (err) {
      toast.error(
        t("vms.hw.guestApplyFailed", {
          n,
          // 번역(`guest_apply_refused`는 콘솔 안내)에 서버의 까닭을 붙인다.
          error: errorMessage(t, err),
        }),
      );
    } finally {
      setBusy(false);
    }
  }
  return (
    <span className="mt-1 flex flex-wrap items-center gap-1 font-sans">
      <Badge
        variant="outline"
        className="whitespace-nowrap"
        title={t("vms.hw.ipTransitionHelp", { ips: formatIps(live.oldIps) })}
      >
        {t("vms.hw.ipTransition", { minutes: live.minutes })}
      </Badge>
      {write && vm.spec.guest_agent && (
        <Button
          variant="outline"
          size="sm"
          className="whitespace-nowrap"
          aria-label={t("vms.hw.guestApplyLabel", { n })}
          disabled={busy}
          onClick={() => void apply()}
        >
          {t("vms.hw.guestApply")}
        </Button>
      )}
    </span>
  );
}

/** 매체 바꾸기(`POST /vms/{key}/cdrom`) 거절 가운데 서버의 설명을 보이는 code */
const CDROM_ERROR_CODES = [...HOTPLUG_ERROR_CODES, "volume_not_ready"];

/**
 * CD/DVD 드라이브: 드라이브마다 매체·부팅 순서와 넣기(ISO 고르기)·빼기. 실행 중에도 되고(서버의 핫플러그 Task), 도는
 * QEMU의 매체가 스펙과 다르면(바꾸는 중이거나 실패) 그것을 보인다. 드라이브 더하기·빼기는 고치기 화면에서(멈춘 VM).
 */
function Cdroms({ vm, action }: { vm: Vm; action: React.ReactNode }) {
  const client = useApi();
  const { t } = useTranslation();
  const can = useVmCan(vm);
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const [chosen, setChosen] = useState<Record<number, string>>({});
  const [busy, setBusy] = useState<number | null>(null);
  const cdroms = vm.spec.cdroms ?? [];
  if (cdroms.length === 0) {
    return (
      <Section title={t("vms.cdroms")} actions={action}>
        <p className="text-sm text-muted-foreground">{t("vms.hw.noCdroms")}</p>
      </Section>
    );
  }
  const write = can("vm.config");
  const running = vm.status.hardware?.cdroms;
  const isos = choosableIsos(
    volumes.data ?? [],
    pools.data,
    haEnabled(vm.spec) || (vm.spec.replication ?? []).length > 0,
  );
  const { booting } = bootList(
    (vm.spec.disks ?? []).map((d) => d.boot_order ?? null),
    cdroms.map((c) => c.boot_order ?? null),
  );
  const position = (i: number) => {
    const at = booting.findIndex((d) => d.kind === "cdrom" && d.index === i);
    return at === -1 ? "—" : String(at + 1);
  };

  async function change(drive: number, iso: string | null) {
    setBusy(drive);
    const target = iso
      ? t("vms.cdrom.insertLabel", { name: vm.name, drive, iso })
      : t("vms.cdrom.ejectLabel", { name: vm.name, drive });
    try {
      const task = await changeCdrom(vm, drive, iso, client);
      if (task) {
        void trackHotplug(task, target, client);
      } else {
        toast.success(t("tasks.done", { label: target }));
      }
    } catch (err) {
      toast.error(
        t("vms.actionFailed", {
          name: vm.name,
          error: serverErrorMessage(t, err, CDROM_ERROR_CODES),
        }),
      );
    } finally {
      setBusy(null);
    }
  }

  return (
    <Section title={t("vms.cdroms")} actions={action}>
      <Table aria-label={t("vms.cdroms")}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("vms.cdrom.drive")}</TableHead>
            <TableHead>{t("vms.cdrom.media")}</TableHead>
            <TableHead>{t("vms.bootOrder")}</TableHead>
            {write && (
              <TableHead>
                <span className="sr-only">{t("vms.actions")}</span>
              </TableHead>
            )}
          </TableRow>
        </TableHeader>
        <TableBody>
          {cdroms.map((cdrom, i) => {
            const was = running?.[i];
            const changing = running !== undefined && (was?.iso ?? null) !== (cdrom.iso ?? null);
            const pick = chosen[i] ?? "";
            return (
              <TableRow key={i}>
                <TableCell>{`cdrom${i}`}</TableCell>
                <TableCell>
                  {cdrom.iso ?? (
                    <span className="text-muted-foreground">{t("vmForm.cdromEmpty")}</span>
                  )}
                  {changing && (
                    <Badge variant="secondary" className="ml-2">
                      {t("vms.cdrom.changing", { from: was?.iso ?? t("vmForm.cdromEmpty") })}
                    </Badge>
                  )}
                </TableCell>
                <TableCell>{position(i)}</TableCell>
                {write && (
                  <TableCell>
                    <div className="flex flex-wrap items-center justify-end gap-2">
                      <NativeSelect
                        aria-label={t("vms.cdrom.choose", { drive: i })}
                        value={pick}
                        disabled={busy !== null}
                        onChange={(e) => setChosen((c) => ({ ...c, [i]: e.target.value }))}
                      >
                        <NativeSelectOption value="">—</NativeSelectOption>
                        {isos
                          .filter((v) => v.name !== cdrom.iso)
                          .map((v) => (
                            <NativeSelectOption key={v.id} value={v.name}>
                              {v.name}
                            </NativeSelectOption>
                          ))}
                      </NativeSelect>
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={busy !== null || pick === ""}
                        onClick={() => void change(i, pick)}
                      >
                        {t("vms.cdrom.insert")}
                      </Button>
                      <Button
                        variant="outline"
                        size="sm"
                        aria-label={t("vms.cdrom.ejectNamed", { drive: i })}
                        disabled={busy !== null || cdrom.iso === undefined}
                        onClick={() => void change(i, null)}
                      >
                        {t("vms.cdrom.eject")}
                      </Button>
                    </div>
                  </TableCell>
                )}
              </TableRow>
            );
          })}
        </TableBody>
      </Table>
    </Section>
  );
}

/** 실행 중에 붙인 장치의 표시 */
function HotAdded({ vm, kind, index }: { vm: Vm; kind: "disk" | "nic"; index: number }) {
  const { t } = useTranslation();
  if (!isHotAdded(vm, kind, index)) {
    return null;
  }
  return (
    <Badge variant="outline" className="ml-2">
      {t("vms.hotAdded")}
    </Badge>
  );
}
