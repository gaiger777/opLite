import { useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { BellPlus, BellRing, Plus } from "lucide-react";
import { lazy, Suspense, useEffect, useMemo, useRef, useState, type RefObject } from "react";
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
import {
  aboutVms,
  checkRuleForm,
  conditionFields,
  conditionOf,
  CONDITION_KINDS,
  DEFAULT_REPEAT_SECS,
  emptyRuleForm,
  filtersOf,
  integer,
  HA_ALERT_LEVELS,
  OVERCOMMIT_RESOURCES,
  isBackupStore,
  isCapacity,
  isDefaultRule,
  isDr,
  isEvent,
  isSdn,
  LINK_ROLES,
  NODE_METRICS,
  ruleFormOf,
  ruleSpecOf,
  RUNWAY_RESOURCES,
  SUGGESTED_SEVERITY,
  takesNodes,
  VM_METRICS,
  type RuleForm,
} from "@/alerts/rules";
import { SEVERITIES } from "@/alerts/severity";
import { ApiError, api, call } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { InfoButton } from "@/components/InfoButton";
import { RowActions, useOpener } from "@/components/RowActions";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { hwConditionText, kindName, metricName } from "@/rules/describe";
import { ExprError, parseRule, printRule } from "@/rules/expr";
import { loadRuleStrings } from "@/rules/strings";
import { TemplateMenu, templateTree, useHardwareReady } from "@/rules/TemplateMenu";
import {
  type Block,
  blocksInMessage,
  builderOf,
  type BuilderState,
  defaultLeaf,
  fromTerm,
  groupBlock,
  HW_KINDS,
  idsIn,
  isEventKind,
  isGroup,
  type Leaf,
  type LeafKind,
  leafBlock,
  leafOfKind,
  MAX_FOR_SECS,
  needsBuilder,
  shapeProblems,
  soleLeaf,
  toCondition,
  update,
} from "@/rules/tree";

/** 조건 빌더(계획 82-3): "조건 더하기"를 누르거나 묶음 규칙을 열 때만 받는다(문구도 함께). */
const RuleBuilder = lazy(() =>
  Promise.all([
    import("@/rules/RuleTree"),
    import("@/rules/strings").then((s) => s.loadRuleStrings()),
  ]).then(([m]) => ({ default: m.RuleBuilder })),
);

/** 조건 트리(계획 82 — 그리고·또는·아님)인지 */
function isTree(c: AlertCondition): boolean {
  return c.kind === "all" || c.kind === "any" || c.kind === "not";
}

/** 트리에 넣지 못하는 조건: 리더가 한 번 보내는 이벤트(서버 400) */
const LEADER_EVENTS: readonly AlertCondition["kind"][] = [
  "backup_job_failed",
  "sdn_gateway_failover",
  "dr_run_failed",
  "ha_check_observed",
];

/** 받은 트리를 빌더의 맨 위 묶음으로(맨 위가 묶음이 아니면 감싼다 — 검사가 알린다) */
function rootOf(c: AlertCondition): Block {
  const root = fromTerm(c);
  return isGroup(root.cond) && !root.not ? root : groupBlock("all", [root]);
}

/** 미리 채운 새 규칙(계획 82-6 — `/alerts/rules/-new?when=<식>&nodes=<노드,…>&name=<이름>`, 하드웨어 탭이 쓴다) */
export interface RulePrefill {
  when?: string;
  nodes?: string;
  name?: string;
}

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
    case "dr_source_returned": {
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

/** 규칙 표가 주소에 두는 거름 키(탭을 바꾸면 `AlertsPage`가 `q`·`sort`와 함께 지운다) */
export const RULE_FILTER_KEYS = ["enabled", "severity"] as const;
const FIT = { rowHeight: 58, chrome: 420 };

/** 경보 규칙 표. 누구나 읽고 admin만 바꾼다. 규칙은 watch로 받지 않으므로 바꾼 뒤 다시 읽는다. */
export function AlertRulesTab({
  prefill,
  onPrefillDone,
}: {
  /** 이것으로 새 규칙 대화상자를 바로 연다(`/alerts/rules/-new`) */
  prefill?: RulePrefill;
  /** 미리 채운 대화상자를 닫음 */
  onPrefillDone?(): void;
} = {}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.can("write", "alert-rule");
  const queryClient = useQueryClient();
  const rules = useAlertRules();
  const [dialog, setDialog] = useState<{ rule: AlertRule | null; prefill?: RulePrefill } | null>(
    null,
  );
  // 조건 문장(하드웨어 조건 이름·템플릿)은 빌더 문구에 있다 — 규칙 탭을 열 때 받는다.
  const [, setStrings] = useState(false);
  useEffect(() => {
    void loadRuleStrings().then(() => setStrings(true));
  }, []);
  const prefilled = useRef(false);
  useEffect(() => {
    if (prefill && admin && rules.isSuccess && !prefilled.current) {
      prefilled.current = true;
      setDialog({ rule: null, prefill });
    }
  }, [prefill, admin, rules.isSuccess]);
  const [deleting, setDeleting] = useState<AlertRule | null>(null);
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
  const columns: Column<AlertRule>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (rule) => rule.name,
      className: "font-medium",
      cell: (rule) => (
        <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-1">
          <span className="[overflow-wrap:anywhere] whitespace-normal">{rule.name}</span>
          {isDefaultRule(rule) && (
            <StatusChip tone="neutral">{t("alerts.rules.default")}</StatusChip>
          )}
        </span>
      ),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (rule) => (rule.spec.enabled ? 0 : 1),
      cell: (rule) => (
        <StatusChip tone={rule.spec.enabled ? "success" : "neutral"}>
          {t(rule.spec.enabled ? "alerts.rules.on" : "alerts.rules.off")}
        </StatusChip>
      ),
    },
    {
      id: "condition",
      header: t("alerts.rules.condition"),
      // 이름이 영문 id라 조건이 뜻을 말한다 — 휴대폰 카드에도 늘 보인다
      className: "max-w-md min-w-48 whitespace-normal",
      cell: (rule) => (
        <>
          {isTree(rule.spec.condition) ? (
            // 조건 트리는 CLI와 같은 식 한 줄(서버 `status.expression`, 옛 서버면 웹 출력기)
            <span className="font-mono text-xs [overflow-wrap:anywhere]">
              {conditionOfRule(rule)}
            </span>
          ) : (
            conditionOfRule(rule)
          )}
          {!isTree(rule.spec.condition) && rule.spec.for_secs > 0 && (
            <span className="block text-xs text-muted-foreground">
              {t("alerts.rules.forText", { secs: rule.spec.for_secs })}
            </span>
          )}
          {(rule.status.evaluator === "node" || rule.status.evaluator === "leader") && (
            <StatusChip tone="neutral" className="mt-1">
              {t(`alerts.rules.evaluator.${rule.status.evaluator}`)}
            </StatusChip>
          )}
        </>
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
    <div className="flex flex-col gap-2">
      {admin && (
        <div className="flex flex-wrap items-center justify-end gap-2">
          <Link to="/settings/notifications" className="text-sm underline-offset-4 hover:underline">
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
          {/* 규칙이 없으면 빈 상태 판의 단추만(파란 단추는 화면에 하나), 읽는 동안은 막아 둔 채 자리를 지킨다 */}
          {!(rules.isSuccess && list.length === 0) && create}
        </div>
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
        pageSize="fit"
        // 조건 칸이 두세 줄이고(기본 규칙) 표 위에 탭·동작 줄이 더 있다
        fit={FIT}
        empty={t("alerts.rules.empty")}
        emptyState={
          <EmptyState
            icon={BellRing}
            title={t("alerts.rules.empty")}
            description={t("help.alertRules.empty")}
            help="alerts.page"
            action={admin && create}
          />
        }
        label={t("alerts.tab.rules")}
      />
      {dialog && (
        <RuleDialog
          rule={dialog.rule}
          prefill={dialog.prefill}
          taken={list.map((r) => r.name)}
          returnFocus={opener.ref}
          onClose={() => {
            setDialog(null);
            if (dialog.prefill) {
              onPrefillDone?.();
            }
          }}
          onDone={changed}
        />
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
    </div>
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

/** 규칙 만들기(`rule`이 null)와 고치기. 열 때만 그린다. */
/** 받은 조건이 간단 폼으로 고칠 수 없는지(조건 트리, 하드웨어 조건 — 계획 82-6) */
function wantsBuilder(c: AlertCondition): boolean {
  return isTree(c) || needsBuilder(c as Leaf);
}

/** 대화상자를 열 때의 폼·빌더(고치기, 새로 만들기, 미리 채운 새로 만들기 — 식을 못 읽으면 빈 편집기와 그 오류) */
function initialState(
  rule: AlertRule | null,
  prefill: RulePrefill | undefined,
): { form: RuleForm; builder: BuilderState | null; error: string | null } {
  if (rule) {
    const c = rule.spec.condition;
    return wantsBuilder(c)
      ? {
          form: { ...ruleFormOf(rule), kind: isTree(c) ? c.kind : "all" },
          builder: builderOf(rootOf(c)),
          error: null,
        }
      : { form: ruleFormOf(rule), builder: null, error: null };
  }
  const form: RuleForm = {
    ...emptyRuleForm(),
    name: prefill?.name ?? "",
    nodes: prefill?.nodes ?? "",
  };
  if (!prefill?.when) {
    return { form, builder: null, error: null };
  }
  try {
    const { condition, forSecs } = parseRule(prefill.when);
    if (!wantsBuilder(condition) && CONDITION_KINDS.includes(condition.kind)) {
      return {
        form: { ...form, ...conditionFields(condition), forSecs: String(forSecs) },
        builder: null,
        error: null,
      };
    }
    return {
      form: { ...form, kind: "all", forSecs: String(forSecs) },
      builder: builderOf(rootOf(condition)),
      error: null,
    };
  } catch (e) {
    if (e instanceof ExprError) {
      return { form, builder: null, error: e.message };
    }
    throw e;
  }
}

function RuleDialog({
  rule,
  prefill,
  taken,
  returnFocus,
  onClose,
  onDone,
}: {
  rule: AlertRule | null;
  prefill?: RulePrefill;
  taken: string[];
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
  onDone(): Promise<void>;
}) {
  const { t } = useTranslation();
  const targets = useNotificationTargets();
  const [initial] = useState(() => initialState(rule, prefill));
  const [form, setForm] = useState<RuleForm>(initial.form);
  const [errors, setErrors] = useState<Record<string, string>>({});
  const change = (part: Partial<RuleForm>) => setForm((f) => ({ ...f, ...part }));
  // 조건 트리(계획 82): 묶음 규칙·하드웨어 조건이면 처음부터, 아니면 "조건 더하기"로 빌더를 편다. 묶음은 모든 노드가
  // `rule-builder`를 알아야 한다.
  const [builder, setBuilder] = useState<BuilderState | null>(initial.builder);
  useEffect(() => {
    if (initial.error) {
      toast.error(t("rules.prefillError", { message: initial.error }));
    }
  }, [initial, t]);
  const hwReady = useHardwareReady();
  const patchBuilder = (part: Partial<BuilderState>) =>
    setBuilder((b) => (b ? { ...b, ...part } : b));
  const nodes = useList("node");
  const oldNodes = (nodes.data ?? [])
    .filter((n) => !(n.status.features ?? []).includes("rule-builder"))
    .map((n) => n.name);
  const treeReady = nodes.isSuccess && oldNodes.length === 0;
  const leaderEvent = LEADER_EVENTS.includes(form.kind);
  // 용량 조건(계획 81)도 트리에 넣지 못한다(서버 400 — 리더가 따로 정한 때에 본다).
  const capacity = isCapacity(form.kind);
  const addHint = !nodes.isSuccess
    ? null
    : oldNodes.length > 0
      ? t("alerts.rules.builderOld", { nodes: oldNodes.join(", ") })
      : leaderEvent
        ? t("alerts.rules.builderEvent")
        : capacity
          ? t("alerts.rules.builderCapacity")
          : t("alerts.rules.addConditionHint");

  /** 간단 모드의 조건 하나를 첫 블록으로 두고 새 조건을 더해 빌더를 편다. */
  function startBuilder() {
    const found = checkRuleForm(form, null);
    const wrong = Object.fromEntries(
      Object.entries(found).filter(([k]) => ["value", "percent", "ports", "plans"].includes(k)),
    );
    if (Object.keys(wrong).length > 0) {
      setErrors(wrong);
      return;
    }
    const first = fromTerm(conditionOf(form));
    const root = groupBlock("all", [first, defaultLeaf(groupBlock("all", [first]))]);
    // 트리는 상태 규칙이다(이벤트 잎은 "지난 N분 안에"로) — 이벤트 규칙의 숨은 지속 시간은 0으로.
    change({ kind: "all", ...(isEvent(form.kind) && { forSecs: "0" }) });
    setErrors({});
    setBuilder(builderOf(root));
  }

  /** 하드웨어 조건 하나로 빌더를 편다(카드 하나 — 간단 폼에는 칸이 없다) */
  function startHw(kind: LeafKind) {
    change({ kind: "all", forSecs: "0" });
    setErrors({});
    setBuilder(builderOf(groupBlock("all", [leafBlock(leafOfKind(kind))])));
  }

  /** 빌더가 바꾼 트리. 맨 위에 하나만 남으면 그것으로 — 잎이면 간단 모드로 돌아간다(지속 시간은 규칙에 더함). */
  function applyRoot(next: Block) {
    let root = next;
    if (isGroup(root.cond) && !root.not && root.cond.of.length === 1) {
      let only = root.cond.of[0]!;
      // 하나 남은 잎은 그 자체가 규칙의 대상이다 — VM 규칙에서 붙었던 "호스트"를 뗀다.
      if (!isGroup(only.cond) && only.host) {
        only = { ...only, host: false };
        root = { ...root, cond: { ...root.cond, of: [only] } };
      }
      const forSecs = (extra: number) =>
        String(Math.min(MAX_FOR_SECS, (integer(form.forSecs) ?? 0) + extra));
      if (isGroup(only.cond) && !only.not) {
        change({ forSecs: forSecs(only.forSecs) });
        root = { ...only, forSecs: 0 };
      } else if (
        !isGroup(only.cond) &&
        !only.not &&
        only.within === undefined &&
        !needsBuilder(only.cond)
      ) {
        change({
          ...conditionFields(only.cond),
          forSecs: forSecs(only.forSecs),
        });
        setBuilder(null);
        setErrors({});
        return;
      } else if (!isGroup(only.cond) && only.forSecs > 0) {
        // 카드 하나에는 지속 시간 칸이 없다(규칙 칸 하나) — 카드의 것을 규칙에 옮긴다.
        change({ forSecs: forSecs(only.forSecs) });
        root = update(root, only.id, (b) => ({ ...b, forSecs: 0 }));
      }
    }
    setBuilder((b) => (b ? { ...b, root, server: null } : b));
  }

  /** 빌더의 조건과 규칙 지속 시간. 식 보기면 식을 읽는다(틀리면 던진다). */
  function treeOf(b: BuilderState): { condition: AlertCondition; forSecs: number } {
    if (b.mode === "expr") {
      return parseRule(b.text);
    }
    const ruleFor = integer(form.forSecs) ?? 0;
    // 카드 하나(하드웨어 조건 하나 — 간단 폼이 고치지 못함)는 묶음 없이 그 조건으로 보낸다.
    const only = soleLeaf(b.root);
    if (only) {
      const event = isEventKind((only.cond as Leaf).kind);
      return {
        condition: toCondition(only),
        forSecs: event ? 0 : Math.min(MAX_FOR_SECS, ruleFor + only.forSecs),
      };
    }
    return { condition: toCondition(b.root), forSecs: ruleFor };
  }

  // 지금 평가에 보낼 규칙(입력이 틀렸으면 없음)
  const previewSpec = useMemo(() => {
    if (!builder || (builder.mode === "blocks" && builder.bad.length > 0)) {
      return null;
    }
    if (Object.keys(checkRuleForm(form, null)).length > 0) {
      return null;
    }
    try {
      return ruleSpecOf(form, treeOf(builder));
    } catch {
      // 식 보기의 식이 틀렸다
      return null;
    }
    // treeOf는 form·builder만 읽는다.
  }, [form, builder]); // eslint-disable-line react-hooks/exhaustive-deps

  // 거르기 칸: 묶음이면 잎들로 정한다(식이 틀렸으면 노드만)
  const filters = (() => {
    if (!builder) {
      return { nodes: takesNodes(form.kind), vms: aboutVms(form.kind) };
    }
    try {
      return filtersOf(treeOf(builder).condition);
    } catch {
      return { nodes: true, vms: false };
    }
  })();
  const metric = form.kind === "node_metric" || form.kind === "vm_metric";
  // 빌더에 이벤트 카드 하나뿐이면 이벤트 규칙이다(서버가 지속 시간을 받지 않는다).
  const soleEvent = (() => {
    const only = builder?.mode === "blocks" ? soleLeaf(builder.root) : null;
    return !!only && isEventKind((only.cond as Leaf).kind);
  })();
  const event = isEvent(form.kind);
  // 저장된 규칙이 가리키지만 지금 없는 대상도 고를 수 있게 남긴다.
  const names = [
    ...new Set([...(targets.data ?? []).map((target) => target.name), ...form.targets]),
  ].sort();

  async function submit() {
    const found = checkRuleForm(form, rule ? null : taken);
    setErrors(found);
    let tree: { condition: AlertCondition; forSecs: number } | undefined;
    if (builder) {
      try {
        tree = treeOf(builder);
      } catch (e) {
        if (e instanceof ExprError) {
          patchBuilder({
            textError: t("rules.exprError", { column: e.column, message: e.message }),
          });
          return false;
        }
        throw e;
      }
      const alive = idsIn(builder.root);
      if (
        builder.mode === "blocks" &&
        (builder.bad.some((k) => alive.includes(k.split(".")[0]!)) ||
          shapeProblems(builder.root).size > 0)
      ) {
        return false;
      }
    }
    if (Object.keys(found).length > 0) {
      return false;
    }
    const spec = ruleSpecOf(form, tree);
    try {
      await save(spec);
    } catch (e) {
      // 서버 오류의 경로(`condition.of[1].of[0]: …`)를 그 블록에 단다(위에도 보인다).
      if (builder?.mode === "blocks" && e instanceof ApiError && e.status === 400) {
        patchBuilder({
          server: { ids: blocksInMessage(builder.root, e.message), message: e.message },
        });
      }
      throw e;
    }
    await onDone();
  }

  async function save(spec: ReturnType<typeof ruleSpecOf>) {
    if (rule) {
      await call(
        api.PUT("/alert-rules/{key}", {
          params: { path: { key: rule.id }, header: { "If-Match": rule.revision } },
          body: { labels: rule.labels, spec },
        }),
      );
      toast.success(t("alerts.rules.saved", { name: rule.name }));
    } else {
      await call(api.POST("/alert-rules", { body: { name: form.name, spec } }));
      toast.success(t("alerts.rules.created", { name: form.name }));
    }
  }

  const input = (
    id: string,
    key:
      | "value"
      | "percent"
      | "ops"
      | "ports"
      | "forSecs"
      | "repeatSecs"
      | "nodes"
      | "vms"
      | "plans"
      | "runwayDays",
    label: string,
    hint?: string,
    info?: string,
  ) => (
    <Field id={id} label={label} error={errors[key]} help={hint} info={info}>
      {(a11y) => (
        <Input
          id={id}
          autoComplete="off"
          spellCheck={false}
          value={form[key]}
          // 다시 알리기를 비워 두면 서버 기본값(4시간)이다
          placeholder={key === "repeatSecs" ? String(DEFAULT_REPEAT_SECS) : undefined}
          onChange={(e) => change({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );

  return (
    <FormDialog
      title={
        rule ? t("alerts.rules.editTitle", { name: rule.name }) : t("alerts.rules.createTitle")
      }
      submitLabel={rule ? t("common.save") : t("common.create")}
      returnFocus={returnFocus}
      // 조건 빌더(트리·미리 보기)가 펴지면 자료가 많은 단계로
      size={builder ? "xl" : "lg"}
      onClose={onClose}
      onSubmit={submit}
    >
      <div className="flex flex-col gap-4">
        <Field
          id="rule-name"
          label={t("common.name")}
          error={errors.name}
          help={t("help.alertRules.name")}
        >
          {(a11y) => (
            <Input
              id="rule-name"
              autoComplete="off"
              readOnly={rule !== null}
              value={form.name}
              onChange={(e) => change({ name: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
        {builder ? (
          <section aria-label={t("alerts.rules.condition")} className="flex flex-col gap-2">
            <h3 className="text-sm font-medium">{t("alerts.rules.condition")}</h3>
            <Suspense
              fallback={<p className="text-sm text-muted-foreground">{t("common.loading")}</p>}
            >
              <RuleBuilder
                state={builder}
                onState={patchBuilder}
                onBad={(key, bad) =>
                  setBuilder((b) =>
                    b
                      ? {
                          ...b,
                          bad: bad
                            ? [...b.bad.filter((k) => k !== key), key]
                            : b.bad.filter((k) => k !== key),
                        }
                      : b,
                  )
                }
                onRoot={applyRoot}
                ruleForSecs={integer(form.forSecs)}
                onRuleForSecs={(secs) => change({ forSecs: String(secs) })}
                previewSpec={previewSpec}
              />
            </Suspense>
          </section>
        ) : (
          <>
            <Field
              id="rule-kind"
              label={t("alerts.rules.condition")}
              help={t("help.alertRules.condition")}
              info="alertRules.condition"
            >
              {(a11y) => (
                <NativeSelect
                  id="rule-kind"
                  className="w-full"
                  {...a11y}
                  value={form.kind}
                  onChange={(e) => {
                    const kind = e.target.value as RuleForm["kind"];
                    // 하드웨어 조건(계획 82-6)은 빌더의 카드 하나로 고친다.
                    if ((HW_KINDS as readonly string[]).includes(kind)) {
                      startHw(kind as LeafKind);
                      return;
                    }
                    // 권하는 심각도가 있는 조건(dr_source_returned → critical)은 고를 때 그것으로 바꾼다(고칠 수 있다).
                    const severity = SUGGESTED_SEVERITY[kind];
                    change({ kind, ...(severity && { severity }) });
                    setErrors({});
                  }}
                >
                  {CONDITION_KINDS.filter(
                    (kind) =>
                      !isSdn(kind) && !isBackupStore(kind) && !isDr(kind) && !isCapacity(kind),
                  ).map((kind) => (
                    <NativeSelectOption key={kind} value={kind}>
                      {t(`alerts.kind.${kind}`)}
                    </NativeSelectOption>
                  ))}
                  {/* SDN 묶음(계획 67 §11) */}
                  <optgroup label={t("alerts.sdnGroup")}>
                    {CONDITION_KINDS.filter(isSdn).map((kind) => (
                      <NativeSelectOption key={kind} value={kind}>
                        {t(`alerts.kind.${kind}`)}
                      </NativeSelectOption>
                    ))}
                  </optgroup>
                  {/* 백업 저장소 묶음(계획 68) */}
                  <optgroup label={t("alerts.backupGroup")}>
                    {CONDITION_KINDS.filter(isBackupStore).map((kind) => (
                      <NativeSelectOption key={kind} value={kind}>
                        {t(`alerts.kind.${kind}`)}
                      </NativeSelectOption>
                    ))}
                  </optgroup>
                  {/* DR 묶음(계획 76) */}
                  <optgroup label={t("alerts.drGroup")}>
                    {CONDITION_KINDS.filter(isDr).map((kind) => (
                      <NativeSelectOption key={kind} value={kind}>
                        {t(`alerts.kind.${kind}`)}
                      </NativeSelectOption>
                    ))}
                  </optgroup>
                  {/* 용량 묶음(계획 81) */}
                  <optgroup label={t("alerts.capacityGroup")}>
                    {CONDITION_KINDS.filter(isCapacity).map((kind) => (
                      <NativeSelectOption key={kind} value={kind}>
                        {t(`alerts.kind.${kind}`)}
                      </NativeSelectOption>
                    ))}
                  </optgroup>
                  {/* 하드웨어 묶음(계획 82-6) — 모든 노드가 하드웨어 감시를 알아야 한다 */}
                  <optgroup
                    label={
                      hwReady ? t("rules.hwGroup") : `${t("rules.hwGroup")} — ${t("rules.hwOld")}`
                    }
                    disabled={!hwReady}
                  >
                    {HW_KINDS.map((kind) => (
                      <NativeSelectOption key={kind} value={kind}>
                        {kindName(t, kind)}
                      </NativeSelectOption>
                    ))}
                  </optgroup>
                </NativeSelect>
              )}
            </Field>
            {metric && (
              <div className="grid grid-cols-[1fr_auto_1fr] items-end gap-2">
                <Field
                  id="rule-metric"
                  label={t("alerts.rules.metric")}
                  help={t("help.alertRules.metric")}
                >
                  {(a11y) => (
                    <NativeSelect
                      id="rule-metric"
                      className="w-full"
                      {...a11y}
                      value={form.kind === "node_metric" ? form.nodeMetric : form.vmMetric}
                      onChange={(e) =>
                        change(
                          form.kind === "node_metric"
                            ? { nodeMetric: e.target.value as RuleForm["nodeMetric"] }
                            : { vmMetric: e.target.value as RuleForm["vmMetric"] },
                        )
                      }
                    >
                      {(form.kind === "node_metric" ? NODE_METRICS : VM_METRICS).map((m) => (
                        <NativeSelectOption key={m} value={m}>
                          {t(`alerts.metric.${m}`)}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  )}
                </Field>
                <Field id="rule-op" label={t("alerts.rules.op")} help={t("help.alertRules.op")}>
                  {(a11y) => (
                    <NativeSelect
                      id="rule-op"
                      value={form.op}
                      onChange={(e) => change({ op: e.target.value as RuleForm["op"] })}
                      {...a11y}
                    >
                      <NativeSelectOption value="gt">{t("alerts.rules.gt")}</NativeSelectOption>
                      <NativeSelectOption value="lt">{t("alerts.rules.lt")}</NativeSelectOption>
                    </NativeSelect>
                  )}
                </Field>
                {input("rule-value", "value", t("alerts.rules.value"), t("help.alertRules.value"))}
              </div>
            )}
            {metric && (
              <p className="-mt-2 text-xs text-muted-foreground">{t("alerts.rules.unitHint")}</p>
            )}
            {form.kind === "pool_usage" &&
              input(
                "rule-percent",
                "percent",
                t("alerts.rules.percent"),
                t("help.alertRules.percent"),
              )}
            {form.kind === "task_failed" &&
              input("rule-ops", "ops", t("alerts.rules.ops"), t("alerts.rules.opsHint"))}
            {form.kind === "node_link_down" && (
              <>
                <Field
                  id="rule-role"
                  label={t("alerts.rules.role")}
                  help={t("help.alertRules.role")}
                >
                  {(a11y) => (
                    <NativeSelect
                      id="rule-role"
                      className="w-full"
                      value={form.role}
                      onChange={(e) => change({ role: e.target.value as RuleForm["role"] })}
                      {...a11y}
                    >
                      {LINK_ROLES.map((r) => (
                        <NativeSelectOption key={r} value={r}>
                          {t(`alerts.rules.roles.${r}`)}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  )}
                </Field>
                {input("rule-ports", "ports", t("alerts.rules.ports"), t("alerts.rules.portsHint"))}
              </>
            )}
            <div className="flex flex-wrap items-center gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={!treeReady || leaderEvent || capacity}
                onClick={startBuilder}
              >
                <Plus />
                {t("alerts.rules.addCondition")}
              </Button>
              <TemplateMenu
                hwReady={hwReady}
                disabled={!treeReady}
                onPick={(tpl) => {
                  const { root, forSecs } = templateTree(tpl);
                  change({ kind: "all", forSecs: String(forSecs) });
                  setErrors({});
                  setBuilder(builderOf(root));
                }}
              />
              {addHint && <span className="text-xs text-muted-foreground">{addHint}</span>}
            </div>
          </>
        )}
        {form.kind === "ha_capacity_insufficient" && (
          <Field
            id="rule-ha-level"
            label={t("alerts.rules.haLevel")}
            help={t("alerts.rules.haLevelHint")}
          >
            {(a11y) => (
              <NativeSelect
                id="rule-ha-level"
                className="w-full"
                value={form.haLevel}
                onChange={(e) => change({ haLevel: e.target.value as RuleForm["haLevel"] })}
                {...a11y}
              >
                {HA_ALERT_LEVELS.map((l) => (
                  <NativeSelectOption key={l} value={l}>
                    {t(`alerts.rules.haLevels.${l}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
        )}
        {form.kind === "overcommit_exceeded" && (
          <Field
            id="rule-oc-resource"
            label={t("alerts.rules.ocResource")}
            help={t("alerts.rules.ocResourceHint")}
          >
            {(a11y) => (
              <NativeSelect
                id="rule-oc-resource"
                className="w-full"
                value={form.ocResource}
                onChange={(e) => change({ ocResource: e.target.value as RuleForm["ocResource"] })}
                {...a11y}
              >
                {OVERCOMMIT_RESOURCES.map((r) => (
                  <NativeSelectOption key={r} value={r}>
                    {t(`alerts.rules.ocResources.${r}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
        )}
        {form.kind === "capacity_runway" && (
          <>
            {input(
              "rule-runway-days",
              "runwayDays",
              t("alerts.rules.runwayDays"),
              t("alerts.rules.runwayDaysHint"),
            )}
            <fieldset className="flex flex-col gap-2">
              <legend className="mb-1 text-sm font-medium">
                {t("alerts.rules.runwayResources")}
              </legend>
              <p className="text-xs text-muted-foreground">
                {t("alerts.rules.runwayResourcesHint")}
              </p>
              {RUNWAY_RESOURCES.map((r) => (
                <div key={r} className="flex items-center gap-2">
                  <Checkbox
                    id={`rule-resource-${r}`}
                    checked={form.runwayResources.includes(r)}
                    onCheckedChange={(on) =>
                      change({
                        runwayResources:
                          on === true
                            ? [...form.runwayResources, r]
                            : form.runwayResources.filter((x) => x !== r),
                      })
                    }
                  />
                  <Label htmlFor={`rule-resource-${r}`}>{t(`alerts.rules.resources.${r}`)}</Label>
                </div>
              ))}
            </fieldset>
          </>
        )}
        {!event &&
          !soleEvent &&
          builder?.mode !== "expr" &&
          input(
            "rule-for",
            "forSecs",
            t("alerts.rules.forSecs"),
            t("alerts.rules.forSecsHint"),
            "alertRules.forSecs",
          )}
        <Field
          id="rule-severity"
          label={t("alerts.rules.severity")}
          info="alertRules.severity"
          help={
            SUGGESTED_SEVERITY[form.kind]
              ? `${t("help.alertRules.severity")} ${t("alerts.rules.suggestedSeverity", {
                  severity: t(`alerts.severity.${SUGGESTED_SEVERITY[form.kind]}`),
                })}`
              : t("help.alertRules.severity")
          }
        >
          {(a11y) => (
            <NativeSelect
              id="rule-severity"
              className="w-full"
              value={form.severity}
              onChange={(e) => change({ severity: e.target.value as RuleForm["severity"] })}
              {...a11y}
            >
              {SEVERITIES.map((s) => (
                <NativeSelectOption key={s} value={s}>
                  {t(`alerts.severity.${s}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        <fieldset
          className="flex flex-col gap-2"
          aria-invalid={errors.targets ? true : undefined}
          aria-describedby={errors.targets ? "rule-targets-error" : undefined}
        >
          <legend className="mb-1 text-sm font-medium">{t("alerts.rules.targets")}</legend>
          <p className="text-xs text-muted-foreground">{t("alerts.rules.screenOnlyHint")}</p>
          {names.length === 0 && (
            <p className="text-sm text-muted-foreground">
              {targets.isPending ? t("common.loading") : t("alerts.rules.noTargets")}
            </p>
          )}
          {names.map((name) => (
            <div key={name} className="flex items-center gap-2">
              <Checkbox
                id={`rule-target-${name}`}
                checked={form.targets.includes(name)}
                onCheckedChange={(on) =>
                  change({
                    targets:
                      on === true
                        ? [...form.targets, name]
                        : form.targets.filter((n) => n !== name),
                  })
                }
              />
              <Label htmlFor={`rule-target-${name}`}>{name}</Label>
            </div>
          ))}
          {errors.targets && (
            <p id="rule-targets-error" className="text-xs text-destructive">
              {t(errors.targets)}
            </p>
          )}
        </fieldset>
        {!event &&
          input(
            "rule-repeat",
            "repeatSecs",
            t("alerts.rules.repeatSecs"),
            t("alerts.rules.repeatSecsHint"),
            "alertRules.repeatSecs",
          )}
        {!event && (
          <div className="flex items-center gap-2">
            <Checkbox
              id="rule-send-resolved"
              checked={form.sendResolved}
              onCheckedChange={(on) => change({ sendResolved: on === true })}
            />
            <Label htmlFor="rule-send-resolved">{t("alerts.rules.sendResolved")}</Label>
            <InfoButton
              topic="alertRules.sendResolved"
              label={t("alerts.rules.sendResolved")}
              line={t("help.alertRules.sendResolved")}
            />
          </div>
        )}
        {filters.nodes &&
          input("rule-nodes", "nodes", t("alerts.rules.nodes"), t("alerts.rules.namesHint"))}
        {filters.vms &&
          input("rule-vms", "vms", t("alerts.rules.vms"), t("alerts.rules.namesHint"))}
        {isDr(form.kind) &&
          input("rule-plans", "plans", t("alerts.rules.plans"), t("alerts.rules.namesHint"))}
        <div className="flex items-center gap-2">
          <Checkbox
            id="rule-enabled"
            checked={form.enabled}
            onCheckedChange={(on) => change({ enabled: on === true })}
          />
          <Label htmlFor="rule-enabled">{t("alerts.rules.enabled")}</Label>
        </div>
      </div>
    </FormDialog>
  );
}
