// 상태 띠(클러스터 대시보드): 운영자의 첫 물음 "클러스터가 괜찮은가"에 답하는 한 줄 타일 — 제어부(쿼럼), 노드, 가상 머신, 울리는
// 경보, 노드 장애 대비(쉬운 말 — "노드 1대가 멈춰도 버팀"; 전문 용어 N+1은 작은 꼬리표로만, ⓘ가 무엇을 재는지 두 문장으로 말한다 —
// 대시보드 2차), 보호(백업), 저장소(계획 115). 타일은 높이 76px 한 줄(계획 115 — 상태 아이콘(색 + 모양)·이름, 한 단어 값, 한 줄
// 이유)이고 타일 전체가 그 화면으로 가는 링크다(안의 칩·작은 링크는 따로 눌린다). 머리의 배지(`HealthBadge`)는 "지금 처리할 것"
// 목록과 같은 것을 센다(주의·위험 타일도 그 목록에 한 줄씩 든다). 제어부·노드·장애 대비·보호·저장소는 클러스터 읽기가 있어야
// 보인다(폴더 사용자는 가상 머신·경보만). 노드들이 서로 다른 판을 돌리면 아래에 한 줄 경고(계획 75 그대로). 이미 받는 목록과
// `/cluster`·`/ha/readiness`·`/capacity`·경보 규칙만 쓴다(새 끝점 없음).
import { cn } from "cn";
import { CircleCheck, CircleDashed, Cpu, OctagonAlert, TriangleAlert } from "lucide-react";
import { useId } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useAlertRules, useAlerts } from "@/alerts/alerts";
import { useCluster, useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { Node, Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { useHaReadiness } from "@/capacity/api";
import { haVerdict } from "@/capacity/haVerdict";
import { InfoButton } from "@/components/InfoButton";
import { StatusChip } from "@/components/StatusChip";
import { Card } from "@/components/ui/card";
import { meterLevel, percentText } from "@/components/UsageMeter";
import { ATTENTION_ID, type AttentionItem } from "@/dashboard/attentionItems";
import { hardwareOf, isHardwareBad } from "@/hardware/model";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, uuidTime } from "@/lib/format";
import { useNow } from "@/lib/useNow";
import { compareVersions } from "@/lib/version";
import { isUpgrading, useCapacity } from "@/physical/api";
import { clusterDisks } from "@/physical/disks";
import { isRinging } from "@/tasks/center";

type Member = components["schemas"]["MemberView"];

/** 타일의 상태: 정상·주의·위험, 아직 모르거나 판정이 없으면 `neutral`(전체 상태에 넣지 않는다) */
export type HealthTone = "success" | "warning" | "danger" | "neutral";

export interface HealthTile {
  id: "quorum" | "nodes" | "vms" | "alerts" | "ha" | "backup" | "storage";
  tone: HealthTone;
  label: string;
  /** 큰 값("2 / 2 정상", "N+1 충족") */
  value: string;
  /** 값 아래 짧은 줄(읽어 주기 이름·전체 상태의 까닭에도 쓴다) */
  lines: string[];
  to: string;
  /** 줄 대신 그릴 것 — 같은 말을 따로 눌리는 칩·링크로(실패 VM, 하드웨어 이상, 실패 작업) */
  detail?: React.ReactNode;
  /** 아직 받지 못했다(`loading`) · 받지 못했다(`error`) — 값 자리가 "불러오는 중"·오류 글이다 */
  wait?: "loading" | "error";
  /** 받았지만 판정할 수 없다(판정 전·오래된 판정·다시 읽기 실패) — 전체 상태가 "정상"이라 말하지 못한다 */
  unknown?: boolean;
  /** 이름 옆 ⓘ(무엇을 재는지 — 도움말 주제와 한 줄) */
  help?: { topic: string; label: string; line: string };
  /** 이름 줄 끝의 작은 꼬리표(전문 용어 — "N+1") */
  tag?: string;
}

/** 노드들이 돌리는 서로 다른 버전(낮은 것부터). 버전을 모르는 노드(옛 노드)는 뺀다. */
export function nodeVersions(nodes: Node[]): string[] {
  const versions = new Set(nodes.flatMap((n) => (n.status.version ? [n.status.version] : [])));
  return [...versions].sort(compareVersions);
}

/**
 * 쿼럼 셈: 투표 멤버의 과반이 온라인이어야 클러스터가 쓰기를 받는다(온라인 > 전체 ÷ 2). `spare`는 쿼럼을 지킨 채 더 잃어도 되는
 * 투표 멤버 수다(2대 중 2대 = 0, 3대 중 3대 = 1).
 */
export function quorumOf(members: readonly Pick<Member, "voter" | "online">[]) {
  const voters = members.filter((m) => m.voter);
  const online = voters.filter((m) => m.online).length;
  const need = Math.floor(voters.length / 2) + 1;
  return { voters: voters.length, online, held: online >= need, spare: Math.max(0, online - need) };
}

const DAY_MS = 24 * 60 * 60 * 1000;

const ICON = {
  success: CircleCheck,
  warning: TriangleAlert,
  danger: OctagonAlert,
  neutral: CircleDashed,
} as const;

const ICON_COLOR: Record<HealthTone, string> = {
  success: "text-success-fg",
  warning: "text-warning-fg",
  danger: "text-danger-fg",
  neutral: "text-muted-foreground",
};

/** 작은 링크(타일 전체 링크 위에서 따로 눌린다 — 줄의 나머지는 눌림을 타일 링크로 흘린다) */
const SMALL_LINK = "pointer-events-auto font-medium underline underline-offset-4";

/**
 * 상태 타일들과 노드 버전. 머리의 전체 상태와 상태 띠가 같은 값을 쓴다(질의는 react-query가 한 번만 보낸다). 아직 받지 못한 값은
 * `neutral` 타일("불러오는 중"·오류 글)이다 — 0으로 보이지 않게.
 */
export function useClusterHealth(clusterRead: boolean): {
  tiles: HealthTile[];
  versions: string[];
  cluster: components["schemas"]["ClusterView"] | undefined;
  /** 리더 이름: Node 리소스, 클러스터 멤버, 그래도 없으면(합류 중) id 끝 8자. 리더가 없으면 없다. */
  leader: string | undefined;
  /** `/cluster`를 다시 읽지 못했다 — 가진 멤버·리더는 옛 값이라 지금 것으로 말하면 안 된다 */
  clusterStale: boolean;
} {
  const { t } = useTranslation();
  // 지난 24시간(실패 작업·백업)은 홈을 오래 열어 두어도 맞게 1분마다 기준을 옮긴다
  const since = useNow(60_000) - DAY_MS;
  const nodes = useList("node");
  const vms = useList("vm");
  const tasks = useList("task");
  const jobs = useList("backup-job");
  const backups = useList("backup");
  const alerts = useAlerts();
  const cluster = useCluster(clusterRead);
  const readiness = useHaReadiness(clusterRead);
  const capacity = useCapacity(clusterRead);
  const perms = usePermissions();
  // 경보 규칙은 루트 `alert.read`가 읽는다(없으면 규칙이 꺼졌는지 모른 채 울리는 수만 보인다)
  const rules = useAlertRules(perms.has("alert.read"));
  // 아직 받지 못했으면 "불러오는 중", 실패했으면 그 까닭(둘 다 중립 — 0이나 정상으로 보이지 않게)
  const waiting = (q: {
    isError: boolean;
    error: unknown;
  }): Pick<HealthTile, "tone" | "value" | "lines" | "wait"> => ({
    tone: "neutral",
    value: q.isError ? errorMessage(t, q.error) : t("common.loading"),
    lines: [],
    wait: q.isError ? "error" : "loading",
  });
  const tiles: HealthTile[] = [];
  // 다시 읽기가 실패하면 옛 답이 남는다 — 리더·쿼럼을 지금 값처럼 보이지 않는다
  const clusterStale = cluster.isError && !!cluster.data;
  const leaderId = clusterStale ? undefined : cluster.data?.leader;
  const leader = leaderId
    ? ((nodes.data ?? []).find((n) => n.id === leaderId)?.name ??
      cluster.data!.members.find((m) => m.id === leaderId)?.name ??
      leaderId.slice(-8))
    : undefined;

  if (clusterRead) {
    // 멤버 표(투표 멤버·위트니스 설명)가 있는 클러스터 화면으로
    const tile = { id: "quorum", label: t("home.health.quorum"), to: "/nodes" } as const;
    const q = quorumOf(cluster.data?.members ?? []);
    if (!cluster.data) {
      tiles.push({ ...tile, ...waiting(cluster) });
    } else if (clusterStale || q.voters === 0) {
      // 다시 읽지 못했거나 멤버를 모른다(합류 중인 답) — "쿼럼 잃음"이 아니라 모름
      tiles.push({
        ...tile,
        tone: "neutral",
        value: t("home.health.unknown"),
        lines: [t(clusterStale ? "home.health.clusterStale" : "home.health.noMembers")],
        unknown: true,
      });
    } else {
      const votersLine = [
        t("home.health.voters", { online: q.online, total: q.voters }),
        leader && t("home.leaderIs", { name: leader }),
      ]
        .filter(Boolean)
        .join(" · ");
      if (!q.held || !leader) {
        tiles.push({
          ...tile,
          tone: "danger",
          value: q.held ? t("dashboard.noLeader") : t("home.health.quorumLost"),
          lines: [votersLine],
        });
      } else if (q.voters === 1) {
        // 한 대짜리 클러스터는 여유가 없는 것이 정상이다
        tiles.push({
          ...tile,
          tone: "success",
          value: t("home.health.singleNode"),
          lines: [votersLine],
        });
      } else if (q.spare === 0) {
        // 쿼럼은 지키지만 한 대만 더 잃으면 멈춘다: 모두 켜져 있으면 짜임새의 문제(위트니스 없는 2대 — 투표 전용 노드를
        // 권한다), 꺼진 멤버가 있으면 그 멤버를 되살릴 일이다
        const down = q.online < q.voters;
        tiles.push({
          ...tile,
          tone: "warning",
          value: t(down ? "home.health.quorumHeld" : "home.health.noSpare"),
          lines: [votersLine, t(down ? "home.health.noSpareDown" : "home.health.noSpareHint")],
        });
      } else {
        tiles.push({
          ...tile,
          tone: q.online < q.voters ? "warning" : "success",
          value: q.online < q.voters ? t("home.health.quorumHeld") : t("home.health.tone.success"),
          lines: [votersLine, t("home.health.spare", { count: q.spare })],
        });
      }
    }
  }

  if (clusterRead) {
    const tile = { id: "nodes", label: t("dashboard.nodes"), to: "/nodes" } as const;
    if (!nodes.data) {
      tiles.push({ ...tile, ...waiting(nodes) });
    } else {
      const all = nodes.data.filter((n) => !n.spec.witness);
      // 유지보수로 내린 노드는 계획된 것이다(주의) — 위험은 뜻밖에 꺼진 노드와 하드웨어 위험만
      const offline = all.filter((n) => !n.status.online && !n.spec.maintenance).length;
      const maintenance = all.filter((n) => n.spec.maintenance).length;
      const hwBad = all.filter((n) => isHardwareBad(hardwareOf(n)));
      const hwCritical = hwBad.some((n) => hardwareOf(n)?.overall === "critical");
      tiles.push({
        ...tile,
        tone:
          offline > 0 || hwCritical
            ? "danger"
            : maintenance > 0 || hwBad.length > 0
              ? "warning"
              : "success",
        value: `${all.length - offline - maintenance} ${t("home.ofHealthy", { total: all.length })}`,
        lines: [
          [
            offline > 0 && t("home.offlineCount", { count: offline }),
            maintenance > 0 && t("home.maintenanceCount", { count: maintenance }),
            hwBad.length > 0 && t("hardware.kpi", { count: hwBad.length }),
          ]
            .filter(Boolean)
            .join(" · "),
        ].filter(Boolean),
        // 하드웨어 칩만 따로 눌린다 — 칩이 없으면 덮는 줄을 두지 않는다(타일 링크가 눌리지 않는 자리가 생기지 않게)
        detail: hwBad.length > 0 && (
          <span className="flex flex-wrap gap-1">
            {offline > 0 && (
              <StatusChip tone="danger">{t("home.offlineCount", { count: offline })}</StatusChip>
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
                className="pointer-events-auto rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                <StatusChip
                  tone={hwCritical ? "danger" : "warning"}
                  icon={Cpu}
                  className="underline-offset-4 hover:underline"
                >
                  {t("hardware.kpi", { count: hwBad.length })}
                </StatusChip>
              </Link>
            )}
          </span>
        ),
      });
    }
  }

  {
    const tile = { id: "vms", label: t("dashboard.vms"), to: "/vms" } as const;
    if (!vms.data) {
      tiles.push({ ...tile, ...waiting(vms) });
    } else {
      const count = (phase: Vm["status"]["phase"]) =>
        vms.data.filter((vm) => vm.status.phase === phase).length;
      const failed = count("failed");
      tiles.push({
        ...tile,
        tone: failed > 0 ? "warning" : "success",
        // 옮기는 중인 VM도 실행 중으로 센다
        value: `${count("running") + count("migrating")} ${t("home.ofRunning", { total: vms.data.length })}`,
        lines: [
          `${t("home.stoppedCount", { count: count("stopped") })} · ${t("dashboard.failedCount", { count: failed })}`,
        ],
        detail: failed > 0 && (
          <span>
            {t("home.stoppedCount", { count: count("stopped") })}
            {" · "}
            <Link to="/vms?phase=failed" className={cn(SMALL_LINK, "text-warning-fg")}>
              {t("dashboard.failedCount", { count: failed })}
            </Link>
          </span>
        ),
      });
    }
  }

  {
    const tile = { id: "alerts", label: t("dashboard.alerts"), to: "/alerts" } as const;
    const failedTasks = (tasks.data ?? []).filter(
      (task) =>
        task.status.state === "failed" &&
        // 끝난 시각, 옛 노드가 끝내 없으면 만든 시각(UUIDv7)
        (task.status.finished_at ?? uuidTime(task.id).getTime()) >= since,
    ).length;
    const failedText = failedTasks > 0 ? [t("home.failedTasks", { count: failedTasks })] : [];
    const failedLink = failedTasks > 0 && (
      <Link to="/tasks?status=failed&period=24h" className={cn(SMALL_LINK, "text-warning-fg")}>
        {failedText[0]}
      </Link>
    );
    if (!alerts.data) {
      tiles.push({
        ...tile,
        tone: failedTasks > 0 ? "warning" : "neutral",
        value: alerts.isError ? "—" : t("common.loading"),
        lines: failedText,
        detail: failedLink,
        wait: alerts.isError ? "error" : "loading",
      });
    } else {
      const ringing = alerts.data.alerts.filter(isRinging);
      const critical = ringing.filter((a) => a.severity === "critical").length;
      // 답하지 않은·경보를 모르는 노드의 경보는 보이지 않는다 — 0이어도 "없다"고 말할 수 없다
      const silent = alerts.data.unreachable.length + alerts.data.unsupported.length;
      const silentText = silent > 0 ? [t("home.health.alertsSilent", { count: silent })] : [];
      // 켜진 규칙이 하나도 없으면 울릴 것이 없다 — 0은 "조용함"이 아니라 "보지 않음"이다(정상도 모름도 아닌 중립)
      const rulesOff = !!rules.data && !rules.data.some((r) => r.spec.enabled);
      const first =
        rulesOff && ringing.length === 0
          ? t("home.health.rulesOffLine")
          : t("home.alertBreakdown", { critical, warning: ringing.length - critical });
      tiles.push({
        ...tile,
        ...(rulesOff && ringing.length === 0
          ? {
              to: "/alerts?tab=rules",
              tone: failedTasks > 0 ? "warning" : "neutral",
              value: t("home.health.rulesOff"),
            }
          : {
              tone:
                critical > 0
                  ? "danger"
                  : ringing.length > 0 || failedTasks > 0
                    ? "warning"
                    : "success",
              value: String(ringing.length),
            }),
        lines: [first, ...silentText, ...failedText],
        detail: failedLink && (
          <span>
            {[first, ...silentText].join(" · ")} · {failedLink}
          </span>
        ),
        unknown: silent > 0,
      });
    }
  }

  // 노드 장애 대비: 리더가 미리 골라 본 판정(`haVerdict` — 용량 여유 카드의 칩과 같은 읽기). 섞인 판(409)이면 타일을 두지
  // 않는다(용량 여유 위젯이 업그레이드를 말한다).
  const verdict = haVerdict(t, readiness);
  if (clusterRead && verdict.kind !== "upgrading") {
    tiles.push({
      id: "ha",
      label: t("home.health.ha"),
      to: "/capacity-planning?tab=ha",
      help: {
        topic: "home.ha",
        label: t("home.health.ha"),
        line: t("home.health.haHelpLine"),
      },
      tag: "N+1",
      tone: verdict.tone,
      value: verdict.value,
      lines: verdict.line ? [verdict.line] : [],
      wait: verdict.kind === "loading" || verdict.kind === "error" ? verdict.kind : undefined,
      // 판정 전·오래된 판정만 "모름"이다(HA 꺼짐·지킬 VM 없음은 모름이 아니다 — 전체 상태를 막지 않는다)
      unknown: verdict.kind === "unknown" || undefined,
    });
  }

  // 보호: 백업 일정(백업 작업)과 지난 24시간의 백업 성공·실패. VM이 있는데 켜진 일정이 없으면 주의. 성공한 백업은 만든 시각
  // (`created_at`)이 있고, 실패한 백업은 서버가 그 시각을 적지 않는다 — id(UUIDv7 — `Resource::new`)의 시각으로 센다.
  if (clusterRead && perms.reads("backup-job") && perms.reads("backup")) {
    const tile = { id: "backup", label: t("home.health.backup") } as const;
    const failed = [jobs, backups].find((q) => q.isError);
    if (!jobs.data || !backups.data) {
      tiles.push({ ...tile, to: "/backups", ...waiting(failed ?? jobs) });
    } else {
      const enabled = jobs.data.filter((j) => j.spec.enabled).length;
      const recent = backups.data.filter(
        (b) =>
          (b.status.created_at != null ? b.status.created_at * 1000 : uuidTime(b.id).getTime()) >=
          since,
      );
      const ok = recent.filter((b) => b.status.phase === "ready").length;
      const bad = recent.filter((b) => b.status.phase === "failed").length;
      // 의심 판정(오탐으로 표시한 것은 빼고)과 검증 실패(지난 24시간에 검증한 것) — 백업은 있지만 믿기 어렵다
      const suspect = recent.filter(
        (b) => b.status.suspicion && b.status.suspicion.dismissed_at == null,
      ).length;
      const unverified = backups.data.filter(
        (b) => b.status.verify?.state === "failed" && b.status.verify.at * 1000 >= since,
      ).length;
      const unprotected = enabled === 0 && (vms.data ?? []).length > 0;
      tiles.push({
        ...tile,
        to: enabled === 0 ? "/backup-jobs" : "/backups",
        // 지킬 VM도 일정도 없으면 판정할 것이 없다(중립이지만 모름은 아니다 — 전체 상태를 막지 않는다)
        tone:
          unprotected || bad + suspect + unverified > 0
            ? "warning"
            : enabled === 0
              ? "neutral"
              : "success",
        value:
          enabled === 0
            ? t("home.health.noSchedule")
            : t("home.health.schedules", { count: enabled }),
        lines: [
          [
            t("home.health.backups24h", { ok, failed: bad }),
            suspect > 0 && t("home.health.suspect", { count: suspect }),
            unverified > 0 && t("home.health.verifyFailed", { count: unverified }),
          ]
            .filter(Boolean)
            .join(" · "),
        ],
      });
    }
  }

  // 저장소(계획 115): 디스크마다 한 번 센 사용률(자원 줄과 같은 값 — 주의 80 %·위험 95 %). 섞인 판(409)이면 타일을 두지 않는다.
  if (clusterRead && !isUpgrading(capacity.error)) {
    const tile = { id: "storage", label: t("home.health.storage"), to: "/storage-pools" } as const;
    if (!capacity.data) {
      tiles.push({ ...tile, ...waiting(capacity) });
    } else {
      const disks = clusterDisks(capacity.data);
      const level = meterLevel({ value: disks.used, total: disks.total });
      tiles.push({
        ...tile,
        // 풀이 없으면 판정할 것이 없다(중립 — 처음 설정이 풀을 말한다)
        tone:
          disks.total <= 0
            ? "neutral"
            : level === "danger"
              ? "danger"
              : level === "warn"
                ? "warning"
                : "success",
        value:
          disks.total <= 0
            ? t("home.health.noPools")
            : t("home.health.storageUsed", { percent: percentText(disks.used, disks.total) }),
        lines: disks.total <= 0 ? [] : [`${formatBytes(disks.used)} / ${formatBytes(disks.total)}`],
      });
    }
  }

  return {
    tiles,
    versions: nodeVersions(nodes.data ?? []),
    cluster: cluster.data,
    leader,
    clusterStale,
  };
}

/** 타일의 한 줄 글(전체 상태의 까닭, 링크의 읽어 주기 이름) */
const tileText = (tile: HealthTile) => [tile.value, ...tile.lines].join(" · ");

function Tile({ tile }: { tile: HealthTile }) {
  const { t } = useTranslation();
  const id = useId();
  const Icon = ICON[tile.tone];
  const line = tile.lines.filter(Boolean).join(" · ");

  return (
    <Card
      role="group"
      aria-labelledby={id}
      data-tile={tile.id}
      data-tone={tile.tone}
      // 휴대폰은 가로로 미는 줄의 한 칸. 그 위는 높이 76px 한 줄(이름·값·이유 한 줄씩 — 넘치면 잘리고 `title`에 전체)
      className="relative min-w-0 gap-0.5 px-3 py-2 transition-colors focus-within:ring-2 focus-within:ring-ring hover:bg-muted/40 max-md:w-[46%] max-md:shrink-0 max-md:snap-start md:h-[4.75rem]"
    >
      <span className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
        <Icon aria-hidden className={cn("size-3.5 shrink-0", ICON_COLOR[tile.tone])} />
        <span id={id} className="min-w-0 truncate">
          {tile.label}
        </span>
        {tile.tone !== "neutral" && tile.tone !== "success" && (
          <span className="sr-only">({t(`home.health.tone.${tile.tone}`)})</span>
        )}
        {/* ⓘ는 타일 링크 위에서 따로 눌린다 */}
        {tile.help && <InfoButton {...tile.help} className="relative z-10 -my-1 -ml-1" />}
        {tile.tag && (
          <span
            data-tile-tag
            title={t("home.health.haTagTitle")}
            className="ml-auto shrink-0 rounded border px-1 text-[10px] leading-4 text-muted-foreground"
          >
            {tile.tag}
          </span>
        )}
      </span>
      {/* 타일 전체가 링크다(`after`가 카드를 덮는다) — 읽어 주기 이름은 이름 + 값 + 줄 */}
      <Link
        to={tile.to}
        aria-label={`${tile.label}: ${tileText(tile)}`}
        title={tile.value}
        className={cn(
          "truncate outline-none after:absolute after:inset-0",
          // "불러오는 중"·오류 글은 작게(값 자리에 큰 글이 넘치지 않게)
          tile.wait
            ? "text-sm text-muted-foreground"
            : "text-base leading-snug font-[650] tabular-nums",
        )}
      >
        {tile.value}
      </Link>
      {tile.detail ? (
        // 줄은 눌림을 아래 타일 링크로 흘리고 안의 링크·칩만 따로 눌린다
        <div
          title={line}
          className="pointer-events-none relative z-10 max-w-full truncate text-xs text-muted-foreground [&_*]:whitespace-nowrap"
        >
          {tile.detail}
        </div>
      ) : (
        line && (
          <span title={line} className="truncate text-xs text-muted-foreground">
            {line}
          </span>
        )
      )}
    </Card>
  );
}

/** 상태 띠: 넓은 화면은 한 줄, 좁으면 네 칸씩 두 줄, 휴대폰은 가로로 미는 한 줄(홈 길이 — 옛 요약 숫자 줄과 같다) */
export function HealthStrip({
  tiles,
  versions,
}: {
  tiles: readonly HealthTile[];
  /** 노드들이 돌리는 서로 다른 버전 */
  versions: readonly string[];
}) {
  const { t } = useTranslation();
  return (
    <section aria-label={t("dashboard.health")} className="flex flex-col gap-3">
      <div className="flex snap-x snap-mandatory gap-2 overflow-x-auto [scrollbar-width:none] max-md:-mx-4 max-md:-my-1 max-md:scroll-px-4 max-md:px-4 max-md:py-1 md:grid md:grid-cols-4 md:gap-2 md:overflow-visible xl:auto-cols-fr xl:grid-flow-col xl:grid-cols-none">
        {tiles.map((tile) => (
          <Tile key={tile.id} tile={tile} />
        ))}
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

/**
 * 머리의 상태 배지(계획 115): "지금 처리할 것" 목록과 **같은 것을 센다** — 위험·주의 줄이 있으면 가장 높은 심각도와 목록의 줄 수,
 * 옆에 가장 중요한 이유 하나와 "외 N"(좁으면 이유를 감춘다). 누르면 그 목록으로 스크롤해 제목에 초점을 둔다. 위험·주의 줄이
 * 없으면: 아직 읽는 것이 있으면 "확인 중", 읽지 못했거나 판정이 없는 타일이 있으면 "일부 알 수 없음", 아니면 "정상" — 모르는
 * 것을 정상이라 하지 않는다.
 */
export function HealthBadge({
  tiles,
  items,
}: {
  tiles: readonly HealthTile[];
  /** "지금 처리할 것" 항목(읽는 중이면 `null`) */
  items: readonly AttentionItem[] | null;
}) {
  const { t } = useTranslation();
  const bad = (items ?? []).filter((x) => x.tone === "warning" || x.tone === "danger");
  if (!items || bad.length === 0) {
    const state =
      !items || tiles.some((x) => x.wait === "loading")
        ? "checking"
        : tiles.some((x) => x.wait === "error" || x.unknown)
          ? "partial"
          : "success";
    return state === "success" ? (
      <StatusChip tone="success" data-health="success" title={t("home.health.allOk")}>
        {t("home.health.tone.success")}
      </StatusChip>
    ) : (
      <StatusChip tone="neutral" data-health={state}>
        {t(`home.health.${state}`)}
      </StatusChip>
    );
  }
  const tone = bad.some((x) => x.tone === "danger") ? "danger" : "warning";
  const label = t(`home.health.tone.${tone}`);
  const top = items[0]!;
  return (
    <button
      type="button"
      aria-label={t("home.health.goList", { state: label, count: items.length })}
      onClick={() => {
        const heading = document.getElementById(ATTENTION_ID);
        heading?.scrollIntoView?.({ block: "start", behavior: "smooth" });
        heading?.focus({ preventScroll: true });
      }}
      className="flex min-w-0 items-center gap-2 rounded-full text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
    >
      <StatusChip tone={tone} data-health={tone} className="cursor-pointer">
        {label} {items.length}
      </StatusChip>
      <span
        data-health-reason
        title={top.title}
        className="min-w-0 truncate text-sm text-muted-foreground underline-offset-4 hover:underline max-md:hidden"
      >
        {top.title}
        {items.length > 1 && ` ${t("home.health.andMore", { count: items.length - 1 })}`}
      </span>
    </button>
  );
}
