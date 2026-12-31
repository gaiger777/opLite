// 경보 조건 빌더(계획 82-3 §6): 그리고·또는 묶음과 조건 블록을 그림으로 고친다. 트리 편집(끌어 옮기기·위아래·묶음·아님·한도·
// 서버 오류 경로)은 `TreeEditor.tsx`가 하고 여기는 경보 조건 카드의 칸(`AlertLeafFields`), 식 보기·직접 쓰기(CLI와 같은 식),
// "지금 평가"(`POST /alert-rules/-preview`)를 둔다. 규칙 대화상자가 "조건 더하기"를 누르거나 묶음 규칙을 열 때만 늦게 받는다.
import { cn } from "cn";
import { Braces, Rows3 } from "lucide-react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { subjectText, type AlertRuleSpec } from "@/alerts/alerts";
import { LINK_ROLES, NODE_METRICS, VM_METRICS, splitNames } from "@/alerts/rules";
import { api, NetworkError, toApiError } from "@/api/client";
import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { errorMessage } from "@/i18n/errors";
import i18n from "@/i18n";
import { describeTree, durText, kindName, metricName, SENSOR_KINDS } from "@/rules/describe";
import { ExprError, parseRule, printRule } from "@/rules/expr";
import { TemplateMenu, templateTree, useHardwareReady } from "@/rules/TemplateMenu";
import {
  CheckField,
  DurationSelect,
  NamesField,
  NumField,
  type Shown,
  TreeEditor,
  type TreeKit,
  truthTone,
  UnitField,
  useTree,
} from "@/rules/TreeEditor";
import {
  ALERT_LIMITS,
  type AnyLeaf,
  blocksInMessage,
  type Block,
  type BuilderState,
  defaultLeaf,
  DEFAULT_WITHIN_SECS,
  evaluatorOf,
  fromTerm,
  groupBlock,
  height,
  HW_KINDS,
  type HwLevel,
  isEventKind,
  isGroup,
  isHwKind,
  kindFits,
  type Leaf,
  type LeafKind,
  leafOfKind,
  leaves,
  soleLeaf,
  toCondition,
  treeShape,
  TREE_KINDS,
  update,
} from "@/rules/tree";

type Schemas = components["schemas"];
type PreviewResponse = Schemas["AlertPreviewResponse"];
type TermResult = Schemas["TermResult"];
type TermSubject = PreviewResponse["subjects"][number]["subject"];

const WINDOWS = [60, 300, 600, 1800, 3600];
/** 하드웨어 감시가 있어야 하는 노드 지표(계획 82-6) */
const HW_METRICS = ["temp_max", "net_errors"];
const HW_LEVELS: readonly HwLevel[] = ["warning", "critical"];

/** 서버의 평가 결과를 블록마다(`not`이면 바깥의 참·거짓, 안쪽 잎의 값) */
function shownOf(root: Block, r: TermResult): Map<string, Shown> {
  const out = new Map<string, Shown>();
  const walk = (b: Block, res: TermResult | undefined) => {
    if (!res) {
      return;
    }
    const inner = b.not ? res.of?.[0] : res;
    out.set(b.id, { truth: res.truth, value: inner?.value, threshold: inner?.threshold });
    if (isGroup(b.cond)) {
      b.cond.of.forEach((c, i) => walk(c, inner?.of?.[i]));
    }
  };
  walk(root, r);
  return out;
}

export function RuleBuilder({
  state,
  onState,
  onBad,
  onRoot,
  ruleForSecs,
  onRuleForSecs,
  previewSpec,
}: {
  state: BuilderState;
  onState(part: Partial<BuilderState>): void;
  /** 숫자 칸이 틀렸는지(`블록 id.칸`) */
  onBad(key: string, bad: boolean): void;
  /** 트리를 바꾼다(하나만 남으면 대화상자가 간단 모드로 돌아간다) */
  onRoot(root: Block): void;
  /** 규칙의 지속 시간(초, 식의 맨 위 `for`) — 칸이 틀렸으면 null */
  ruleForSecs: number | null;
  onRuleForSecs(secs: number): void;
  /** 지금 평가에 보낼 규칙(입력이 틀렸으면 null) */
  previewSpec: AlertRuleSpec | null;
}) {
  const { t } = useTranslation();
  const { root } = state;
  const [shownResult, setShownResult] = useState<TermResult | null>(null);
  const shown = useMemo(
    () => (shownResult && state.mode === "blocks" ? shownOf(root, shownResult) : null),
    [root, shownResult, state.mode],
  );
  const hwReady = useHardwareReady();
  // 지속 시간 칸이 틀려 식 보기로 못 갔다(까닭을 보인다 — 칸을 고치면 사라진다)
  const [forBlocked, setForBlocked] = useState(false);
  const setRoot = (next: Block) => {
    setShownResult(null);
    onRoot(next);
  };

  function toExpr() {
    // 식에는 규칙의 지속 시간(`for`)도 들어간다 — 칸이 틀렸으면 0으로 바꿔 쓰지 않고 막는다.
    if (ruleForSecs === null) {
      setForBlocked(true);
      return;
    }
    setForBlocked(false);
    onState({
      mode: "expr",
      text: printRule(toCondition(root), ruleForSecs),
      textError: null,
    });
  }

  function toBlocks() {
    try {
      const { condition, forSecs } = parseRule(state.text);
      const next = fromTerm(condition);
      onRuleForSecs(forSecs);
      onState({ mode: "blocks", textError: null, bad: [] });
      onRoot(isGroup(next.cond) && !next.not ? next : groupBlock("all", [next]));
    } catch (e) {
      if (e instanceof ExprError) {
        onState({ textError: t("rules.exprError", { column: e.column, message: e.message }) });
        return;
      }
      throw e;
    }
  }

  const evaluator = evaluatorOf(root);
  const place = treeShape(root).place;
  // 맨 위 묶음이 비면 보낼 조건이 없다 — 지금 평가 대신 "조건을 더하세요"
  const empty = state.mode === "blocks" && isGroup(root.cond) && root.cond.of.length === 0;
  return (
    <>
      <div className="flex min-w-0 flex-col gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <div
            role="group"
            aria-label={t("rules.view")}
            className="inline-flex rounded-md bg-muted p-0.5"
          >
            <Button
              type="button"
              size="xs"
              variant="ghost"
              className="text-muted-foreground aria-pressed:bg-background aria-pressed:font-medium aria-pressed:text-foreground aria-pressed:shadow-sm"
              aria-pressed={state.mode === "blocks"}
              onClick={() => state.mode !== "blocks" && toBlocks()}
            >
              <Rows3 />
              {t("rules.blocks")}
            </Button>
            <Button
              type="button"
              size="xs"
              variant="ghost"
              className="text-muted-foreground aria-pressed:bg-background aria-pressed:font-medium aria-pressed:text-foreground aria-pressed:shadow-sm"
              aria-pressed={state.mode === "expr"}
              onClick={() => state.mode !== "expr" && toExpr()}
            >
              <Braces />
              {t("rules.expr")}
            </Button>
          </div>
          {state.mode === "blocks" && (
            <>
              <StatusChip tone="info">{t(`alerts.rules.evaluator.${evaluator}`)}</StatusChip>
              <span className="text-xs text-muted-foreground tabular-nums">
                {t("rules.count", { leaves: leaves(root).length, depth: height(root) })}
              </span>
            </>
          )}
          <span className="ml-auto">
            <TemplateMenu
              hwReady={hwReady}
              onPick={(tpl) => {
                const { root: next, forSecs } = templateTree(tpl);
                onRuleForSecs(forSecs);
                onState({ mode: "blocks", textError: null, bad: [], server: null });
                setRoot(next);
              }}
            />
          </span>
        </div>
        {forBlocked && ruleForSecs === null && state.mode === "blocks" && (
          <p role="alert" className="text-xs text-destructive">
            {t("rules.exprNeedsFor")}
          </p>
        )}
        {state.mode === "blocks" ? (
          <>
            <TreeEditor
              root={root}
              onRoot={setRoot}
              onBad={onBad}
              server={state.server}
              shown={shown}
              kit={ALERT_KIT}
            />
            {place && (
              <p className="text-xs text-muted-foreground">
                {t("rules.dimmed.place", { place: t(`rules.dimmed.${place}`) })}
              </p>
            )}
            <Sentence root={root} />
          </>
        ) : (
          <Field
            id="rule-expr"
            label={t("rules.exprLabel")}
            help={t("rules.exprHint")}
            error={state.textError ?? undefined}
          >
            {(a11y) => (
              <textarea
                id="rule-expr"
                rows={3}
                spellCheck={false}
                autoComplete="off"
                className="field-sizing-content min-h-16 w-full rounded-md border bg-transparent px-2.5 py-1.5 font-mono text-sm outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 aria-invalid:border-destructive"
                value={state.text}
                onChange={(e) => onState({ text: e.target.value, textError: null })}
                {...a11y}
              />
            )}
          </Field>
        )}
        <PreviewPanel
          spec={empty ? null : previewSpec}
          fix={
            empty
              ? "rules.preview.empty"
              : state.mode === "blocks"
                ? "rules.fixFirst"
                : "rules.fixExpr"
          }
          onResult={(r) => setShownResult(r)}
          onError={(message) =>
            onState({
              server: { ids: blocksInMessage(root, message), message },
            })
          }
        />
      </div>
    </>
  );
}

/** 문장으로(계획 82 §6.1): 트리를 사람 말로 — 안의 묶음은 들여 쓴 줄 */
function Sentence({ root }: { root: Block }) {
  const { t } = useTranslation();
  const lines = describeTree(root, t);
  return (
    <section
      aria-labelledby="rule-sentence-title"
      className="flex min-w-0 flex-col gap-1 rounded-lg border bg-muted/20 p-2.5"
    >
      <h3 id="rule-sentence-title" className="text-sm font-medium">
        {t("rules.sentence")}
      </h3>
      <div className="flex flex-col text-sm break-words">
        {lines.map((l, i) => (
          <p key={i} style={{ paddingLeft: `${l.depth}rem` }}>
            {l.text}
          </p>
        ))}
      </div>
    </section>
  );
}

/** 경보 조건의 트리 편집기 설정 */
const ALERT_KIT: TreeKit = {
  limits: ALERT_LIMITS,
  newLeaf: (root) => defaultLeaf(root as Block) as Block<AnyLeaf>,
  kindName: (leaf) => kindName(i18n.t, leaf.kind as LeafKind),
  groupDuration: true,
  LeafFields: AlertLeafFields,
};

/** 경보 조건 카드의 칸: 종류 고르기(대상·평가 자리에 맞지 않으면 흐리게)와 종류마다 칸, 지속 시간·지난 기간 */
function AlertLeafFields({ block: anyBlock, name }: { block: Block<AnyLeaf>; name: string }) {
  const { t } = useTranslation();
  const { root: anyRoot, setRoot: setAny } = useTree();
  const root = anyRoot as Block;
  const setRoot = setAny as (b: Block) => void;
  const block = anyBlock as Block;
  const hwReady = useHardwareReady();
  const leaf = block.cond as Leaf;
  const set = (next: Leaf) => setRoot(update(root, block.id, (b) => ({ ...b, cond: next })));
  const event = isEventKind(leaf.kind);
  // 카드가 하나뿐이면 그 조건이 곧 규칙이다 — 지속 시간은 규칙 칸 하나로(이벤트면 "지난 N 안에"도 서버가 받지 않는다).
  const sole = soleLeaf(root)?.id === block.id;
  const key = (field: string) => `${block.id}.${leaf.kind}.${field}`;
  const groups: { label: string | null; kinds: readonly LeafKind[]; off?: boolean }[] = [
    {
      label: null,
      kinds: TREE_KINDS.filter(
        (k) =>
          !k.startsWith("sdn_") &&
          !k.startsWith("backup_") &&
          !k.startsWith("dr_") &&
          !k.startsWith("certificate_") &&
          k !== "apply_set_drift" &&
          k !== "token_expiring" &&
          k !== "remote_token_expiring" &&
          k !== "realm_credential_expiring" &&
          k !== "token_reuse_detected" &&
          !isHwKind(k),
      ),
    },
    // 하드웨어(계획 82-6): 모든 노드가 하드웨어 감시를 알 때만 — 아니면 묶음째 흐리게 + 까닭
    {
      label: hwReady ? t("rules.hwGroup") : `${t("rules.hwGroup")} — ${t("rules.hwOld")}`,
      kinds: HW_KINDS,
      off: !hwReady,
    },
    { label: t("alerts.sdnGroup"), kinds: TREE_KINDS.filter((k) => k.startsWith("sdn_")) },
    { label: t("alerts.backupGroup"), kinds: TREE_KINDS.filter((k) => k.startsWith("backup_")) },
    { label: t("alerts.drGroup"), kinds: TREE_KINDS.filter((k) => k.startsWith("dr_")) },
    {
      label: t("nav.certificates"),
      kinds: [
        "certificate_expiring",
        "certificate_renew_failed",
        "apply_set_drift",
        "token_expiring",
        "remote_token_expiring",
        "realm_credential_expiring",
        "token_reuse_detected",
      ],
    },
  ];
  const option = (k: LeafKind) => {
    const fits = kindFits(root, block.id, k);
    return (
      <NativeSelectOption key={k} value={k} disabled={!fits.ok && k !== leaf.kind}>
        {kindName(t, k)}
      </NativeSelectOption>
    );
  };
  return (
    <>
      <NativeSelect
        size="sm"
        className="w-44 max-w-full min-w-0"
        aria-label={`${name} ${t("rules.kind")}`}
        value={leaf.kind}
        onChange={(e) => {
          const kind = e.target.value as LeafKind;
          const fits = kindFits(root, block.id, kind);
          setRoot(
            update(root, block.id, (b) => ({
              ...b,
              cond: leafOfKind(kind),
              host: fits.ok && fits.host,
              within: undefined,
              forSecs: isEventKind(kind) ? 0 : b.forSecs,
            })),
          );
        }}
      >
        {/* 목록에 없는 조건(식으로 적은 것)도 제 이름으로 보인다. */}
        {!groups.some((g) => g.kinds.includes(leaf.kind)) && option(leaf.kind)}
        {groups.map((g) =>
          g.label ? (
            <optgroup key={g.label} label={g.label} disabled={g.off && !isHwKind(leaf.kind)}>
              {g.kinds.map(option)}
            </optgroup>
          ) : (
            g.kinds.map(option)
          ),
        )}
      </NativeSelect>
      {block.host && (
        <span className="pt-1">
          <StatusChip tone="info" title={t("rules.hostHint")}>
            {t("rules.host")}
          </StatusChip>
        </span>
      )}
      {(leaf.kind === "node_metric" || leaf.kind === "vm_metric") && (
        <>
          <NativeSelect
            size="sm"
            aria-label={t("alerts.rules.metric")}
            value={leaf.metric}
            onChange={(e) => set({ ...leaf, metric: e.target.value } as Leaf)}
            title={!hwReady ? t("rules.hwMetricsOld") : undefined}
          >
            {(leaf.kind === "node_metric" ? [...NODE_METRICS, ...HW_METRICS] : VM_METRICS).map(
              (m) => (
                <NativeSelectOption
                  key={m}
                  value={m}
                  disabled={!hwReady && HW_METRICS.includes(m) && m !== leaf.metric}
                >
                  {metricName(t, m)}
                </NativeSelectOption>
              ),
            )}
          </NativeSelect>
          <NativeSelect
            size="sm"
            aria-label={t("alerts.rules.op")}
            value={leaf.op}
            onChange={(e) => set({ ...leaf, op: e.target.value as "gt" | "lt" })}
          >
            <NativeSelectOption value="gt">{t("alerts.rules.gt")}</NativeSelectOption>
            <NativeSelectOption value="lt">{t("alerts.rules.lt")}</NativeSelectOption>
          </NativeSelect>
          <NumField
            key={key("value")}
            id={key("value")}
            label={t("rules.value")}
            value={leaf.value}
            check={() => true}
            onValue={(value) => set({ ...leaf, value })}
          />
        </>
      )}
      {leaf.kind === "pool_usage" && (
        <NumField
          key={key("percent")}
          id={key("percent")}
          label={t("alerts.rules.percent")}
          value={leaf.percent}
          check={(n) => n >= 0 && n <= 100}
          onValue={(percent) => set({ ...leaf, percent })}
        />
      )}
      {leaf.kind === "sdn_lb_server_errors" && (
        <UnitField unit="%" label={t("rules.serverErrors")}>
          <NumField
            key={key("percent")}
            id={key("percent")}
            label={`${name} ${t("rules.serverErrors")}`}
            value={leaf.percent ?? 5}
            check={(n) => Number.isInteger(n) && n >= 1 && n <= 100}
            onValue={(percent) => set({ ...leaf, percent })}
          />
        </UnitField>
      )}
      {(leaf.kind === "certificate_expiring" ||
        leaf.kind === "token_expiring" ||
        leaf.kind === "remote_token_expiring" ||
        leaf.kind === "realm_credential_expiring" ||
        leaf.kind === "sdn_lb_certificate_expiring") && (
        <NumField
          key={key("days")}
          id={key("days")}
          label={t("rules.days")}
          value={leaf.days}
          check={(n) => Number.isInteger(n) && n >= 1}
          onValue={(days) => set({ ...leaf, days })}
        />
      )}
      {leaf.kind === "certificate_renew_failed" && (
        <NumField
          key={key("failures")}
          id={key("failures")}
          label={t("rules.failures")}
          value={leaf.failures}
          check={(n) => Number.isInteger(n) && n >= 1}
          onValue={(failures) => set({ ...leaf, failures })}
        />
      )}
      {leaf.kind === "task_failed" && (
        <NamesField
          key={key("ops")}
          label={t("alerts.rules.ops")}
          placeholder="vm-start"
          value={(leaf.ops ?? []).join(", ")}
          onValue={(text) => {
            const ops = splitNames(text);
            set(ops.length > 0 ? { kind: "task_failed", ops } : { kind: "task_failed" });
          }}
        />
      )}
      {leaf.kind === "node_link_down" && (
        <>
          <NativeSelect
            size="sm"
            aria-label={t("alerts.rules.role")}
            value={leaf.role ?? "uplink"}
            onChange={(e) => set({ ...leaf, role: e.target.value as "uplink" | "any" })}
          >
            {LINK_ROLES.map((r) => (
              <NativeSelectOption key={r} value={r}>
                {t(`alerts.rules.roles.${r}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
          <NamesField
            key={key("ports")}
            label={t("alerts.rules.ports")}
            placeholder="eno*"
            value={leaf.ports ?? ""}
            onValue={(text) => {
              const ports = text.trim();
              const rest: Leaf = { ...leaf };
              delete (rest as { ports?: string }).ports;
              set(ports === "" ? rest : ({ ...rest, ports } as Leaf));
            }}
          />
          <CheckField
            id={key("speed_drop")}
            label={t("rules.speedDrop")}
            title={hwReady ? t("rules.speedDropHint") : t("rules.hwOld")}
            checked={leaf.speed_drop === true}
            disabled={!hwReady && leaf.speed_drop !== true}
            onChecked={(on) => {
              const rest = { ...leaf };
              delete rest.speed_drop;
              set(on ? { ...rest, speed_drop: true } : rest);
            }}
          />
        </>
      )}
      {(leaf.kind === "hw_temperature" ||
        leaf.kind === "hw_disk_failing" ||
        leaf.kind === "hw_sensor" ||
        leaf.kind === "hw_event") && (
        <NativeSelect
          size="sm"
          aria-label={`${name} ${t("rules.level")}`}
          value={leaf.level ?? "critical"}
          onChange={(e) => set({ ...leaf, level: e.target.value as HwLevel })}
        >
          {HW_LEVELS.map((l) => (
            <NativeSelectOption key={l} value={l}>
              {t(`rules.levels.${l}`)}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      )}
      {leaf.kind === "hw_disk_failing" && (
        <UnitField unit="%" label={t("rules.wear")}>
          <NumField
            key={key("wear_percent")}
            id={key("wear_percent")}
            label={`${name} ${t("rules.wear")}`}
            value={leaf.wear_percent ?? 90}
            check={(n) => Number.isInteger(n) && n >= 1 && n <= 100}
            onValue={(wear_percent) => set({ ...leaf, wear_percent })}
          />
        </UnitField>
      )}
      {leaf.kind === "hw_memory_errors" && (
        <UnitField unit={t("rules.perHour")} label={t("rules.corrected")}>
          <NumField
            key={key("corrected_per_hour")}
            id={key("corrected_per_hour")}
            label={`${name} ${t("rules.corrected")}`}
            value={leaf.corrected_per_hour ?? 10}
            check={(n) => Number.isInteger(n) && n >= 0 && n <= 100_000}
            onValue={(corrected_per_hour) => set({ ...leaf, corrected_per_hour })}
          />
        </UnitField>
      )}
      {leaf.kind === "hw_sensor" && (
        <div
          role="group"
          aria-label={`${name} ${t("rules.sensorKindsLabel")}`}
          className="flex flex-wrap items-center gap-x-3 gap-y-1 pt-1"
        >
          {SENSOR_KINDS.map((k) => {
            const kinds = leaf.kinds ?? [];
            return (
              <CheckField
                key={k}
                id={`${key("kinds")}.${k}`}
                label={t(`rules.sensorKinds.${k}`)}
                checked={kinds.includes(k)}
                onChecked={(on) => {
                  const next = on ? [...kinds, k] : kinds.filter((x) => x !== k);
                  const rest = { ...leaf };
                  delete rest.kinds;
                  // 서버 순서(부품 종류 차례)로 — 같은 식이 나오게
                  const sorted = SENSOR_KINDS.filter((x) => next.includes(x));
                  set(sorted.length > 0 ? { ...rest, kinds: sorted } : rest);
                }}
              />
            );
          })}
          {(leaf.kinds ?? []).length === 0 && (
            <span className="text-xs text-muted-foreground">{t("rules.sensorAll")}</span>
          )}
        </div>
      )}
      {(leaf.kind === "dr_rpo_exceeded" ||
        leaf.kind === "dr_source_returned" ||
        leaf.kind === "dr_replica_failed") && (
        <NamesField
          key={key("plans")}
          label={t("alerts.rules.plans")}
          value={(leaf.plans ?? []).join(", ")}
          onValue={(text) => {
            const plans = splitNames(text);
            set(plans.length > 0 ? { kind: leaf.kind, plans } : { kind: leaf.kind });
          }}
        />
      )}
      {sole ? null : event ? (
        <NativeSelect
          size="sm"
          aria-label={`${name} ${t("rules.within")}`}
          value={String(block.within ?? DEFAULT_WITHIN_SECS)}
          onChange={(e) => {
            const w = Number(e.target.value);
            setRoot(
              update(root, block.id, (b) => ({
                ...b,
                within: w === DEFAULT_WITHIN_SECS ? undefined : w,
              })),
            );
          }}
        >
          {(WINDOWS.includes(block.within ?? DEFAULT_WITHIN_SECS)
            ? WINDOWS
            : [...WINDOWS, block.within!].sort((a, b) => a - b)
          ).map((s) => (
            <NativeSelectOption key={s} value={String(s)}>
              {t("rules.withinValue", { d: durText(t, s) })}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      ) : (
        <DurationSelect
          label={`${name} ${t("rules.for")}`}
          value={block.forSecs}
          onValue={(forSecs) => setRoot(update(root, block.id, (b) => ({ ...b, forSecs })))}
        />
      )}
    </>
  );
}

/** 사용자마다 5초에 한 번(서버 429 `preview_rate_limited`) */
const PREVIEW_EVERY_MS = 5000;
/** 바꾼 뒤 이만큼 기다렸다 묻는다 */
const PREVIEW_DEBOUNCE_MS = 800;

/** 결과 줄의 대상 열쇠(고른 줄을 자리 대신 대상으로 기억한다) */
function subjectKey(s: TermSubject): string {
  return `${s.kind}/${s.id}/${s.port ?? ""}`;
}

/** "지금 평가": 누르면 묻고, 그 뒤로는 조건을 바꿀 때마다(800 ms 늦춰, 5초에 한 번) 다시 묻는다. */
function PreviewPanel({
  spec,
  fix,
  onResult,
  onError,
}: {
  spec: AlertRuleSpec | null;
  /** 보낼 수 없을 때 보일 문구 키 */
  fix: string;
  onResult(tree: TermResult | null): void;
  onError(message: string): void;
}) {
  const { t } = useTranslation();
  const [on, setOn] = useState(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<PreviewResponse | null>(null);
  // 그 결과를 낸 요청(JSON) — 지금 조건과 다르면 옛 결과다
  const [resultBody, setResultBody] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [waitUntil, setWaitUntil] = useState(0);
  const [now, setNow] = useState(() => Date.now());
  const [picked, setPicked] = useState<string | null>(null);
  // 다시 묻기를 깨우는 수(429 뒤)
  const [wake, setWake] = useState(0);
  const sent = useRef<string | null>(null);
  const next = useRef(0);
  const body = spec ? JSON.stringify(spec) : null;
  // 지금 조건(답이 왔을 때 보낸 것과 다르면 옛 답이다 — 버린다)
  const latest = useRef(body);
  useEffect(() => {
    latest.current = body;
  }, [body]);
  // 조건을 바꾼 뒤의 옛 결과: 줄은 흐리게 막고, 고른 줄과 블록에 칠한 값은 지운다(자리가 바뀐 블록에 칠하지 않게).
  const stale = result !== null && resultBody !== body;
  if (stale && picked !== null) {
    setPicked(null);
  }
  useEffect(() => {
    if (stale) {
      onResult(null);
    }
    // onResult는 그리기마다 새로 만들어진다 — 옛 결과가 될 때만 지운다.
  }, [stale]); // eslint-disable-line react-hooks/exhaustive-deps

  async function run(sentBody: string) {
    setBusy(true);
    setError(null);
    try {
      const {
        data,
        error: body,
        response,
      } = await api.POST("/alert-rules/-preview", {
        body: { spec: JSON.parse(sentBody) as AlertRuleSpec },
      });
      if (sentBody !== latest.current) {
        // 기다리는 동안 조건이 바뀌었다 — 다음 묻기가 지금 조건으로 다시 간다.
        next.current = Date.now() + PREVIEW_EVERY_MS;
        return;
      }
      if (response.status === 429) {
        const secs = Number(response.headers.get("Retry-After")) || 5;
        next.current = Date.now() + secs * 1000;
        setWaitUntil(next.current);
        setNow(Date.now());
        setWake((w) => w + 1);
        return;
      }
      next.current = Date.now() + PREVIEW_EVERY_MS;
      sent.current = sentBody;
      if (!response.ok || !data) {
        const message = errorMessage(t, toApiError(response.status, body));
        setError(message);
        setResult(null);
        onResult(null);
        if (response.status === 400) {
          onError(toApiError(response.status, body).message);
        }
        return;
      }
      setResult(data);
      setResultBody(sentBody);
      const keep = data.subjects.find((s) => picked !== null && subjectKey(s.subject) === picked);
      setPicked(keep ? picked : null);
      onResult(keep ? keep.tree : null);
    } catch (e) {
      next.current = Date.now() + PREVIEW_EVERY_MS;
      if (sentBody !== latest.current) {
        return;
      }
      sent.current = sentBody;
      setError(errorMessage(t, e instanceof TypeError ? new NetworkError(e) : e));
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    if (!on || !body || busy || body === sent.current) {
      return;
    }
    const first = sent.current === null;
    const delay = Math.max(first ? 0 : PREVIEW_DEBOUNCE_MS, next.current - Date.now());
    const timer = setTimeout(() => void run(body), delay);
    return () => clearTimeout(timer);
    // run은 그리기마다 새로 만들어지나 body·on·wake가 같으면 다시 걸 까닭이 없다.
  }, [on, body, busy, wake]); // eslint-disable-line react-hooks/exhaustive-deps

  // 기다리는 동안 남은 초를 센다.
  useEffect(() => {
    if (waitUntil <= now) {
      return;
    }
    const timer = setTimeout(() => setNow(Date.now()), 1000);
    return () => clearTimeout(timer);
  }, [waitUntil, now]);

  const waiting = waitUntil > now;
  const total = result?.subjects.length ?? 0;
  const firing = result?.subjects.filter((s) => s.truth === "true").length ?? 0;
  const many = firing > 20 || (total >= 4 && firing > total / 2);
  return (
    <section
      aria-labelledby="rule-preview-title"
      className="flex min-w-0 flex-col gap-2 rounded-lg border p-2.5"
    >
      <div className="flex flex-wrap items-center gap-2">
        <h3 id="rule-preview-title" className="text-sm font-medium">
          {t("rules.preview.title")}
        </h3>
        <Button
          type="button"
          size="sm"
          variant="outline"
          className="ml-auto"
          disabled={!spec || busy || waiting}
          onClick={() => {
            sent.current = null;
            setOn(true);
            setWake((w) => w + 1);
          }}
        >
          {t("rules.preview.run")}
        </Button>
      </div>
      <p className="text-xs text-muted-foreground">
        {!spec
          ? t(fix)
          : busy
            ? t("rules.preview.busy")
            : waiting
              ? t("rules.preview.wait", { secs: Math.ceil((waitUntil - now) / 1000) })
              : on
                ? t("rules.preview.auto")
                : t("rules.preview.hint")}
      </p>
      {error && <p className="text-xs break-words text-destructive">{error}</p>}
      {result && (
        <>
          {stale && <p className="text-xs text-muted-foreground">{t("rules.preview.stale")}</p>}
          <p className={cn("text-sm tabular-nums", stale && "opacity-50")}>
            {t("rules.preview.firing", { count: firing, total })}
          </p>
          {many && (
            <p className="rounded-md bg-warning-soft px-2 py-1 text-xs text-warning-fg">
              {t("rules.preview.many")}
            </p>
          )}
          {total === 0 ? (
            <p className="text-xs text-muted-foreground">{t("rules.preview.none")}</p>
          ) : (
            <ul
              aria-label={t("rules.preview.subjects")}
              className={cn("flex max-h-64 flex-col overflow-y-auto", stale && "opacity-50")}
            >
              {result.subjects.map((s) => {
                const name = subjectText(s.subject);
                const k = subjectKey(s.subject);
                return (
                  <li key={k} className="py-0.5">
                    <button
                      type="button"
                      disabled={stale}
                      aria-pressed={picked === k}
                      aria-label={`${t("rules.preview.result", {
                        name,
                        truth: t(`rules.preview.truth.${s.truth}`),
                      })} — ${t("rules.preview.show", { name })}`}
                      onClick={() => {
                        const pick = picked === k ? null : k;
                        setPicked(pick);
                        onResult(pick === null ? null : s.tree);
                      }}
                      className="flex w-full min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 rounded-md px-1.5 py-1 text-left text-xs outline-none enabled:hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring/50 aria-pressed:bg-brand/10"
                    >
                      <StatusChip tone={truthTone(s.truth)}>
                        {t(`rules.preview.truth.${s.truth}`)}
                      </StatusChip>
                      <span className="font-mono">{name}</span>
                      {s.active_ms !== undefined && (
                        <span className="text-muted-foreground">
                          {t("rules.preview.active", {
                            time: durText(t, Math.round(s.active_ms / 1000)),
                          })}
                        </span>
                      )}
                      {(s.matched ?? []).length > 0 && (
                        <span className="basis-full break-words text-muted-foreground">
                          {(s.matched ?? []).map((m) => m.text).join("; ")}
                        </span>
                      )}
                    </button>
                  </li>
                );
              })}
            </ul>
          )}
          <Notes result={result} />
        </>
      )}
    </section>
  );
}

function Notes({ result }: { result: PreviewResponse }) {
  const { t } = useTranslation();
  const lines: ReactNode[] = [
    // 서버 덧말은 code로 번역(모르는 code는 서버 문구)
    ...result.notes.map((n) => t(`rules.previewNote.${n.code}`, { defaultValue: n.message })),
    ...(result.unreachable.length > 0
      ? [t("rules.preview.unreachable", { nodes: result.unreachable.join(", ") })]
      : []),
    ...(result.unsupported.length > 0
      ? [t("rules.preview.unsupported", { nodes: result.unsupported.join(", ") })]
      : []),
    ...(result.truncated ? [t("rules.preview.truncated")] : []),
  ];
  if (lines.length === 0) {
    return null;
  }
  return (
    <ul className="flex flex-col gap-0.5 text-xs break-words text-muted-foreground">
      {lines.map((l, i) => (
        <li key={i}>{l}</li>
      ))}
    </ul>
  );
}

/** 늦게 받는 쪽(`React.lazy`)이 쓰는 이름 */
export default RuleBuilder;
