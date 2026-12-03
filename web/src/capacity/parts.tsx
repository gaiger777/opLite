// 용량 계획 화면의 조각: 업그레이드 안내, N+1 판정 띠, 장애 결과(옮김·못 켬·꺼진 채 남음·노드 뒤 상태). HA 대비 탭과 시뮬레이션
// 탭이 같이 쓴다.
import { cn } from "cn";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";

import { ApiError } from "@/api/client";
import { type HaReadiness, isUpgrading, type SimFailure, type SimNodeAfter } from "@/capacity/api";
import { ReadinessChip, strandedCount, worstNode } from "@/capacity/ReadinessChip";
import { ListPending } from "@/components/ListPending";
import { UsageMeter } from "@/components/UsageMeter";
import { Button } from "@/components/ui/button";
import { OverTag } from "@/dashboard/MeterFacts";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";
import { formatCapacity, formatTime } from "@/lib/format";
import { useCapacity } from "@/physical/api";

/**
 * 이름이 칸 안에 든 입력 하나(계획 85 규칙 "거르기 줄: 한 줄·이름은 칸 안"): 테 하나 안에 옅은 이름표와 고르는 칸·입력. 이름표는
 * 진짜 `<label>`이라 읽어 주기·시험의 이름이 그대로다. 줄에 여럿을 나란히 두고 좁으면 다음 줄로 넘긴다.
 */
export function InlineField({
  id,
  label,
  className,
  children,
}: {
  id: string;
  label: string;
  className?: string;
  children: React.ReactNode;
}) {
  return (
    <div
      data-slot="inline-field"
      className={cn(
        "flex min-w-0 items-center rounded-lg border border-input bg-transparent shadow-xs focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50 dark:bg-input/30",
        // 안의 칸은 테·그림자·포커스 테 없이(바깥 테가 맡는다)
        "[&_[data-slot=native-select]]:h-[calc(var(--control-h)-2px)] [&_[data-slot=native-select]]:border-0 [&_[data-slot=native-select]]:bg-transparent [&_[data-slot=native-select]]:pl-1.5 [&_[data-slot=native-select]]:shadow-none [&_[data-slot=native-select]]:focus-visible:ring-0 [&_[data-slot=native-select]]:aria-expanded:ring-0",
        "[&_[data-slot=input]]:h-[calc(var(--control-h)-2px)] [&_[data-slot=input]]:border-0 [&_[data-slot=input]]:bg-transparent [&_[data-slot=input]]:pl-1.5 [&_[data-slot=input]]:focus-visible:ring-0 dark:[&_[data-slot=input]]:bg-transparent",
        className,
      )}
    >
      <label
        htmlFor={id}
        className="shrink-0 pl-2.5 text-xs whitespace-nowrap text-muted-foreground"
      >
        {label}
      </label>
      {children}
    </div>
  );
}

/** HA 비상 천장에도 자리가 없는 까닭(서버 `failover_shortfall` — 계획 86-3)인지 */
const FAILOVER_SHORTFALL = "even for a failover restart";

/**
 * 못 켜는 VM의 까닭: 서버의 영어 글 그대로이되, 오버커밋 비상 천장에도 들지 않은 까닭(계획 86)은 쉬운 말을 앞에 두고 서버 글은
 * 자세히로 남긴다.
 */
export function StrandedReason({ reason }: { reason: string }) {
  const { t } = useTranslation();
  if (!reason.includes(FAILOVER_SHORTFALL)) {
    return <>{reason}</>;
  }
  return (
    <>
      <span data-failover-shortfall>{t("capacityPlan.result.failoverShortfall")}</span>
      <span className="block text-muted-foreground">{reason}</span>
    </>
  );
}

/** 섞인 판(409)이면 업그레이드 안내, 그 밖의 실패·읽는 중은 `ListPending` */
export function Pending({ error }: { error: unknown }) {
  const { t } = useTranslation();
  if (isUpgrading(error)) {
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("capacityPlan.upgrading")}
      </p>
    );
  }
  return <ListPending error={error} />;
}

/** 시뮬레이션 오류 문장: 429 `simulation_busy`·503 `simulation_timeout`은 쉬운 문구만(서버의 영어 설명을 덧붙이지 않는다) */
export function simErrorMessage(t: TFunction, error: unknown): string {
  if (
    error instanceof ApiError &&
    (error.code === "simulation_busy" || error.code === "simulation_timeout")
  ) {
    return t(`errors.${error.code}`);
  }
  return errorMessage(t, error);
}

/**
 * 미리 보기·시뮬레이션이 실패했을 때: 문장 + "다시 시도". 섞인 판(409)이면 업그레이드 안내. 다른 대화상자 안의 곁들이 미리
 * 보기(비우기)는 `alert={false}` — 대화상자 자신의 오류 알림과 겹치지 않게.
 */
export function SimError({
  error,
  onRetry,
  alert = true,
}: {
  error: unknown;
  onRetry(): void;
  alert?: boolean;
}) {
  const { t } = useTranslation();
  if (isUpgrading(error)) return <Pending error={error} />;
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-sm">
      <p role={alert ? "alert" : undefined} className="text-destructive">
        {simErrorMessage(t, error)}
      </p>
      <Button variant="outline" size="sm" onClick={onRetry}>
        {t("capacityPlan.retry")}
      </Button>
    </div>
  );
}

/** 요청자가 볼 수 없는(폴더 권한) VM 수 — 서버가 이름 없이 수(`hidden_vms`)로만 낸다(리뷰 1). 0이면 아무것도 없다. */
export function HiddenVms({ count, className }: { count?: number; className?: string }) {
  const { t } = useTranslation();
  if (!count) return null;
  return (
    <p className={className ?? "text-sm text-muted-foreground"} data-hidden-vms={count}>
      {t("capacityPlan.hiddenVms", { count })}
    </p>
  );
}

/** N+1 판정 띠: 칩 + 쉬운 말 설명 + 가장 나쁜 경우에 남는 메모리 + HA 예약 */
export function ReadinessBand({ readiness }: { readiness: HaReadiness }) {
  const { t } = useTranslation();
  const worst = worstNode(readiness);
  const hidden = readiness.nodes.reduce((sum, n) => sum + (n.hidden_vms ?? 0), 0);
  const explain =
    readiness.level === "ok"
      ? t("capacityPlan.ha.explain.ok")
      : readiness.level === "degraded"
        ? t("capacityPlan.ha.explain.degraded")
        : t("capacityPlan.ha.explain.insufficient", {
            node: worst?.name ?? "",
            count: worst ? strandedCount(worst) : 0,
          });
  return (
    <div
      data-readiness={readiness.level}
      className="flex flex-col gap-2 rounded-lg border px-4 py-3"
    >
      <ReadinessChip readiness={readiness} />
      <p className="text-sm">{explain}</p>
      <HiddenVms count={hidden} />
      <p className="text-sm text-muted-foreground">
        {readiness.worst
          ? t("capacityPlan.ha.spareWorst", {
              spare: formatCapacity(readiness.spare_mib),
              node: readiness.worst,
            })
          : t("capacityPlan.ha.spare", { spare: formatCapacity(readiness.spare_mib) })}
      </p>
      {readiness.reserve && (
        <p
          className={
            readiness.reserve.ok ? "text-sm text-muted-foreground" : "text-sm text-warning-fg"
          }
        >
          {t(readiness.reserve.ok ? "capacityPlan.ha.reserveOk" : "capacityPlan.ha.reserveShort", {
            used: formatCapacity(readiness.reserve.used_mib),
            capacity: formatCapacity(readiness.reserve.capacity_mib),
            reserve: formatCapacity(readiness.reserve.reserve_mib),
          })}
        </p>
      )}
    </div>
  );
}

/** 계산한 때 + 오래됨 */
export function ComputedAt({ at, stale }: { at?: number; stale: boolean }) {
  const { t, i18n } = useTranslation();
  return (
    <p className="text-xs text-muted-foreground">
      {at != null &&
        t("capacityPlan.ha.computedAt", { time: formatTime(new Date(at * 1000), i18n.language) })}
      {stale && <span className="ml-2 text-warning-fg">{t("capacityPlan.ha.stale")}</span>}
    </p>
  );
}

/** 노드 뒤 상태: 할당 메모리의 전(지금)·후 막대. 넘치면 빗금과 "×1.3", 추정 사용이 95 %를 넘으면 위험 글. */
function NodesAfter({ nodes }: { nodes: SimNodeAfter[] }) {
  const { t } = useTranslation();
  const capacity = useCapacity();
  const before = new Map((capacity.data?.nodes ?? []).map((n) => [n.id, n]));
  const shown = nodes.filter((n) => n.received > 0 || n.overcommitted || n.oom_risk);
  const gib = formatCapacity;
  if (shown.length === 0) return null;
  return (
    <div className="flex flex-col gap-2">
      <p className="text-sm font-medium">{t("capacityPlan.result.nodesAfter")}</p>
      <ul className="grid grid-cols-1 gap-3 md:grid-cols-2">
        {shown.map((n) => {
          const cap = before.get(n.node);
          // 지금(보통 메모리): hugepages VM의 몫을 뺀 할당
          const now = cap
            ? cap.memory.allocated_mib - (cap.memory.allocated_hugepages_mib ?? 0)
            : undefined;
          return (
            <li key={n.node} className="flex min-w-0 flex-col gap-1 rounded-md border px-3 py-2">
              <p className="text-sm font-medium">
                {n.name}
                <span className="ml-2 text-xs font-normal text-muted-foreground">
                  {t("capacityPlan.result.received", { count: n.received })}
                </span>
              </p>
              <UsageMeter
                size="sm"
                hideLabel
                label={t("capacityPlan.result.memAlloc", { node: n.name })}
                rows={[
                  ...(now != null
                    ? [
                        {
                          name: t("capacityPlan.result.before"),
                          value: now,
                          total: n.mem_usable_mib,
                          text: `${formatCapacity(now)} / ${formatCapacity(n.mem_usable_mib)}`,
                        },
                      ]
                    : []),
                  {
                    name: t("capacityPlan.result.after"),
                    value: n.mem_alloc_mib,
                    total: n.mem_usable_mib,
                    text: `${formatCapacity(n.mem_alloc_mib)} / ${formatCapacity(n.mem_usable_mib)}`,
                  },
                ]}
              />
              {/* 오버커밋 한도(계획 86): 복구 뒤 이 노드의 설정 비율 — 넘으면 비상 복구로 넘긴 것 */}
              {n.limits && (
                <p
                  data-limits
                  className="flex flex-wrap items-baseline gap-x-1.5 text-xs text-muted-foreground tabular-nums"
                >
                  <span>
                    {t("capacityPlan.result.limits", {
                      vcpus: n.limits.vcpus_committed,
                      vcpuLimit: n.limits.vcpus_allocatable,
                      memory: gib(n.limits.memory_committed_mib),
                      memoryLimit: gib(n.limits.memory_allocatable_mib),
                    })}
                  </span>
                  {(n.limits.over_cpu || n.limits.over_memory) && (
                    <OverTag label={t("capacityPlan.result.overLimit")} />
                  )}
                </p>
              )}
              {n.oom_risk && (
                <p className="text-xs text-danger-fg">
                  {t("capacityPlan.result.oomRisk", {
                    used: formatCapacity(n.mem_used_est_mib ?? 0),
                  })}
                </p>
              )}
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** 장애 하나의 결과: 옮겨 갈 곳, 못 켜는 VM(까닭), 꺼진 채 남는 VM, 받는 노드의 전·후 */
export function FailureResult({ failure }: { failure: SimFailure }) {
  const { t, i18n } = useTranslation();
  const stranded = failure.stranded;
  return (
    <div className="flex flex-col gap-4">
      {failure.moves.length === 0 && stranded.length === 0 ? (
        !failure.hidden_vms && (
          <p className="text-sm text-muted-foreground">{t("capacityPlan.result.noHaVms")}</p>
        )
      ) : (
        <Table
          aria-label={t("capacityPlan.result.movesTitle", { nodes: failure.failed.join(", ") })}
        >
          <TableHeader>
            <TableRow>
              <TableHead>{t("capacityPlan.result.vm")}</TableHead>
              <TableHead>{t("capacityPlan.result.to")}</TableHead>
              <TableHead>{t("capacityPlan.result.note")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {failure.moves.map((m) => (
              <TableRow key={m.vm}>
                <TableCell className="font-medium">{m.vm_name}</TableCell>
                <TableCell>{m.to_name}</TableCell>
                <TableCell className="text-xs text-muted-foreground">
                  {[
                    m.stays_stopped && t("capacityPlan.result.staysStopped"),
                    m.replica_at != null &&
                      t("capacityPlan.result.replica", {
                        time: formatTime(new Date(m.replica_at * 1000), i18n.language),
                      }),
                    (m.broken_rules ?? []).length > 0 &&
                      t("capacityPlan.result.broken", { rules: m.broken_rules!.join(", ") }),
                  ]
                    .filter(Boolean)
                    .join(" · ") || "—"}
                </TableCell>
              </TableRow>
            ))}
            {stranded.map((s) => (
              <TableRow key={s.vm} data-stranded="">
                <TableCell className="font-medium">{s.vm_name}</TableCell>
                <TableCell className="font-medium text-danger-fg">
                  {s.stays_stopped
                    ? t("capacityPlan.result.noPlaceStopped")
                    : t("capacityPlan.result.cannotStart")}
                </TableCell>
                <TableCell className="text-xs">
                  <span className="text-muted-foreground">{t("capacityPlan.result.why")} </span>
                  <StrandedReason reason={s.reason} />
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      <HiddenVms count={failure.hidden_vms} />
      {failure.not_ha.length > 0 && (
        <p className="text-sm text-muted-foreground">
          {t("capacityPlan.result.notHa", {
            count: failure.not_ha.length,
            vms: failure.not_ha.map((v) => v.vm_name).join(", "),
          })}
        </p>
      )}
      <NodesAfter nodes={failure.nodes_after} />
    </div>
  );
}
