import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { BellPlus, BellRing, Plus } from "lucide-react";
import { lazy, Suspense, useEffect, useRef, useState, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { SeverityBadge } from "@/alerts/AlertList";
import {
  useAlertRules,
  useNotificationTargets,
  type AlertCondition,
  type AlertRule,
} from "@/alerts/alerts";
import { isTree, type RulePrefill } from "@/alerts/RuleForm";
import { conditionGroup, isDefaultRule, RULE_GROUPS } from "@/alerts/rules";
import { SEVERITIES } from "@/alerts/severity";
import { ApiError, call, useApi } from "@/api/client";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { FormDialog } from "@/components/FormDialog";
import { RowActions, useOpener } from "@/components/RowActions";
import { RowSwitch } from "@/components/RowSwitch";
import { ChipSlot, StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { errorMessage } from "@/i18n/errors";
import { undoToast } from "@/lib/undo";
import { hwConditionText, kindName, metricName } from "@/rules/describe";
import { printRule } from "@/rules/expr";
import { useFlowStrings } from "@/flows/strings";
import { loadRuleStrings } from "@/rules/strings";
import type { Leaf, LeafKind } from "@/rules/tree";
import { stateHint } from "@/stateHints/stateHint";

/** 조건을 한 줄로: "노드 CPU > 90", "풀 사용률 > 85 %", "Task 실패(vm-start)" */
export function conditionText(t: TFunction, c: AlertCondition): string {
  switch (c.kind) {
    case "node_metric":
    case "vm_metric":
      return t(`alerts.condition.${c.kind}`, {
        metric: metricName(t, c.metric),
        op: c.op === "gt" ? ">" : "<",
        value: c.value,
      });
    case "pool_usage":
      return t("alerts.condition.pool_usage", { percent: c.percent });
    case "task_failed":
      return c.ops?.length
        ? t("alerts.condition.task_failed_ops", { ops: c.ops.join(", ") })
        : t("alerts.condition.task_failed");
    case "node_link_down": {
      const text = t(
        c.role === "any"
          ? "alerts.condition.node_link_down_any"
          : "alerts.condition.node_link_down",
      );
      const slow = c.speed_drop ? ` · ${t("rules.speedDrop")}` : "";
      return (c.ports ? `${text} (${c.ports})` : text) + slow;
    }
    case "dr_rpo_exceeded":
    case "dr_run_failed":
    case "dr_source_returned":
    case "dr_replica_failed": {
      const text = t(`alerts.condition.${c.kind}`);
      return c.plans?.length ? `${text} (${c.plans.join(", ")})` : text;
    }
    case "ha_capacity_insufficient":
      return t(
        c.level === "degraded"
          ? "alerts.condition.ha_capacity_degraded"
          : "alerts.condition.ha_capacity_insufficient",
      );
    case "overcommit_exceeded":
      return t(
        !c.resource || c.resource === "any"
          ? "alerts.condition.overcommit_exceeded"
          : `alerts.condition.overcommit_exceeded_${c.resource}`,
      );
    case "flow_denied":
      // 문구는 늦게 받는 묶음(`flows.alert` — 규칙 표가 그 조건이 있으면 받는다)
      return t("flows.alert.condition", {
        verdict: t(`flows.verdict.${c.verdict ?? "deny"}`),
        min: c.min,
        secs: c.within_secs,
        defaultValue: "flow_denied",
      });
    case "capacity_runway": {
      const text = t("alerts.condition.capacity_runway", { days: c.days ?? 30 });
      return c.resources?.length
        ? `${text} (${c.resources.map((r) => t(`alerts.rules.resources.${r}`)).join(", ")})`
        : text;
    }
    default:
      // 하드웨어 조건(계획 82-6)은 빌더 문구로
      return (
        hwConditionText(t, c as Leaf) ??
        t(`alerts.condition.${c.kind}`, { defaultValue: kindName(t, c.kind as LeafKind) })
      );
  }
}

/** 서버 규칙 검사의 "없는 알림 받을 곳" 400(`notification target "x" not found`)이면 그 이름 */
export function missingTarget(err: unknown): string | null {
  if (!(err instanceof ApiError) || err.status !== 400) {
    return null;
  }
  return /notification target "([^"]+)" not found/.exec(err.message)?.[1] ?? null;
}

/** 규칙 작성기(만들기 개편 CX-7) — 처음 열 때 조각과 문구를 받는다 */
const RuleComposer = lazy(() => import("@/alerts/create/load").then((m) => m.ruleComposer()));

/** 규칙 표가 주소에 두는 거름 키(탭을 바꾸면 `AlertsPage`가 `q`·`sort`와 함께 지운다) */
export const RULE_FILTER_KEYS = ["enabled", "severity"] as const;

/** 경보 규칙 표. 누구나 읽고 admin만 바꾼다. 규칙은 watch로 받지 않으므로 바꾼 뒤 다시 읽는다. */
export function AlertRulesTab({
  header,
  prefill,
  onPrefillDone,
}: {
  /** 화면 머리(이 탭의 동작 단추를 오른쪽에 둔다) */
  header(actions: React.ReactNode): React.ReactNode;
  /** 이것으로 새 규칙 대화상자를 바로 연다(`/alerts/rules/-new`) */
  prefill?: RulePrefill;
  /** 미리 채운 대화상자를 닫음 */
  onPrefillDone?(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.can("write", "alert-rule");
  const queryClient = useQueryClient();
  const rules = useAlertRules();
  const [dialog, setDialog] = useState<{
    rule: AlertRule | null;
    prefill?: RulePrefill;
    seed?: AlertRule;
  } | null>(null);
  // 조건 문장(하드웨어 조건 이름·템플릿)은 빌더 문구에 있다 — 규칙 탭을 열 때 받는다.
  const [, setStrings] = useState(false);
  useEffect(() => {
    void loadRuleStrings().then(() => setStrings(true));
  }, []);
  // 막힌 연결 조건(계획 89-8)의 문구는 흐름 묶음에 있다 — 그 조건의 규칙이 있을 때만 받는다
  useFlowStrings((rules.data ?? []).some((r) => r.spec.condition.kind === "flow_denied"));
  const prefilled = useRef(false);
  useEffect(() => {
    if (prefill && admin && rules.isSuccess && !prefilled.current) {
      prefilled.current = true;
      // `&from=<id 또는 이름>`이면 비슷하게 만들기
      const from = prefill.from;
      const seed = from ? rules.data.find((r) => r.id === from || r.name === from) : undefined;
      setDialog({ rule: null, prefill: seed ? undefined : prefill, seed });
    }
  }, [prefill, admin, rules.isSuccess, rules.data]);
  const [deleting, setDeleting] = useState<AlertRule | null>(null);
  // 켬/끔을 보내는 중인 규칙들(줄마다 따로 — 둘을 잇따라 바꿔도 앞의 것이 끝났다고 뒤의 것이 풀리지 않게)
  const [switching, setSwitching] = useState<ReadonlySet<string>>(() => new Set());
  const busy = (id: string, on: boolean) =>
    setSwitching((prev) => {
      const next = new Set(prev);
      if (on) {
        next.add(id);
      } else {
        next.delete(id);
      }
      return next;
    });
  const [deleteOpen, setDeleteOpen] = useState(false);
  const opener = useOpener();
  const changed = () => queryClient.invalidateQueries({ queryKey: ["alert-rules"] });
  const list = rules.data ?? [];
  const defaults = list.filter(isDefaultRule);
  const [attachOpen, setAttachOpen] = useState(false);
  // 탭(`?tab=rules`)은 그대로 두고 찾기·정렬만 주소에 더한다.
  const state = useTableState("alert-rules", RULE_FILTER_KEYS);
  const conditionOfRule = (rule: AlertRule) =>
    isTree(rule.spec.condition)
      ? (rule.status.expression ?? printRule(rule.spec.condition, rule.spec.for_secs))
      : conditionText(t, rule.spec.condition);
  const create = (
    <Button
      disabled={!rules.isSuccess}
      onClick={(e) => {
        opener.from(e.currentTarget, () => setDialog({ rule: null }));
      }}
    >
      <Plus />
      {t("alerts.rules.create")}
    </Button>
  );
  // 켬/끔(계획 85-7 — 연필 → 대화상자 → 저장 대신 줄의 스위치). 규칙은 통째로 바꾸므로(PUT, 읽은 revision으로) 스펙은 그대로
  // 두고 `enabled`만 바꾼다. 되돌리기는 서버가 돌려준 새 revision으로 한 번 더.
  async function setEnabled(rule: AlertRule, enabled: boolean, undo = false) {
    busy(rule.id, true);
    try {
      const saved = await call(
        api.PUT("/alert-rules/{key}", {
          params: { path: { key: rule.id }, header: { "If-Match": rule.revision } },
          body: { labels: rule.labels, spec: { ...rule.spec, enabled } },
        }),
      );
      await changed();
      if (undo) {
        toast.success(t("common.undone"));
      } else {
        undoToast(
          t,
          t(enabled ? "alerts.rules.switchedOn" : "alerts.rules.switchedOff", {
            name: ruleTitle(rule),
          }),
          () => setEnabled(saved as AlertRule, !enabled, true),
        );
      }
    } catch (err) {
      // 규칙 목록은 watch가 아니다 — 실패하면 늘 다시 읽는다(옛 revision으로 다음 켜기·끄기가 또 실패하지 않게)
      await changed();
      toast.error(switchError(err), switchErrorAction(err, rule));
    } finally {
      busy(rule.id, false);
    }
  }
  // 스위치 실패의 쉬운 말: 다른 곳에서 먼저 바뀜(412·409), 없는 알림 받을 곳(서버 검사 — 400), 올리는 중(409 cluster_upgrading)
  function switchError(err: unknown): string {
    if (err instanceof ApiError) {
      if (
        err.code === "revision_mismatch" ||
        (err.status === 409 && err.code !== "cluster_upgrading")
      ) {
        return t("alerts.rules.switchStale");
      }
      const target = missingTarget(err);
      if (target !== null) {
        return t("alerts.rules.switchMissingTarget", { target });
      }
    }
    return errorMessage(t, err);
  }
  // 없는 알림 받을 곳이면 그 규칙을 고칠 서랍을 여는 단추
  function switchErrorAction(err: unknown, rule: AlertRule) {
    if (missingTarget(err) === null) {
      return undefined;
    }
    return {
      action: {
        label: t("alerts.rules.edit"),
        onClick: () => setDialog({ rule: list.find((r) => r.id === rule.id) ?? rule }),
      },
    };
  }
  // 줄의 이름: 조건의 사람 말("노드 CPU > 90"), 조건 트리는 규칙 이름(식은 아래 작은 글자)
  const ruleTitle = (rule: AlertRule) =>
    isTree(rule.spec.condition) ? rule.name : conditionText(t, rule.spec.condition);
  const stateLabels = [t("alerts.rules.on"), t("alerts.rules.off")];
  const columns: Column<AlertRule>[] = [
    {
      id: "rule",
      header: t("alerts.rules.rule"),
      value: (rule) => ruleTitle(rule),
      className: "min-w-56 whitespace-normal",
      cell: (rule) => {
        const tree = isTree(rule.spec.condition);
        return (
          <span className="flex min-w-0 flex-col gap-0.5">
            <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">
              <span className="font-medium [overflow-wrap:anywhere]">{ruleTitle(rule)}</span>
              {isDefaultRule(rule) && (
                <StatusChip tone="neutral">{t("alerts.rules.default")}</StatusChip>
              )}
            </span>
            <span className="text-xs text-muted-foreground [overflow-wrap:anywhere]">
              {tree ? (
                // 조건 트리는 CLI와 같은 식 한 줄(서버 `status.expression`, 옛 서버면 웹 출력기)
                <span className="font-mono">{conditionOfRule(rule)}</span>
              ) : (
                <>
                  <span className="font-mono">{rule.name}</span>
                  {rule.spec.for_secs > 0 &&
                    ` · ${t("alerts.rules.forText", { secs: rule.spec.for_secs })}`}
                </>
              )}
              {(rule.status.evaluator === "node" || rule.status.evaluator === "leader") &&
                ` · ${t(`alerts.rules.evaluator.${rule.status.evaluator}`)}`}
            </span>
          </span>
        );
      },
    },
    {
      id: "state",
      header: t("common.state"),
      value: (rule) => (rule.spec.enabled ? 0 : 1),
      cell: (rule) =>
        admin ? (
          <RowSwitch
            checked={rule.spec.enabled}
            label={t("alerts.rules.switchNamed", { name: ruleTitle(rule) })}
            on={t("alerts.rules.on")}
            off={t("alerts.rules.off")}
            busy={switching.has(rule.id)}
            onChange={(next) => void setEnabled(rule, next)}
          />
        ) : (
          <ChipSlot labels={stateLabels}>
            <StatusChip
              tone={rule.spec.enabled ? "success" : "neutral"}
              hint={!rule.spec.enabled && stateHint("alerts.ruleOff")}
            >
              {t(rule.spec.enabled ? "alerts.rules.on" : "alerts.rules.off")}
            </StatusChip>
          </ChipSlot>
        ),
    },
    {
      id: "severity",
      header: t("alerts.rules.severity"),
      value: (rule) => SEVERITIES.indexOf(rule.spec.severity),
      cell: (rule) => <SeverityBadge severity={rule.spec.severity} />,
    },
    {
      id: "targets",
      header: t("alerts.rules.targets"),
      priority: 2,
      className: "whitespace-normal",
      cell: (rule) =>
        rule.spec.targets.length > 0 ? (
          rule.spec.targets.join(", ")
        ) : (
          // 대상 없는 규칙은 화면에만 울린다(계획 79).
          <span className="text-muted-foreground">{t("alerts.rules.screenOnly")}</span>
        ),
    },
    ...(admin
      ? [
          {
            id: "actions",
            header: t("vms.actions"),
            actions: true,
            cell: (rule: AlertRule) => (
              <RowActions
                name={rule.name}
                primary={{
                  id: "edit",
                  label: t("alerts.rules.edit"),
                  onSelect: (el) => {
                    opener.from(el, () => setDialog({ rule }));
                  },
                }}
                similar={(el) => opener.from(el, () => setDialog({ rule: null, seed: rule }))}
                items={[
                  {
                    id: "delete",
                    label: t("common.delete"),
                    destructive: true,
                    onSelect: (el) => {
                      opener.from(el, () => {
                        setDeleting(rule);
                        setDeleteOpen(true);
                      });
                    },
                  },
                ]}
              />
            ),
          } satisfies Column<AlertRule>,
        ]
      : []),
  ];

  return (
    <>
      {header(
        admin && (
          <div className="flex flex-wrap items-center gap-2">
            <Link
              to="/settings/notifications"
              className="text-sm underline-offset-4 hover:underline"
            >
              {t("nav.notificationTargets")}
            </Link>
            {defaults.length > 0 && (
              <Button
                variant="outline"
                onClick={(e) => {
                  opener.from(e.currentTarget, () => setAttachOpen(true));
                }}
              >
                <BellPlus />
                {t("alerts.rules.attach")}
              </Button>
            )}
            {create}
          </div>
        ),
      )}
      <DataTable
        id="alert-rules"
        rows={list}
        columns={columns}
        rowId={(rule) => rule.id}
        rowName={(rule) => rule.name}
        query={rules}
        state={state}
        search={(rule) => [rule.name, conditionOfRule(rule), rule.spec.targets.join(" ")].join(" ")}
        searchLabel={t("alerts.rules.search")}
        filters={[
          {
            id: "enabled",
            label: t("common.state"),
            options: [
              { value: "on", label: t("alerts.rules.on") },
              { value: "off", label: t("alerts.rules.off") },
            ],
            test: (rule, value) => rule.spec.enabled === (value === "on"),
          },
          {
            id: "severity",
            label: t("alerts.rules.severity"),
            options: SEVERITIES.map((s) => ({ value: s, label: t(`alerts.severity.${s}`) })),
            test: (rule, value) => rule.spec.severity === value,
          },
        ]}
        chips
        // 무엇을 지켜보는가로 묶는다(노드·VM·스토리지·백업 …) — 묶음 머리를 눌러 접는다
        rowGroups={{
          of: (rule) => conditionGroup(rule.spec.condition),
          order: RULE_GROUPS,
          label: (key, rows) =>
            t("alerts.rules.groupLabel", {
              group: t(`alerts.rules.group.${key}`),
              total: rows.length,
              on: rows.filter((r) => r.spec.enabled).length,
            }),
          // 처음에는 켜진 규칙이 있는 묶음만 편다(20줄이 한 화면을 넘지 않게 — 묶음 머리가 수를 말한다)
          collapsed: (_key, rows) => rows.length > 0 && rows.every((r) => !r.spec.enabled),
        }}
        empty={t("alerts.rules.empty")}
        emptyState={
          <EmptyState
            icon={BellRing}
            title={t("alerts.rules.empty")}
            description={t("help.alertRules.empty")}
            help="alerts.page"
          />
        }
        label={t("alerts.tab.rules")}
      />
      {dialog && (
        <Suspense fallback={null}>
          <RuleComposer
            rule={dialog.rule}
            prefill={dialog.prefill}
            seed={dialog.seed}
            taken={list.map((r) => r.name)}
            onClose={() => {
              setDialog(null);
              if (dialog.prefill || prefill) {
                onPrefillDone?.();
              }
              // 작성기 서랍은 연 단추를 모른다 — 단추가 아직 있으면 그리로
              opener.back();
            }}
            onDone={changed}
          />
        </Suspense>
      )}
      {attachOpen && (
        <AttachDefaultsDialog
          count={defaults.length}
          returnFocus={opener.ref}
          onClose={() => setAttachOpen(false)}
          onDone={changed}
        />
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener.ref}
        title={t("alerts.rules.deleteTitle", { name: deleting?.name })}
        description={t("alerts.rules.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const rule = deleting!;
          await call(
            api.DELETE("/alert-rules/{key}", {
              params: { path: { key: rule.id }, header: { "If-Match": rule.revision } },
            }),
          );
          toast.success(t("alerts.rules.deleted", { name: rule.name }));
          await changed();
        }}
      />
    </>
  );
}

/**
 * "기본 규칙에 알림 대상 붙이기"(계획 79): 고른 대상을 기본 안전 규칙(라벨 `orbivisor.io/default`) 모두에 더한다
 * (`POST /alert-rules/attach-defaults` — 이미 있는 대상은 서버가 건너뛴다).
 */
export function AttachDefaultsDialog({
  count,
  returnFocus,
  onClose,
  onDone,
}: {
  count: number;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
  onDone(): Promise<void>;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const targets = useNotificationTargets();
  const [chosen, setChosen] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const names = (targets.data ?? []).map((x) => x.name);

  async function submit() {
    if (chosen.length === 0) {
      setError(t("alerts.rules.attachTargets"));
      return false;
    }
    setError(null);
    const out = await call(api.POST("/alert-rules/attach-defaults", { body: { targets: chosen } }));
    toast.success(t("alerts.rules.attached", { count: out.updated.length }));
    await onDone();
  }

  return (
    <FormDialog
      title={t("alerts.rules.attach")}
      description={t("alerts.rules.attachDescription", { count })}
      submitLabel={t("alerts.rules.attachSubmit")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1 text-sm font-medium">{t("alerts.rules.targets")}</legend>
        {names.length === 0 && (
          <p className="text-sm text-muted-foreground">
            {targets.isPending ? t("common.loading") : t("alerts.rules.noTargets")}
          </p>
        )}
        {names.map((name) => (
          <div key={name} className="flex items-center gap-2">
            <Checkbox
              id={`attach-target-${name}`}
              checked={chosen.includes(name)}
              onCheckedChange={(on) =>
                setChosen(on === true ? [...chosen, name] : chosen.filter((n) => n !== name))
              }
            />
            <Label htmlFor={`attach-target-${name}`}>{name}</Label>
          </div>
        ))}
        {error && <p className="text-xs text-destructive">{error}</p>}
      </fieldset>
    </FormDialog>
  );
}
