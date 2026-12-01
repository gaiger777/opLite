// 요약 숫자 5(계획 80-5, 설계 §3): 노드(정상/전체 + 오프라인·유지보수 칩), 가상 머신(실행/전체 + 정지·실패), CPU(사용 % +
// 할당 막대), 메모리(사용 % + 할당 막대), 경보(울리는 수 + 위험·경고·실패 작업 24시간). 노드·CPU·메모리는 클러스터 읽기가
// 있어야 보인다. CPU·메모리 사용·할당은 `/capacity`의 합(온라인 노드, 사용률은 스레드로 가중)이고 섞인 판(409)이면 노드·VM
// 목록으로 셈한 할당만이다. 노드들이 서로 다른 판을 돌리면 아래에 한 줄 경고(계획 75 그대로). 노드 칸에 하드웨어 이상 노드 수
// 칩(계획 82 — 0이면 숨김, 누르면 그 노드나 노드 목록)도.
import { cn } from "cn";
import { Cpu } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useAlerts } from "@/alerts/alerts";
import { formatValue } from "@/charts/format";
import { useList } from "@/api/live";
import type { Node, Vm } from "@/api/types";
import { InfoButton } from "@/components/InfoButton";
import { StatusChip } from "@/components/StatusChip";
import { Card } from "@/components/ui/card";
import { UsageMeter } from "@/components/UsageMeter";
import { clusterCapacity } from "@/dashboard/CapacityWidget";
import { hardwareOf, isHardwareBad } from "@/hardware/model";
import { errorMessage } from "@/i18n/errors";
import { uuidTime } from "@/lib/format";
import { compareVersions } from "@/lib/version";
import { useCapacity } from "@/physical/api";
import { CPU_OVERCOMMIT_LIMIT } from "@/physical/capacity";
import { isRinging } from "@/tasks/center";

/** 노드들이 돌리는 서로 다른 버전(낮은 것부터). 버전을 모르는 노드(옛 노드)는 뺀다. */
function nodeVersions(nodes: Node[]): string[] {
  const versions = new Set(nodes.flatMap((n) => (n.status.version ? [n.status.version] : [])));
  return [...versions].sort(compareVersions);
}

const DAY_MS = 24 * 60 * 60 * 1000;

/** CPU 할당 옆 ⓘ: 노드 용량도 vCPU로 말한다 — 논리 CPU(스레드) 수 = 1:1 기준 vCPU 용량(사용자 피드백) */
export function VcpuHelp({ className }: { className?: string }) {
  const { t } = useTranslation();
  return (
    <InfoButton
      topic="nodes.vcpu"
      label={t("home.vcpuHelp")}
      line={t("home.vcpuHelpLine")}
      className={className}
    />
  );
}

/**
 * 지난 24시간에 실패한 작업 수. 시각은 끝난 시각, 옛 노드가 끝내 없으면 만든 시각(UUIDv7). 홈을 오래 열어 두어도 맞게 1분마다
 * 기준을 옮긴다.
 */
export function useFailedTasks(): number {
  const tasks = useList("task");
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 60_000);
    return () => clearInterval(timer);
  }, []);
  const since = now - DAY_MS;
  return (tasks.data ?? []).filter(
    (task) =>
      task.status.state === "failed" &&
      (task.status.finished_at ?? uuidTime(task.id).getTime()) >= since,
  ).length;
}

function Kpi({
  title,
  value,
  unit,
  help,
  first = false,
  children,
}: {
  title: string;
  value: React.ReactNode;
  unit?: string;
  /** 제목 옆 ⓘ */
  help?: React.ReactNode;
  /** 휴대폰의 가로 줄에서 앞에(CPU·메모리 — 리뷰 2 작음 8) */
  first?: boolean;
  children?: React.ReactNode;
}) {
  const id = useId();
  // "불러오는 중"·오류 글은 작게(숫자 자리에 큰 글이 넘치지 않게)
  const words = typeof value === "string" && !/^[\d—]/.test(value);
  return (
    <Card
      role="group"
      aria-labelledby={id}
      className={cn(
        "min-w-0 gap-2 px-4 py-3.5 max-md:w-[42%] max-md:shrink-0 max-md:snap-start max-md:gap-1.5 max-md:px-3 max-md:py-3",
        first && "max-md:order-first",
      )}
    >
      <span className="flex items-center gap-1">
        <span id={id} className="text-xs text-muted-foreground">
          {title}
        </span>
        {help}
      </span>
      <div className="flex items-baseline gap-1.5">
        <span
          className={
            words
              ? "text-sm text-muted-foreground"
              : "truncate text-[26px] leading-none font-[650] tabular-nums"
          }
        >
          {value}
        </span>
        {unit && <span className="text-sm text-muted-foreground">{unit}</span>}
      </div>
      {children && (
        <div className="flex min-w-0 flex-col gap-1 text-xs text-muted-foreground">{children}</div>
      )}
    </Card>
  );
}

const pct = (part: number, total: number) => (total > 0 ? Math.round((part / total) * 100) : 0);

export function Kpis({ clusterRead }: { clusterRead: boolean }) {
  const { t } = useTranslation();
  const failedTasks = useFailedTasks();
  const nodes = useList("node");
  const vms = useList("vm");
  const alerts = useAlerts();
  const capacity = useCapacity(clusterRead);
  // 아직 받지 못했으면 "불러오는 중", 실패했으면 그 까닭(0으로 보이지 않게)
  const waiting = (q: { isError: boolean; error: unknown }) =>
    q.isError ? errorMessage(t, q.error) : t("common.loading");
  const loading = t("common.loading");
  const allNodes = (nodes.data ?? []).filter((n) => !n.spec.witness);
  const allVms = vms.data ?? [];
  const count = (phase: Vm["status"]["phase"]) =>
    allVms.filter((vm) => vm.status.phase === phase).length;
  const offline = allNodes.filter((n) => !n.status.online).length;
  const maintenance = allNodes.filter((n) => n.status.online && n.spec.maintenance).length;
  const healthy = allNodes.length - offline - maintenance;
  const hwBad = allNodes.filter((n) => isHardwareBad(hardwareOf(n)));
  const failed = count("failed");
  const ringing = (alerts.data?.alerts ?? []).filter(isRinging);
  const critical = ringing.filter((a) => a.severity === "critical").length;
  const versions = nodeVersions(nodes.data ?? []);
  const totals = capacity.data?.totals;
  // 섞인 판(409)·읽기 전: 노드·VM 목록으로 셈한 할당
  const legacy = nodes.data && vms.data ? clusterCapacity(nodes.data, vms.data) : undefined;
  const cpuAlloc = totals
    ? { value: totals.cpu.vcpus_allocated, total: totals.cpu.threads }
    : legacy && { value: legacy.vcpus, total: legacy.cpus };
  const memAlloc = totals
    ? { value: totals.memory.allocated_mib, total: totals.memory.total_mib }
    : legacy && { value: legacy.usedMib, total: legacy.memoryMib };
  const memUsed = totals?.memory.used_mib;
  return (
    <section aria-label={t("dashboard.health")} className="flex flex-col gap-3">
      {/* 휴대폰은 가로로 미는 한 줄(리뷰 1 중요 6 — 홈 길이), 그 위는 2열·5열 격자 */}
      <div className="flex snap-x snap-mandatory gap-2 overflow-x-auto pb-1 [scrollbar-width:none] max-md:-mx-4 max-md:scroll-px-4 max-md:px-4 md:grid md:grid-cols-2 md:gap-3 md:overflow-visible md:pb-0 lg:grid-cols-5">
        {clusterRead && (
          <Kpi
            title={t("dashboard.nodes")}
            value={nodes.data ? healthy : waiting(nodes)}
            unit={nodes.data ? t("home.ofHealthy", { total: allNodes.length }) : undefined}
          >
            {(offline > 0 || maintenance > 0 || hwBad.length > 0) && (
              <span className="flex flex-wrap gap-1">
                {offline > 0 && (
                  <StatusChip tone="danger">
                    {t("home.offlineCount", { count: offline })}
                  </StatusChip>
                )}
                {maintenance > 0 && (
                  <StatusChip tone="warning">
                    {t("home.maintenanceCount", { count: maintenance })}
                  </StatusChip>
                )}
                {hwBad.length > 0 && (
                  // 하드웨어 이상 노드(주의 이상) — 하나면 그 노드의 하드웨어 탭, 여럿이면 노드 목록
                  <Link
                    to={
                      hwBad.length === 1
                        ? `/nodes/${encodeURIComponent(hwBad[0]!.name)}?tab=hardware`
                        : "/nodes"
                    }
                    title={t("hardware.kpiNodes", { nodes: hwBad.map((n) => n.name).join(", ") })}
                    className="rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <StatusChip
                      tone={
                        hwBad.some((n) => hardwareOf(n)?.overall === "critical")
                          ? "danger"
                          : "warning"
                      }
                      icon={Cpu}
                      className="underline-offset-4 hover:underline"
                    >
                      {t("hardware.kpi", { count: hwBad.length })}
                    </StatusChip>
                  </Link>
                )}
              </span>
            )}
          </Kpi>
        )}
        <Kpi
          title={t("dashboard.vms")}
          value={vms.data ? count("running") + count("migrating") : waiting(vms)}
          unit={vms.data ? t("home.ofRunning", { total: allVms.length }) : undefined}
        >
          {vms.data && (
            <span>
              {t("home.stoppedCount", { count: count("stopped") })}
              {" · "}
              {failed > 0 ? (
                <Link
                  to="/vms?phase=failed"
                  className="font-medium text-danger-fg underline underline-offset-4"
                >
                  {t("dashboard.failedCount", { count: failed })}
                </Link>
              ) : (
                t("dashboard.failedCount", { count: 0 })
              )}
            </span>
          )}
        </Kpi>
        {clusterRead && (
          <Kpi
            first
            title={t("home.cpu")}
            help={<VcpuHelp className="-my-1" />}
            value={totals?.cpu.use_pct !== undefined ? `${Math.round(totals.cpu.use_pct)}%` : "—"}
            unit={t("home.used")}
          >
            {cpuAlloc && (
              <UsageMeter
                size="stack"
                hideLabel
                label={t("home.cpu")}
                rows={[
                  {
                    name: t("meter.allocated"),
                    value: cpuAlloc.value,
                    total: cpuAlloc.total,
                    // 짧게("1026 / 624 vCPU" + "×1.6") — 큰 수에서 잘리지 않게(리뷰 1 중요 7)
                    text: t("home.cpuAllocShort", {
                      vcpus: cpuAlloc.value,
                      threads: cpuAlloc.total,
                    }),
                    limit: CPU_OVERCOMMIT_LIMIT,
                  },
                ]}
              />
            )}
          </Kpi>
        )}
        {clusterRead && (
          <Kpi
            first
            title={t("home.memory")}
            value={
              memUsed !== undefined && totals ? `${pct(memUsed, totals.memory.total_mib)}%` : "—"
            }
            unit={t("home.used")}
          >
            {memAlloc && (
              <UsageMeter
                size="stack"
                hideLabel
                label={t("home.memory")}
                rows={[
                  {
                    name: t("meter.allocated"),
                    value: memAlloc.value,
                    total: memAlloc.total,
                    text: `${formatValue(memAlloc.value, "mib")} / ${formatValue(memAlloc.total, "mib")}`,
                  },
                ]}
              />
            )}
          </Kpi>
        )}
        <Kpi
          title={t("dashboard.alerts")}
          value={
            alerts.data ? (
              <span className={ringing.length > 0 ? "text-danger-fg" : undefined}>
                {ringing.length}
              </span>
            ) : alerts.isError ? (
              "—"
            ) : (
              loading
            )
          }
        >
          <span>
            <Link to="/alerts" className="underline-offset-4 hover:underline">
              {t("home.alertBreakdown", {
                critical,
                warning: ringing.length - critical,
              })}
            </Link>
            {failedTasks > 0 && (
              <>
                {" · "}
                <Link
                  to="/tasks?failed=1"
                  className="font-medium text-danger-fg underline underline-offset-4"
                >
                  {t("home.failedTasks", { count: failedTasks })}
                </Link>
              </>
            )}
          </span>
        </Kpi>
      </div>
      {/* 롤링 업그레이드 중이거나 멈춘 업그레이드가 있다. */}
      {versions.length > 1 && (
        <p
          role="alert"
          className="rounded-md border border-warning/50 bg-warning-soft px-3 py-2 text-sm"
        >
          {t("dashboard.mixedVersions", { versions: versions.join(", ") })}
        </p>
      )}
    </section>
  );
}
