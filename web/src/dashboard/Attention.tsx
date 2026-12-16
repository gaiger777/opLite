import { cn } from "cn";
import { AlertTriangle, CheckCircle2, CircleAlert, Info, ListTodo } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList, useSubscription } from "@/api/live";
import type { Task } from "@/api/types";
import { usePrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { alertPhase, subjectText, useAlerts } from "@/alerts/alerts";
import { severityTone } from "@/alerts/severity";
import { Button } from "@/components/ui/button";
import {
  type AttentionItem,
  type AttentionTone,
  groupFailures,
  isSnoozed,
  orderItems,
  snooze,
} from "@/dashboard/attentionItems";
import { formatDate, formatStamp, uuidTime } from "@/lib/format";
import { readUserPref } from "@/lib/prefs";
import { GUIDE_KEY, useSetupSteps } from "@/settings/SetupGuide";
import { subscriptionNotice } from "@/settings/SubscriptionBanner";
import { failureTitle } from "@/tasks/failures/failure";
import { useFailureStrings } from "@/tasks/failures/strings";
import { useTaskHref } from "@/tasks/taskLink";
import { useTargetLookup } from "@/tasks/TaskTable";
import { alertHref, taskTarget } from "@/tasks/target";
import { describeTask } from "@/tasks/tasks";

/** 처음에 보이는 줄 수(나머지는 "n개 더") */
const SHOWN = 5;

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

/** 모을 것: 활성 경보, 지난 하루 실패 작업(같은 일은 한 줄), 남은 처음 설정, 구독 안내. */
function useAttentionItems(includeSetup: boolean): AttentionItem[] | null {
  const { t, i18n } = useTranslation();
  const { user } = usePrincipal();
  const perms = usePermissions();
  const alerts = useAlerts();
  const tasks = useList("task");
  const nodes = useList("node");
  const lookup = useTargetLookup();
  const steps = useSetupSteps();
  const subscription = useSubscription();
  const canSettings = perms.can("write", "settings");
  useFailureStrings((tasks.data ?? []).some((task) => task.status.failure));
  const nodeName = useMemo(() => {
    const byId = new Map(nodes.data?.map((n) => [n.id, n.name]));
    return (id: string) => byId.get(id);
  }, [nodes.data]);
  // 지금 시각: 작업 목록을 받은 때(그릴 때마다 바뀌지 않게 — 목록은 실시간으로 다시 받는다)
  const now = Math.max(tasks.dataUpdatedAt, alerts.dataUpdatedAt);

  if (!tasks.data || (!alerts.data && !alerts.isError)) {
    return null;
  }
  const items: AttentionItem[] = [];
  for (const alert of alerts.data?.alerts ?? []) {
    const tone = severityTone(alert.severity);
    items.push({
      id: `alert:${alert.rule}:${alert.subject.kind}:${alert.subject.id}`,
      kind: "alert",
      tone,
      title: `${alert.rule_name} · ${subjectText(alert.subject)}`,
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
  for (const group of groupFailures(tasks.data, now, keyOf)) {
    const task = group.latest;
    const name = describeTask(task, t, taskTarget(task, lookup).name, nodeName);
    items.push({
      id: `task:${group.key}:${task.id}`,
      kind: "task",
      tone: "warning",
      title:
        group.count > 1 ? t("home.attentionList.failedTimes", { name, count: group.count }) : name,
      reason: failureTitle(task, t) ?? task.status.error ?? undefined,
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
  const info = subscription.data;
  const notice = info && subscriptionNotice(info, subscription.dataUpdatedAt);
  if (info && notice) {
    items.push({
      id: `subscription:${notice}`,
      kind: "subscription",
      tone: notice === "expired" || notice === "over_limit" ? "danger" : "info",
      title: t(`dashboard.subscription.${notice}`, {
        date:
          info.expires_at === undefined
            ? ""
            : formatDate(new Date(info.expires_at * 1000), i18n.language),
        used: info.used_nodes,
        limit: info.nodes,
      }),
      action: { label: t("dashboard.subscription.manage"), to: "/settings/subscription" },
      at: 0,
      snoozable: true,
    });
  }
  return orderItems(items.filter((item) => !(item.snoozable && isSnoozed(user, item.id, now))));
}

/**
 * 홈 맨 위 "지금 볼 것"(계획 110-2, 설계 D1): 손볼 것을 급한 순(위험 → 경고 → 할 일 → 알림) 한 목록으로. 줄마다 한 문장·까닭
 * (두 줄까지)·주 동작 하나·"나중에"(7일). 비었으면 녹색 한 줄. 예전의 구독 띠·남은 설정 줄·흩어진 실패 작업을 대신한다.
 * `includeSetup`이 거짓이면(새 클러스터 — 첫 걸음 카드가 설정을 말한다) 남은 설정은 넣지 않는다.
 */
export function Attention({ includeSetup = true }: { includeSetup?: boolean }) {
  const { t } = useTranslation();
  const { user } = usePrincipal();
  const titleId = useId();
  const items = useAttentionItems(includeSetup);
  const taskHref = useTaskHref();
  const [all, setAll] = useState(false);
  // 미룬 줄을 곧바로 빼려고 다시 그린다
  const [, setTick] = useState(0);
  if (items === null) {
    return null;
  }
  const shown = all ? items : items.slice(0, SHOWN);
  return (
    <section
      aria-labelledby={titleId}
      data-attention
      className="flex flex-col gap-2 rounded-xl border bg-card px-4 py-3 shadow-xs"
    >
      <div className="flex items-center gap-2">
        <h2 id={titleId} className="text-sm font-semibold">
          {t("home.attentionList.title")}
        </h2>
        {items.length > 0 && (
          <span className="rounded-full bg-muted px-1.5 text-xs font-medium tabular-nums">
            {items.length}
          </span>
        )}
      </div>
      {items.length === 0 ? (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <CheckCircle2 aria-hidden className="size-4 text-success-fg" />
          {t("home.attentionList.allClear")}
        </p>
      ) : (
        <ul className="flex flex-col divide-y">
          {shown.map((item) => {
            const Icon = TONE_ICON[item.tone];
            const to = item.action?.to.startsWith("?task=")
              ? taskHref(item.action.to.slice("?task=".length))
              : item.action?.to;
            return (
              <li
                key={item.id}
                data-attention-kind={item.kind}
                data-tone={item.tone}
                className="flex flex-wrap items-center gap-x-3 gap-y-1 py-2 text-sm first:pt-1 last:pb-0"
              >
                <Icon aria-hidden className={cn("size-4 shrink-0", TONE_TEXT[item.tone])} />
                <p className="min-w-0 flex-1 basis-64">
                  <span className="font-medium">{item.title}</span>
                  {item.reason && (
                    <span
                      title={item.reason}
                      className="line-clamp-2 text-xs break-words text-muted-foreground"
                    >
                      {item.reason}
                    </span>
                  )}
                </p>
                <span className="flex items-center gap-1">
                  {item.action && to && (
                    <Button asChild variant="outline" size="sm">
                      <Link to={to}>{item.action.label}</Link>
                    </Button>
                  )}
                  {item.snoozable && (
                    <Button
                      variant="ghost"
                      size="sm"
                      className="text-muted-foreground"
                      aria-label={t("home.attentionList.laterOf", { name: item.title })}
                      onClick={() => {
                        snooze(user, item.id, Date.now());
                        setTick((n) => n + 1);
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
      {items.length > SHOWN && (
        <Button
          variant="link"
          size="sm"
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
