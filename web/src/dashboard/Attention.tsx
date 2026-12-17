import { cn } from "cn";
import { AlertTriangle, CheckCircle2, CircleAlert, Info, ListTodo } from "lucide-react";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useLicense, useList } from "@/api/live";
import type { Task } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { alertPhase, type AlertView, subjectText, useAlerts } from "@/alerts/alerts";
import { SEVERITIES, severityTone } from "@/alerts/severity";
import { Button } from "@/components/ui/button";
import {
  ATTENTION_ID,
  type AttentionItem,
  type AttentionTone,
  bundleFailures,
  groupAlerts,
  groupFailures,
  isDefaultRule,
  isSnoozed,
  orderItems,
  runwayDays,
  shortReason,
  snooze,
  targetGone,
} from "@/dashboard/attentionItems";
import type { HealthTile } from "@/dashboard/HealthStrip";
import { formatDate, formatStamp, uuidTime } from "@/lib/format";
import { readUserPref } from "@/lib/prefs";
import { GUIDE_KEY, useSetupSteps } from "@/settings/SetupGuide";
import { licenseNotice } from "@/settings/licenseNotice";
import { failureTitle } from "@/tasks/failures/failure";
import { useFailureStrings } from "@/tasks/failures/strings";
import { useTaskHref } from "@/tasks/taskLink";
import { useTargetLookup } from "@/tasks/TaskTable";
import { alertHref, taskTarget } from "@/tasks/target";
import { describeTask } from "@/tasks/tasks";

/** 처음에 보이는 줄 수(나머지는 "n개 더") — 두 칸과 자원 줄이 1440×900 첫 화면에 들게(설계 115 §1) */
const SHOWN = 4;

const TONE_ICON: Record<AttentionTone, typeof Info> = {
  danger: CircleAlert,
  warning: AlertTriangle,
  todo: ListTodo,
  info: Info,
};
const TONE_TEXT: Record<AttentionTone, string> = {
  danger: "text-danger-fg",
  warning: "text-warning-fg",
  todo: "text-brand-fg",
  info: "text-muted-foreground",
};

/** 상태 타일의 영향: 클러스터 전체(제어부·노드·저장소)는 0, 여러 VM(장애 대비·보호·VM)은 1 */
const TILE_IMPACT: Partial<Record<HealthTile["id"], 0 | 1>> = {
  quorum: 0,
  nodes: 0,
  storage: 0,
  ha: 1,
  backup: 1,
  vms: 1,
};

/**
 * "지금 처리할 것"의 항목(계획 115 — 머리 배지와 목록이 같은 값을 센다): 주의·위험인 상태 타일(경보 타일은 빼고 — 경보·실패 작업
 * 줄이 말한다), 활성 경보, 지난 하루 실패 작업(같은 종류·같은 원인은 한 줄, 대상이 지워진 실패는 빼고), 남은 처음 설정, 구독 안내.
 * 미룬 줄은 뺀다. 읽는 중이면 `null`.
 */
export function useAttentionItems(
  tiles: readonly HealthTile[],
  includeSetup: boolean,
): AttentionItem[] | null {
  const { t, i18n } = useTranslation();
  const { user } = usePrincipal();
  const perms = usePermissions();
  const alerts = useAlerts();
  const tasks = useList("task");
  const nodes = useList("node");
  const vms = useList("vm");
  const lookup = useTargetLookup();
  const steps = useSetupSteps();
  const license = useLicense();
  const canSettings = perms.can("write", "settings");
  useFailureStrings((tasks.data ?? []).some((task) => task.status.failure));
  const nodeName = useMemo(() => {
    const byId = new Map(nodes.data?.map((n) => [n.id, n.name]));
    return (id: string) => byId.get(id);
  }, [nodes.data]);
  // 모든 VM을 볼 수 있을 때만 "목록에 없음 = 지워짐"이다(폴더 사용자는 걸러진 목록)
  const allVms = perms.has("system.read", { type: "object", kind: "vm" });
  const vmIds = useMemo(
    () => (allVms && vms.data ? new Set(vms.data.map((vm) => vm.id)) : undefined),
    [allVms, vms.data],
  );
  // 지금 시각: 작업 목록을 받은 때(그릴 때마다 바뀌지 않게 — 목록은 실시간으로 다시 받는다)
  const now = Math.max(tasks.dataUpdatedAt, alerts.dataUpdatedAt);

  if (!tasks.data || (!alerts.data && !alerts.isError)) {
    return null;
  }
  const items: AttentionItem[] = [];
  for (const tile of tiles) {
    if (tile.id === "alerts" || (tile.tone !== "warning" && tile.tone !== "danger")) continue;
    items.push({
      id: `health:${tile.id}:${tile.value}`,
      kind: "health",
      tone: tile.tone,
      impact: TILE_IMPACT[tile.id] ?? 1,
      title: t("home.attentionList.tile", { label: tile.label, value: tile.value }),
      reason: tile.lines.filter(Boolean).at(-1),
      action: { label: t("home.attentionList.view"), to: tile.to },
      // 지금 상태다 — 같은 급·영향이면 앞서 울린 경보보다 위
      at: now,
      snoozable: true,
    });
  }
  // 기본 안전 규칙은 조건 종류의 말로, 같은 규칙의 경보는 한 줄로(계획 120 §5)
  const ruleTitle = (alert: AlertView) =>
    isDefaultRule(alert)
      ? t(`alerts.kind.${alert.condition}`, { defaultValue: alert.rule_name })
      : alert.rule_name;
  const left = (alert: AlertView) => {
    const days = runwayDays(alert);
    return days === undefined ? [] : [t("home.attentionList.daysLeft", { count: days })];
  };
  for (const group of groupAlerts(alerts.data?.alerts ?? [])) {
    const alert = group[0]!;
    const worst = group.reduce((w, a) =>
      SEVERITIES.indexOf(a.severity) < SEVERITIES.indexOf(w.severity) ? a : w,
    );
    if (group.length > 1) {
      const shown = group.slice(0, 3).map((a) => [subjectText(a.subject), ...left(a)].join(" "));
      items.push({
        id: `alert:${alert.rule}:${group.length}`,
        kind: "alert",
        tone: severityTone(worst.severity),
        impact: group.some((a) => a.subject.kind !== "vm") ? 0 : 1,
        title: t("home.attentionList.alertGroup", { name: ruleTitle(alert), count: group.length }),
        reason: [shown.join(", "), group.length > 3 ? "…" : ""].join(""),
        action: { label: t("home.attentionList.view"), to: "/alerts" },
        at: Math.max(...group.map((a) => a.since)),
        snoozable: false,
      });
      continue;
    }
    items.push({
      id: `alert:${alert.rule}:${alert.subject.kind}:${alert.subject.id}`,
      kind: "alert",
      tone: severityTone(alert.severity),
      // 노드·풀 경보는 클러스터·데이터, VM 경보는 VM 하나
      impact: alert.subject.kind === "vm" ? 2 : 0,
      title: [ruleTitle(alert), subjectText(alert.subject), ...left(alert)].join(" · "),
      reason: `${t(`alerts.phase.${alertPhase(alert)}`)} · ${t("alerts.since", { time: formatStamp(new Date(alert.since)) })}`,
      // 화면을 모르는 대상(새 종류)이면 경보 화면으로
      action: {
        label: t("home.attentionList.view"),
        to: (alertHref(alert.subject) as string | undefined) ?? "/alerts",
      },
      at: alert.since,
      snoozable: false,
    });
  }
  const keyOf = (task: Task) => `${task.spec.op.kind}|${taskTarget(task, lookup).name}`;
  const causeOf = (task: Task) => failureTitle(task, t) ?? shortReason(task.status.error ?? "");
  // 대상이 이미 지워진 실패는 지금 할 일이 없다 — "지난 24시간"에만
  const live = tasks.data.filter(
    (task) => task.status.state !== "failed" || !targetGone(task, vmIds),
  );
  for (const bundle of bundleFailures(groupFailures(live, now, keyOf), causeOf)) {
    const task = bundle.latest;
    const name = describeTask(task, t, taskTarget(task, lookup).name, nodeName);
    const kind = t(`tasks.kind.${task.spec.op.kind}`, { defaultValue: task.spec.op.kind });
    items.push({
      id: `task:${bundle.key}:${task.id}`,
      kind: "task",
      tone: "warning",
      impact: bundle.targets > 1 ? 1 : 2,
      title:
        bundle.targets > 1
          ? t("home.attentionList.failedKind", { kind, count: bundle.count })
          : bundle.count > 1
            ? t("home.attentionList.failedTimes", { name, count: bundle.count })
            : name,
      reason: causeOf(task) || undefined,
      action: { label: t("home.attentionList.details"), to: `?task=${task.id}` },
      at: uuidTime(task.id).getTime(),
      snoozable: true,
    });
  }
  if (includeSetup && canSettings && steps && readUserPref(user, GUIDE_KEY) !== "hidden") {
    for (const step of steps) {
      if (!step.allowed || step.done) continue;
      items.push({
        id: `setup:${step.id}`,
        kind: "setup",
        tone: "todo",
        title: t(`home.setupNeed.${step.id}.what`),
        reason: t(`home.setupNeed.${step.id}.why`),
        action: { label: t(`home.setupNeed.${step.id}.action`), to: step.to },
        at: 0,
        snoozable: true,
      });
    }
  }
  const info = license.data;
  const found = info && licenseNotice(info, license.dataUpdatedAt);
  if (info && found) {
    const { notice } = found;
    items.push({
      id: `subscription:${notice}`,
      kind: "subscription",
      tone:
        notice === "expired" || notice === "over_limit" || notice === "blocked"
          ? "danger"
          : notice === "shortfall"
            ? "warning"
            : "info",
      title: t(`dashboard.subscription.${notice}`, {
        date: found.at === undefined ? "" : formatDate(new Date(found.at * 1000), i18n.language),
        used: found.used,
        limit: found.limit,
        unit: t(`dashboard.subscription.units.${info.metric ?? "node"}`),
      }),
      action: { label: t("dashboard.subscription.manage"), to: "/settings/license" },
      impact: 0,
      at: 0,
      snoozable: true,
    });
  }
  return orderItems(items.filter((item) => !(item.snoozable && isSnoozed(user, item.id, now))));
}

/**
 * "지금 처리할 것"(계획 110-2 → 115): 손볼 것을 급한 순(위험 → 경고 → 할 일 → 알림, 같은 급은 영향이 넓은 것부터) 한 목록으로.
 * 줄은 한 줄 높이 — 아이콘·제목·짧은 원인(넘치면 잘리고 `title`에 전체)·주 동작·"나중에"(7일). 처음 4줄 + "N개 더". 비었으면 녹색
 * 한 줄. 항목은 홈이 한 번 모아(`useAttentionItems`) 머리 배지와 함께 쓴다.
 */
export function Attention({
  items,
  onSnooze,
  className,
}: {
  items: AttentionItem[] | null;
  /** 미룬 뒤(배지·목록을 다시 모으게) */
  onSnooze: () => void;
  className?: string;
}) {
  const { t } = useTranslation();
  const { user } = usePrincipal();
  const taskHref = useTaskHref();
  const [all, setAll] = useState(false);
  const shown = items && (all ? items : items.slice(0, SHOWN));
  return (
    <section
      aria-labelledby={ATTENTION_ID}
      data-attention
      className={cn(
        "flex min-w-0 scroll-mt-4 flex-col gap-1.5 rounded-xl border bg-card px-4 py-3 shadow-xs",
        className,
      )}
    >
      <div className="flex items-center gap-2">
        <h2 id={ATTENTION_ID} tabIndex={-1} className="text-sm font-semibold outline-none">
          {t("home.attentionList.title")}
        </h2>
        {items && items.length > 0 && (
          <span className="rounded-full bg-muted px-1.5 text-xs font-medium tabular-nums">
            {items.length}
          </span>
        )}
      </div>
      {items === null ? (
        <p className="text-sm text-muted-foreground">{t("common.loading")}</p>
      ) : items.length === 0 ? (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <CheckCircle2 aria-hidden className="size-4 text-success-fg" />
          {t("home.attentionList.allClear")}
        </p>
      ) : (
        <ul className="flex flex-col divide-y">
          {shown!.map((item) => {
            const Icon = TONE_ICON[item.tone];
            const to = item.action?.to.startsWith("?task=")
              ? taskHref(item.action.to.slice("?task=".length))
              : item.action?.to;
            const full = item.reason ? `${item.title} · ${item.reason}` : item.title;
            return (
              <li
                key={item.id}
                data-attention-kind={item.kind}
                data-tone={item.tone}
                className="flex min-h-9 items-center gap-2 py-1 text-sm"
              >
                <Icon aria-hidden className={cn("size-4 shrink-0", TONE_TEXT[item.tone])} />
                <p title={full} className="min-w-0 flex-1 truncate">
                  <span className="font-medium">{item.title}</span>
                  {item.reason && (
                    <span className="text-muted-foreground">
                      {" · "}
                      {item.reason}
                    </span>
                  )}
                </p>
                <span className="flex shrink-0 items-center gap-0.5">
                  {item.action && to && (
                    <Button asChild variant="outline" size="xs">
                      <Link to={to}>{item.action.label}</Link>
                    </Button>
                  )}
                  {item.snoozable && (
                    <Button
                      variant="ghost"
                      size="xs"
                      className="text-muted-foreground"
                      aria-label={t("home.attentionList.laterOf", { name: item.title })}
                      onClick={() => {
                        snooze(user, item.id, Date.now());
                        onSnooze();
                      }}
                    >
                      {t("home.setupLater")}
                    </Button>
                  )}
                </span>
              </li>
            );
          })}
        </ul>
      )}
      {items && items.length > SHOWN && (
        <Button
          variant="link"
          size="xs"
          className="self-start px-0"
          aria-expanded={all}
          onClick={() => setAll(!all)}
        >
          {all
            ? t("home.attentionList.fewer")
            : t("home.attentionList.more", { count: items.length - SHOWN })}
        </Button>
      )}
    </section>
  );
}
