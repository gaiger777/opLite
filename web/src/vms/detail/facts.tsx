// VM 상세의 값 칸과 그 값을 셈하는 것들 — 개요 탭(요약·설정·고급)과 하드웨어 탭이 함께 쓴다.
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { InfoButton } from "@/components/InfoButton";
import { formatMib } from "@/lib/format";
import { diskVolumes, isTemplate, linkedClones } from "@/templates/templates";
import { bootList, deviceName } from "@/vms/boot";
import { cloudInitSummary } from "@/vms/cloudInit";
import { hotplugPorts, runningMemory, runningVcpus, type WithMax } from "@/vms/hotplug";

/** 값 한 칸(이름 위, 값 아래). `help`(한 줄)를 주면 이름 옆 ⓘ가 도움말 패널(주제 `info`)을 연다(계획 77-4). */
export function Field({
  label,
  help,
  info,
  children,
}: {
  label: string;
  help?: string;
  info?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-1">
      <dt className="flex items-center gap-1 text-xs text-muted-foreground">
        {label}
        {help && info && <InfoButton topic={info} label={label} line={help} />}
      </dt>
      <dd className="text-sm break-words">{children}</dd>
    </div>
  );
}

/** 표의 한 줄(이름 왼쪽, 값 오른쪽) — 개요의 하드웨어 요약·설정 표 */
export function Row({
  label,
  help,
  info,
  children,
}: {
  label: string;
  help?: string;
  info?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex min-w-0 items-baseline gap-3 py-1">
      <dt className="flex w-40 shrink-0 items-center gap-1 text-[13px] text-muted-foreground max-sm:w-32">
        {label}
        {help && info && <InfoButton topic={info} label={label} line={help} />}
      </dt>
      <dd className="min-w-0 flex-1 text-[13px] break-words">{children}</dd>
    </div>
  );
}

/** 실제 부팅 순서(`disk0, cdrom0`). 켜진 VM이면 도는 QEMU의 CD-ROM 목록 대신 스펙으로 셈한다(순서는 재시작 때 적용). */
export function bootLine(vm: Vm): string {
  const order = (o: number | null | undefined) => o ?? null;
  const { booting } = bootList(
    (vm.spec.disks ?? []).map((d) => order(d.boot_order)),
    (vm.spec.cdroms ?? []).map((c) => order(c.boot_order)),
  );
  return booting.map(deviceName).join(", ");
}

/**
 * 지금 크기: 도는 VM은 도는 QEMU의 값(핫플러그로 바뀐 것 포함), 아니면 스펙의 값. 상한은 지금 값보다 클 때만 보인다("1 (최대 4)").
 */
export function useSize(vm: Vm) {
  const { t } = useTranslation();
  const { cpu } = vm.spec;
  const hw = vm.status.hardware;
  const vcpus = hw
    ? runningVcpus(hw)
    : { now: (cpu.sockets ?? 1) * cpu.cores, max: cpu.max_vcpus ?? null };
  const memory = hw
    ? runningMemory(hw)
    : { now: vm.spec.memory_mib, max: vm.spec.max_memory_mib ?? null };
  const withMax = ({ now, max }: WithMax, format: (n: number) => string) =>
    max !== null && max > now
      ? t("vms.withMax", { value: format(now), max: format(max) })
      : format(now);
  return {
    vcpus: withMax(vcpus, String),
    memory: withMax(memory, formatMib),
    ports: hw ? hotplugPorts(hw) : undefined,
  };
}

/** cloud-init 요약: 사용자·키 수·비밀번호·정적 주소. 바뀐 설정은 다음 재시작 때 적용된다. */
export function CloudInitLine({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const ci = vm.spec.cloud_init;
  if (!ci) {
    return <>{t("vms.haOff")}</>;
  }
  const sum = cloudInitSummary(ci);
  const parts = [
    sum.user ? t("vms.ciUser", { user: sum.user }) : t("vms.ciDefaultUser"),
    t("vms.ciKeys", { count: sum.keys }),
    sum.password ? t("vms.ciPassword") : t("vms.ciNoPassword"),
    ...sum.addresses,
  ];
  const pending = (vm.status.hardware?.pending ?? []).some((c) => c.field === "cloud_init");
  return (
    <>
      {parts.join(", ")}
      {pending && <span className="block text-xs text-warning-fg">{t("vms.ciPending")}</span>}
    </>
  );
}

/**
 * 템플릿이면 연결 복제 수, 연결 복제 디스크가 있으면 디스크마다 기반 볼륨(`disk0: tmpl-root의 연결 복제`). 둘 다 아니면
 * 그리지 않는다.
 */
export function TemplateRow({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const volumes = useList("volume").data ?? [];
  const disks = diskVolumes(vm, volumes);
  const linked = disks.flatMap((v, i) => {
    const base = v?.spec.base;
    if (base == null) {
      return [];
    }
    const name = volumes.find((b) => b.id === base)?.name ?? base;
    return [t("vms.linkedDisk", { n: i, base: name })];
  });
  if (isTemplate(vm)) {
    return (
      <Row label={t("vms.template")} help={t("help.vms.template")} info="templates.page">
        {t("vms.templateClones", { count: linkedClones(disks, volumes).length })}
      </Row>
    );
  }
  if (linked.length === 0) {
    return null;
  }
  return (
    <Row label={t("vms.linkedClone")} help={t("help.vms.linkedClone")} info="vms.linkedClone">
      {linked.map((line) => (
        <span key={line} className="block">
          {line}
        </span>
      ))}
    </Row>
  );
}
