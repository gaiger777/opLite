// VM 상세 "개요" 탭(계획 85-2, 진단 §3.2): "이 VM이 지금 어떤가"를 한 화면에 — 사용 타일 넷(홈 자원 카드와 같은 모양: 지금 값 +
// 작은 추세), 하드웨어 요약, 설정 표, 접어 둔 고급 값 / 옆 칸: 콘솔, 최근 작업, 보호(백업·일정·스냅샷·HA·복제).
import { Monitor } from "lucide-react";
import { lazy, Suspense, useEffect, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useApiScope } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm, Volume } from "@/api/types";
import { usePermissions, useVmCan } from "@/auth/usePermissions";
import { newestFirst as newestBackups } from "@/backups/backups";
import { BackupNowButton } from "@/backups/BackupNowButton";
import { browserOffset } from "@/backups/jobs";
import { DetailLayout, DetailSlot } from "@/components/DetailLayout";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { describeResolved, describeSpec } from "@/cpu/cpu";
import { percentText } from "@/components/UsageMeter";
import { NetText } from "@/dashboard/NetText";
import { type Resource, Sparkline } from "@/dashboard/Sparkline";
import {
  lastValue,
  memText,
  pctText,
  rateText,
  useVmUsageSupport,
  vmTrend,
} from "@/dashboard/usage";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, formatTime, uuidTime } from "@/lib/format";
import { formatIps } from "@/sdn/ips";
import { sizedByLv, reservedText } from "@/storage/san";
import { useTaskHref } from "@/tasks/taskLink";
import { describeTask } from "@/tasks/tasks";
import { newestFirst, TASK_TONE } from "@/tasks/TaskTable";
import { whenText } from "@/snapshots/schedule";
import { isBusy } from "@/vms/actions";
import { strongContainer } from "@/vms/container";
import { ConfidentialCard } from "@/vms/detail/ConfidentialCard";
import { CloudInitLine, Row, TemplateRow, bootLine, useSize } from "@/vms/detail/facts";
import { TrustRow } from "@/vms/detail/TrustRow";
import { BACKUPS_HASH } from "@/vms/detail/tabs";
import { guestMemory, useGuestInfos } from "@/vms/facts";
import { haPolicy } from "@/vms/ha";
import { haProtection } from "@/vms/haList";
import { needsRestart } from "@/vms/hotplug";
import { VmConsole } from "@/vms/lazyConsole";
import { useListUsage } from "@/vms/listUsage";
import { formatWatts } from "@/energy/model";
import { useEnergyStrings } from "@/energy/strings";
import { replicationWarning } from "@/vms/replication";

// 무중단 이중화 카드(계획 177)는 문구와 함께 늦게 받는다.
const FtCard = lazy(() =>
  Promise.all([
    import("@/vms/detail/FtCard"),
    import("@/vms/ft/strings").then((m) => m.loadFtStrings()),
  ]).then(([m]) => ({ default: m.FtCard })),
);

/** 옆 칸 "최근 작업"의 줄 수 */
const RECENT_TASKS = 4;

const tabHref = (tab: string, hash = "") => `?tab=${tab}${hash}`;

export function OverviewTab({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const can = useVmCan(vm);
  return (
    // 한 칸(1280px 아래·휴대폰)일 때의 차례: 알림·사용 타일 → 최근 작업 → 하드웨어 → 설정 → 콘솔 → 보호(진단 §3.2)
    <DetailLayout
      className="pt-2"
      stack
      asideLabel={t("vms.overview.aside")}
      aside={
        <>
          {can("vm.console") && (
            <DetailSlot>
              <ConsoleCard vm={vm} />
            </DetailSlot>
          )}
          <DetailSlot stack={2}>
            <RecentTasks vm={vm} />
          </DetailSlot>
          <DetailSlot>
            <Protection vm={vm} />
          </DetailSlot>
          <DetailSlot>
            <Suspense fallback={null}>
              <FtCard vm={vm} />
            </Suspense>
          </DetailSlot>
        </>
      }
    >
      <DetailSlot stack={1} className="flex flex-col gap-(--gap)">
        <Notices vm={vm} />
        <UsageTiles vm={vm} />
      </DetailSlot>
      <DetailSlot stack={3}>
        <HardwareSummary vm={vm} />
      </DetailSlot>
      {/* 기밀 VM(계획 106): 증명 재료 */}
      {(vm.spec.confidential ?? vm.status.confidential) && (
        <DetailSlot stack={3}>
          <ConfidentialCard vm={vm} />
        </DetailSlot>
      )}
      <DetailSlot stack={3}>
        <Settings vm={vm} />
      </DetailSlot>
    </DetailLayout>
  );
}

/** 지금 봐야 할 것: 마지막 오류, HA 오류, HA 대기(GPU 자리 — 계획 94-5), 재시작을 기다리는 변경 */
function Notices({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const error = vm.status.last_error;
  const haError = vm.status.ha?.error;
  const gpuWaiting = vm.status.ha?.waiting === "insufficient_gpu";
  if (!error && !haError && !gpuWaiting && !needsRestart(vm)) {
    return null;
  }
  return (
    <div className="flex flex-col gap-2">
      {error && (
        <p
          role={vm.status.phase === "failed" ? "alert" : undefined}
          className="rounded-md bg-danger-soft px-3 py-2 text-[13px] break-words text-danger-fg"
        >
          <span className="font-medium">{t("vms.lastError")}: </span>
          {error}
        </p>
      )}
      {haError && (
        <p className="rounded-md bg-danger-soft px-3 py-2 text-[13px] break-words text-danger-fg">
          <span className="font-medium">{t("vms.haError")}: </span>
          {haError}
        </p>
      )}
      {gpuWaiting && (
        <p className="rounded-md bg-warning-soft px-3 py-2 text-[13px] text-warning-fg">
          {t("vms.overview.gpuWaiting")}{" "}
          <Link to="/gpu" className="font-medium underline underline-offset-2">
            {t("vms.overview.gpuWaitingLink")}
          </Link>
        </p>
      )}
      {needsRestart(vm) && (
        <p className="rounded-md bg-warning-soft px-3 py-2 text-[13px] text-warning-fg">
          {t("vms.overview.pending", { count: vm.status.hardware?.pending?.length ?? 0 })}{" "}
          <Link to={tabHref("hardware")} className="font-medium underline underline-offset-2">
            {t("vms.overview.pendingLink")}
          </Link>
        </p>
      )}
    </div>
  );
}

export function Tile({
  title,
  value,
  unit,
  hint = unit,
  note,
  children,
}: {
  title: string;
  /** 지금 값(크게). 모르면 "—" */
  value: React.ReactNode;
  /** 값 옆 작은 글("/ 512 MiB") */
  unit?: string;
  /** 작은 글의 풍선(없으면 그 글) */
  hint?: string;
  /** 값이 없는 까닭("꺼져 있음") — 추세 자리에 */
  note?: string;
  /** 추세 */
  children?: React.ReactNode;
}) {
  const id = useId();
  return (
    <Card role="group" aria-labelledby={id} className="min-w-0 gap-1.5 px-3.5 py-3">
      <Link
        id={id}
        to={tabHref("monitor")}
        className="w-fit rounded text-xs text-muted-foreground underline-offset-2 outline-none hover:text-foreground hover:underline focus-visible:ring-2 focus-visible:ring-ring"
      >
        {title}
      </Link>
      <div className="flex h-6 min-w-0 items-baseline gap-1.5">
        <span className="text-[20px] leading-6 font-[650] whitespace-nowrap tabular-nums">
          {value}
        </span>
        {unit && (
          <span className="truncate text-xs text-muted-foreground tabular-nums" title={hint}>
            {unit}
          </span>
        )}
      </div>
      {/* 추세 자리는 늘 같은 높이(값이 오가도 타일이 움직이지 않게) */}
      <div className="flex h-8 min-w-0 items-end text-xs text-muted-foreground">
        {children ?? <span className="truncate">{note}</span>}
      </div>
    </Card>
  );
}

/**
 * 사용 타일 넷: CPU·메모리·디스크 I/O·네트워크의 지금 값과 최근 5분 추세(5초 지표 — VM 목록의 사용 열과 같은 끝점). 꺼진 VM·
 * 지표를 볼 수 없는 사용자·옛 노드에서는 값 대신 까닭을 보인다(타일 자리는 그대로).
 */
function UsageTiles({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const running = vm.status.phase === "running";
  const support = useVmUsageSupport(perms.has("cluster.read"));
  const query = useListUsage(running ? [vm.id] : [], support === "yes");
  const usage = query.data?.get(vm.id);
  const ok = running && usage?.usage === "ok";
  const mem = guestMemory(vm, useGuestInfos([vm])(vm));
  const trend = useMemo(() => vmTrend(ok ? usage.samples : []), [ok, usage]);
  // 꺼진 VM은 "꺼져 있음", 켜지는·꺼지는·옮기는 중이면 그 상태를 말한다(값이 없는 까닭)
  const phase = vm.status.phase;
  const note = !running
    ? phase === "stopped" || phase === "failed"
      ? t("vms.overview.usageOff")
      : t(`vms.phase.${phase}`)
    : support === "no"
      ? t("home.usage.unsupported")
      : query.isError
        ? errorMessage(t, query.error)
        : usage && usage.usage !== "ok"
          ? t(`home.usage.${usage.usage}`, { defaultValue: t("vms.overview.usageNone") })
          : query.data
            ? t("vms.overview.usageNone")
            : "";
  const tile = (resource: Resource, title: string, format: (v: number) => string) => {
    const values = trend[resource];
    const now = ok ? lastValue(values) : null;
    const net = resource === "net";
    const text =
      now === null
        ? "—"
        : resource === "mem" && mem
          ? percentText(mem.used, mem.total)
          : format(now);
    // 메모리: 게스트 안의 %와 노드 사용량. 게스트가 알리지 않으면 노드 사용량만
    const nodeMem = t("home.memNode", { size: memText(now ?? 0) });
    const small = resource !== "mem" ? undefined : mem ? nodeMem : t("home.memOnNode");
    return (
      <Tile
        key={resource}
        title={title}
        value={
          now !== null && net ? (
            <NetText rx={lastValue(trend.rx)} tx={lastValue(trend.tx)} className="text-[14px]" />
          ) : (
            text
          )
        }
        unit={now === null ? undefined : small}
        hint={
          resource === "mem"
            ? [mem && `${memText(mem.used)} / ${memText(mem.total)}`, t("home.memNodeTip")]
                .filter(Boolean)
                .join(" · ")
            : undefined
        }
        note={note}
      >
        {now === null ? undefined : (
          <Sparkline
            values={values}
            times={trend.t}
            resource={resource}
            max={resource === "cpu" ? 100 : resource === "mem" ? vm.spec.memory_mib : undefined}
            format={format}
            className="h-8 w-full"
            label={t("vms.sparkOf", { name: title, vm: vm.name, value: text })}
          />
        )}
      </Tile>
    );
  };
  return (
    <section
      aria-label={t("vms.overview.usage")}
      className="grid grid-cols-2 gap-2 md:grid-cols-4 md:gap-3"
    >
      {tile("cpu", t("vms.use.cpu"), pctText)}
      {tile("mem", t("vms.use.mem"), memText)}
      {tile("io", t("vms.use.io"), rateText)}
      {tile("net", t("vms.use.net"), rateText)}
      <PowerLine watts={ok ? usage.samples.at(-1)?.power_w : undefined} />
    </section>
  );
}

/**
 * 지금 추정 전력(계획 93-7): 노드가 VM 표본에 실은 몫(동적 = CPU 시간 비, 유휴 = 할당 메모리 비). 전력 원천이 있는 노드의 켜진
 * VM만 값이 있다 — 없으면 줄도 없다. 문구는 값이 있을 때 받는다.
 */
function PowerLine({ watts }: { watts: number | undefined }) {
  const { t, i18n } = useTranslation();
  const ready = useEnergyStrings(watts !== undefined);
  if (watts === undefined || !ready) return null;
  return (
    <p
      data-vm-power
      className="col-span-full flex flex-wrap items-baseline gap-x-2 text-xs text-muted-foreground"
    >
      <span className="font-medium text-foreground tabular-nums">
        {t("energy.vm.watts", { w: formatWatts(watts, i18n.language) })}
      </span>
      <span>{t("energy.vm.estimated")}</span>
    </p>
  );
}

/** 하드웨어 요약: 크기, 디스크(크기·풀·버스), CD, NIC(네트워크·MAC·주소), 펌웨어·부팅 순서(컨테이너에는 버스와 펌웨어가 없다). 고치기는
 * 하드웨어 탭에서. */
function HardwareSummary({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const diskText = (volume: Volume) => {
    const used = volume.status.allocated_bytes;
    const size = formatBytes(volume.spec.size_bytes);
    if (used == null) return size;
    return sizedByLv(volume, pools.data ?? [])
      ? `${size} · ${reservedText(t, volume, used)}`
      : t("disk.useOf", { used: formatBytes(used), size });
  };
  const size = useSize(vm);
  const { spec } = vm;
  const disks = spec.disks ?? [];
  const cdroms = spec.cdroms ?? [];
  const nics = spec.nics ?? [];
  const firmware = [
    (spec.firmware ?? "uefi").toUpperCase(),
    ...(spec.tpm ? ["TPM 2.0"] : []),
    ...(spec.secure_boot ? [t("vms.security.secureBoot")] : []),
  ].join(" · ");
  return (
    <Section
      title={t("vms.tab.hardware")}
      card
      actions={
        <Button variant="outline" size="sm" asChild>
          <Link to={tabHref("hardware")}>{t("vms.overview.toHardware")}</Link>
        </Button>
      }
    >
      <dl className="flex flex-col divide-y divide-border/60 [&>div:first-child]:pt-0 [&>div:last-child]:pb-0">
        <Row label={t("vms.overview.size")}>
          {t("vms.overview.sizeValue", { vcpus: size.vcpus, memory: size.memory })}
        </Row>
        <Row label={t("vms.disks")}>
          {disks.length === 0 && <span className="text-muted-foreground">{t("vms.noDisks")}</span>}
          {disks.map((disk) => {
            const volume = volumes.data?.find((v) => v.name === disk.volume);
            return (
              <span key={disk.volume} className="block">
                <span className="font-medium">{disk.volume}</span>
                <span className="text-muted-foreground">
                  {volume && ` · ${diskText(volume)} · ${volume.spec.pool}`}
                  {!spec.container && ` · ${disk.bus}`}
                </span>
              </span>
            );
          })}
        </Row>
        {cdroms.length > 0 && (
          <Row label={t("vms.cdroms")}>
            {cdroms.map((c, i) => (
              <span key={i} className="block">
                {c.iso ?? <span className="text-muted-foreground">{t("vmForm.cdromEmpty")}</span>}
              </span>
            ))}
          </Row>
        )}
        <Row label={t("vms.nics")}>
          {nics.length === 0 && <span className="text-muted-foreground">{t("vms.noNics")}</span>}
          {nics.map((nic, i) => (
            <span key={i} className="block">
              <span className="font-medium">{nic.network}</span>
              <span className="text-muted-foreground">
                {nic.mac && (
                  <>
                    {" · "}
                    <span className="font-mono text-xs">{nic.mac}</span>
                  </>
                )}
                {formatIps(nic.ips) && (
                  <>
                    {" · "}
                    <span className="font-mono text-xs text-foreground">{formatIps(nic.ips)}</span>
                  </>
                )}
              </span>
            </span>
          ))}
        </Row>
        {!spec.container && (
          <Row label={t("vms.overview.firmware")}>
            {firmware}
            <span className="text-muted-foreground">
              {" · "}
              {t("vms.overview.boot", { order: bootLine(vm) || t("vms.bootNone") })}
            </span>
          </Row>
        )}
      </dl>
    </Section>
  );
}

/** 설정 표(두 줄)와 접어 둔 고급 값(가상 메인보드·QEMU PID·CPU 모델·핫플러그 자리·cloud-init 인스턴스·UEFI 변수 자리·id) */
function Settings({ vm }: { vm: Vm }) {
  const { t, i18n } = useTranslation();
  const nodes = useList("node");
  const size = useSize(vm);
  const { spec, status } = vm;
  const ha = haPolicy(spec);
  const hw = status.hardware;
  const violations = status.rule_violations ?? [];
  const nodeName = (id: string) => nodes.data?.find((n) => n.id === id)?.name ?? id;
  return (
    <Section title={t("vms.overview.settings")} card>
      <dl className="grid grid-cols-1 gap-x-8 md:grid-cols-2">
        <Row label={t("vms.restart")} help={t("help.vms.restart")} info="vms.restart">
          {t(`vms.restartPolicy.${spec.restart ?? "never"}`)}
        </Row>
        <Row label={t("vms.power")} help={t("help.vms.power")} info="vms.power">
          {t(`vms.powerState.${spec.power ?? "stopped"}`)}
        </Row>
        <Row label={t("vms.haPolicy")} help={t("help.vms.haPolicy")} info="vms.haPolicy">
          {ha ? t(`vms.haState.${ha.state}`) : t("vms.haOff")}
          {haProtection(vm) === "pending" && (
            <span className="block text-xs text-warning-fg">{t("vms.haList.pendingTitle")}</span>
          )}
          {ha && (
            <span className="block text-xs text-muted-foreground">
              {t("vms.haCounts", { restart: ha.max_restart, relocate: ha.max_relocate })}
            </span>
          )}
        </Row>
        {ha && (
          <Row label={t("vms.haGroup")} help={t("help.vms.haGroup")} info="haGroups.page">
            {ha.group ?? "—"}
          </Row>
        )}
        {ha && (
          <Row label={t("vms.haPriority")} help={t("help.vms.haPriority")} info="vmForm.haPriority">
            {ha.priority}
          </Row>
        )}
        {ha && (
          <Row label={t("vms.guestWatch")} help={t("help.vms.guestWatch")} info="vmForm.guestWatch">
            {ha.guest_watch
              ? t(ha.guest_watch.mode === "app" ? "vms.guestWatchAppSecs" : "vms.guestWatchSecs", {
                  secs: ha.guest_watch.timeout_secs,
                })
              : t("vms.haOff")}
          </Row>
        )}
        {!spec.container && (
          <Row label={t("vms.cloudInit")} help={t("help.vms.cloudInit")} info="vms.cloudInit">
            <CloudInitLine vm={vm} />
          </Row>
        )}
        {spec.placement?.pinned && (
          <Row label={t("vms.pinned")} help={t("help.vms.pinned")} info="vms.pinned">
            {t("vms.pinnedOn")}
          </Row>
        )}
        <TrustRow vm={vm} />
        <Row
          label={t("vms.ruleViolations")}
          help={t("help.vms.ruleViolations")}
          info="vms.ruleViolations"
        >
          {violations.length > 0 ? (
            <span className="text-warning-fg">{violations.join(", ")}</span>
          ) : (
            "—"
          )}
        </Row>
        {!spec.container && (
          <Row label={t("vms.guest.agent")}>
            <Link to={tabHref("guest")} className="underline-offset-2 hover:underline">
              {t(spec.guest_agent ? "vms.on" : "vms.haOff")}
            </Link>
          </Row>
        )}
        <Row label={t("vms.created")}>{formatTime(uuidTime(vm.id), i18n.language)}</Row>
        <TemplateRow vm={vm} />
        {spec.container && (
          <Row label={t("vms.isolation")}>
            {t(strongContainer(vm) ? "vms.isolationStrong" : "vms.isolationShared")}
          </Row>
        )}
        {spec.container && (
          <Row label="ID">
            <span className="font-mono text-xs break-all">{vm.id}</span>
          </Row>
        )}
      </dl>
      {!spec.container && (
        <details className="mt-2 border-t pt-2 text-[13px]">
          <summary className="w-fit cursor-pointer rounded text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring">
            {t("vms.overview.advanced")}
          </summary>
          <dl className="mt-1 grid grid-cols-1 gap-x-8 md:grid-cols-2">
            <Row label={t("vms.cpu")} help={t("help.vms.cpu")} info="cpu.mode">
              {t("vms.cpuValue", {
                sockets: spec.cpu.sockets ?? 1,
                cores: spec.cpu.cores,
                model: describeSpec(spec.cpu),
              })}
              {/* 켤 때 실제로 쓴 CPU(기준·숨김 목록을 적용한 것, 계획 63) */}
              {hw?.cpu_resolved && (
                <span className="block text-xs text-muted-foreground">
                  {t("cpu.running", { cpu: describeResolved(hw.cpu_resolved) })}
                </span>
              )}
            </Row>
            <Row label={t("vms.machine")} help={t("help.vms.machine")} info="vms.machine">
              {spec.machine}
            </Row>
            <Row label={t("vms.pid")}>{status.pid ?? "—"}</Row>
            {hw && (
              <Row label={t("vms.hotplug")} help={t("help.vms.hotplug")} info="vms.hotplug">
                {size.ports
                  ? t("vms.hotplugPorts", {
                      ...size.ports,
                      free: size.ports.ports - size.ports.used,
                    })
                  : t("vms.hotplugOff")}
              </Row>
            )}
            {hw?.cloud_init && (
              <Row label={t("vms.overview.ciInstance")}>
                <span className="font-mono text-xs break-all">
                  {t("vms.ciInstance", { id: hw.cloud_init })}
                </span>
              </Row>
            )}
            {(spec.firmware ?? "uefi") === "uefi" && (
              <Row
                label={t("vms.security.uefiVars")}
                help={t("help.vms.security.uefiVars")}
                info="vms.security.uefiVars"
              >
                {status.firmware_node
                  ? t("vms.security.varsOn", { node: nodeName(status.firmware_node) })
                  : t("vms.security.noVars")}
              </Row>
            )}
            <Row label="ID">
              <span className="font-mono text-xs break-all">{vm.id}</span>
            </Row>
          </dl>
        </details>
      )}
    </Section>
  );
}

/** 미리 보기를 켜 둔 채 두면 이만큼 뒤에 끊는다(콘솔 세션을 붙잡아 두지 않게) */
const PREVIEW_IDLE_MS = 3 * 60 * 1000;

/**
 * 콘솔 칸: "새 탭으로 열기"는 콘솔 화면을, "화면 미리 보기"는 이 칸에서 지금 화면을 보인다(보기 전용 — 입력은 콘솔 화면에서).
 * 미리 보기는 눌렀을 때만 잇고(개요를 열 때마다 콘솔 세션을 만들지 않는다) "미리 보기 끄기"로 끊는다. VM이 꺼지거나(다시 켜져도
 * 저절로 잇지 않는다) 브라우저 탭이 가려지거나 3분이 지나면 스스로 끊는다.
 */
function ConsoleCard({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const remote = useApiScope();
  const [preview, setPreview] = useState(false);
  const live = vm.status.phase === "running" || vm.status.phase === "migrating";
  const href = `/vms/${encodeURIComponent(vm.name)}/console`;
  // 꺼지면 미리 보기도 끈다 — 다시 켜졌을 때 묻지 않고 잇지 않게
  if (preview && !live) {
    setPreview(false);
  }
  useEffect(() => {
    if (!preview) return;
    const stop = () => setPreview(false);
    const hidden = () => document.hidden && stop();
    const timer = setTimeout(stop, PREVIEW_IDLE_MS);
    document.addEventListener("visibilitychange", hidden);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", hidden);
    };
  }, [preview]);
  return (
    <Section
      title={t("vms.action.console")}
      actions={
        live && (
          <>
            {preview && (
              <Button variant="outline" size="sm" onClick={() => setPreview(false)}>
                {t("vms.overview.previewStop")}
              </Button>
            )}
            <Button variant="outline" size="sm" asChild>
              <Link to={href} target="_blank">
                {t("vms.overview.openConsole")}
              </Link>
            </Button>
          </>
        )
      }
    >
      {live && preview ? (
        <Suspense fallback={<div className="aspect-video w-full rounded-md bg-black" />}>
          <VmConsole vm={vm} preview remote={remote} />
        </Suspense>
      ) : (
        <div className="flex aspect-video w-full flex-col items-center justify-center gap-2 rounded-md bg-neutral-900 text-[13px] text-neutral-300">
          <Monitor aria-hidden className="size-7 opacity-70" />
          {live ? (
            <Button variant="secondary" size="sm" onClick={() => setPreview(true)}>
              {t("vms.overview.preview")}
            </Button>
          ) : (
            <p>{t("vms.overview.consoleOff")}</p>
          )}
        </div>
      )}
    </Section>
  );
}

/** 이 VM의 최근 작업 몇 줄(상태 · 무엇 · 시작한 시각 `2026-12-02 20:41:07`) — 줄을 누르면 작업 서랍, 모두는 기록 탭 */
function RecentTasks({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const tasks = useList("task");
  const nodes = useList("node");
  const taskHref = useTaskHref();
  const mine = useMemo(
    () =>
      newestFirst((tasks.data ?? []).filter((task) => task.spec.target === vm.id)).slice(
        0,
        RECENT_TASKS,
      ),
    [tasks.data, vm.id],
  );
  return (
    <Section
      title={t("vms.overview.recentTasks")}
      card
      actions={
        <Link to={tabHref("history")} className="text-[13px] underline-offset-2 hover:underline">
          {t("vms.overview.allTasks")}
        </Link>
      }
    >
      {mine.length === 0 ? (
        <p className="text-[13px] text-muted-foreground">{t("vms.overview.noTasks")}</p>
      ) : (
        <ul className="flex flex-col gap-1.5">
          {mine.map((task) => (
            <li key={task.id} className="flex min-w-0 items-center gap-2 text-[13px]">
              <StatusChip
                tone={TASK_TONE[task.status.state]}
                busy={task.status.state === "running"}
              >
                {t(`tasks.state.${task.status.state}`)}
              </StatusChip>
              <Link
                to={taskHref(task.id)}
                className="min-w-0 flex-1 truncate underline-offset-2 hover:underline"
              >
                {describeTask(task, t, vm.name, (id) => nodes.data?.find((n) => n.id === id)?.name)}
              </Link>
              <Stamp time={uuidTime(task.id)} className="shrink-0 text-xs text-muted-foreground" />
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

/** 보호: 백업(수·마지막)과 "지금 백업", 이 VM을 담는 백업 일정, 스냅샷(수·예약), HA, 복제 대상 */
function Protection({ vm }: { vm: Vm }) {
  const { t, i18n } = useTranslation();
  const can = useVmCan(vm);
  const perms = usePermissions();
  const nodes = useList("node");
  const volumes = useList("volume");
  const backups = useList("backup");
  const snapshots = useList("snapshot");
  const pools = useList("storage-pool");
  const jobs = useList("backup-job");
  const mine = newestBackups((backups.data ?? []).filter((b) => b.spec.vm === vm.id));
  // 마지막 백업 = 되돌릴 수 있는(준비된) 것 가운데 가장 새 것 — 만드는 중이거나 실패한 것은 세지 않는다
  const last = mine.find((b) => b.status.phase === "ready" && b.status.created_at != null)?.status
    .created_at;
  // HA인데 노드 로컬 디스크에 복제가 없으면 다른 노드에서 켤 수 없다(복제 카드와 같은 경고). HA가 복제본으로 켠 마지막 복구도 보인다.
  const warning =
    volumes.isSuccess && pools.isSuccess ? replicationWarning(vm, volumes.data, pools.data) : null;
  const recovery = vm.status.last_recovery;
  const nodeName = (id: string) => nodes.data?.find((n) => n.id === id)?.name ?? id;
  const count = (snapshots.data ?? []).filter((s) => s.spec.vm === vm.id).length;
  const schedules = (jobs.data ?? []).filter((job) => {
    const sel = job.spec.vms;
    if (!job.spec.enabled) return false;
    if ("all" in sel) return sel.all;
    if ("names" in sel) return sel.names.includes(vm.name);
    return Object.entries(sel.labels).every(([k, v]) => vm.labels?.[k] === v);
  });
  const ha = haPolicy(vm.spec);
  const replicas = vm.spec.replication ?? [];
  const schedule = vm.spec.snapshot_schedule;
  // 서버는 시작·정지 중이거나 라이브 복원 중인 VM을 백업하지 않는다.
  const blocked = isBusy(vm) || !!vm.status.live_restore;
  return (
    <Section
      title={t("vms.overview.protection")}
      card
      actions={
        can("backup.create") && (
          <BackupNowButton
            vm={vm}
            size="sm"
            disabled={blocked || !pools.isSuccess || !backups.isSuccess}
          />
        )
      }
    >
      <dl className="flex flex-col [&>div:first-child]:pt-0 [&>div:last-child]:pb-0">
        <Row label={t("vms.overview.backups")}>
          <Link
            to={tabHref("recovery", BACKUPS_HASH)}
            className="underline-offset-2 hover:underline"
          >
            {backups.data ? t("vms.overview.count", { count: mine.length }) : "—"}
          </Link>
          {last != null && (
            <span className="text-muted-foreground">
              {" · "}
              {t("vms.overview.lastBackup")} <Stamp time={new Date(last * 1000)} />
            </span>
          )}
        </Row>
        <Row label={t("vms.overview.backupJobs")}>
          {!perms.reads("backup-job") || !jobs.data
            ? "—"
            : schedules.length > 0
              ? schedules.map((j) => j.name).join(", ")
              : t("vms.overview.none")}
        </Row>
        <Row label={t("vms.overview.snapshots")}>
          <Link to={tabHref("recovery")} className="underline-offset-2 hover:underline">
            {snapshots.data ? t("vms.overview.count", { count }) : "—"}
          </Link>
          <span className="text-muted-foreground">
            {" · "}
            {schedule
              ? t("vms.overview.scheduled", {
                  every: whenText(t, schedule, browserOffset()),
                })
              : t("vms.overview.unscheduled")}
          </span>
        </Row>
        <Row label={t("vms.haPolicy")}>{ha ? t(`vms.haState.${ha.state}`) : t("vms.haOff")}</Row>
        {replicas.length > 0 && (
          <Row label={t("vms.replication.title")}>
            <Link
              to={tabHref("recovery", "#replication")}
              className="underline-offset-2 hover:underline"
            >
              {t("vms.overview.replicas", { count: replicas.length })}
            </Link>
          </Row>
        )}
      </dl>
      {warning && (
        <p className="mt-2 border-t pt-2 text-[13px] text-warning-fg">
          {t("vms.replication.noReplica", warning)}
        </p>
      )}
      {recovery && (
        <p className="mt-2 border-t pt-2 text-[13px] text-muted-foreground">
          {t("vms.replication.lastRecovery", {
            time: formatTime(new Date(recovery.at * 1000), i18n.language),
            from: nodeName(recovery.from),
            node: nodeName(recovery.node),
            synced: formatTime(new Date(recovery.synced_at * 1000), i18n.language),
          })}
        </p>
      )}
    </Section>
  );
}
