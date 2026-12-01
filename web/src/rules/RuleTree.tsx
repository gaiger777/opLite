// 경보 조건 빌더(계획 82-3 §6): 그리고·또는 묶음과 조건 블록을 그림으로 고친다. 끌어 옮기기(계획 71 `dnd` — 마우스·
// 키보드 Space로 들고 화살표로 자리 고르기)와 위·아래 단추, 묶음 넣기·풀기, "아님", 한도(조건 16·4단) 안내, 서버 오류의
// 경로를 그 블록에 단다. 식 보기·직접 쓰기(CLI와 같은 식)와 "지금 평가"(`POST /alert-rules/-preview`)도 여기 있다.
// 규칙 대화상자가 "조건 더하기"를 누르거나 묶음 규칙을 열 때만 늦게 받는다.
import {
  ArrowDown,
  ArrowUp,
  Braces,
  GripVertical,
  Layers,
  MoreHorizontal,
  Plus,
  Rows3,
  X,
} from "lucide-react";
import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";

import { subjectText, type AlertRuleSpec } from "@/alerts/alerts";
import { LINK_ROLES, NODE_METRICS, VM_METRICS, splitNames } from "@/alerts/rules";
import { api, NetworkError, toApiError } from "@/api/client";
import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { DndProvider } from "@/dnd/DndProvider";
import { useDraggable } from "@/dnd/useDraggable";
import { useDropSlot } from "@/dnd/useDropSlot";
import { errorMessage } from "@/i18n/errors";
import { describeTree, durText, kindName, metricName, SENSOR_KINDS } from "@/rules/describe";
import { ExprError, parseRule, printRule } from "@/rules/expr";
import { TemplateMenu, templateTree, useHardwareReady } from "@/rules/TemplateMenu";
import {
  blocksInMessage,
  type Block,
  type BuilderState,
  clone,
  defaultLeaf,
  DEFAULT_WITHIN_SECS,
  evaluatorOf,
  find,
  fromTerm,
  groupBlock,
  type Group,
  type GroupKind,
  height,
  HW_KINDS,
  type HwLevel,
  insert,
  isEventKind,
  isGroup,
  isHwKind,
  kindFits,
  type Leaf,
  type LeafKind,
  leafOfKind,
  leaves,
  MAX_LEAVES,
  move,
  remove,
  shapeProblems,
  toCondition,
  treeShape,
  TREE_KINDS,
  unwrap,
  update,
  withinLimits,
  wrap,
} from "@/rules/tree";

type Schemas = components["schemas"];
type PreviewResponse = Schemas["AlertPreviewResponse"];
type TermResult = Schemas["TermResult"];
type Truth = Schemas["Truth"];

/** 블록에 다는 지금 평가 결과 */
interface Shown {
  truth: Truth;
  value?: number;
  threshold?: number;
}

interface Ctx {
  root: Block;
  setRoot(root: Block): void;
  setBad(key: string, bad: boolean): void;
  server: BuilderState["server"];
  problems: Map<string, string>;
  shown: Map<string, Shown> | null;
  /** 잎의 차례(1부터) — "조건 2" */
  number(id: string): number;
  /** 모든 노드가 하드웨어 감시(`hardware-health`)를 안다 — 아니면 하드웨어 조건을 흐리게 */
  hwReady: boolean;
}

const BuilderCtx = createContext<Ctx | null>(null);

function useCtx(): Ctx {
  return useContext(BuilderCtx)!;
}

const DURATIONS = [0, 30, 60, 120, 300, 600, 900, 1800, 3600, 21_600, 86_400];
const WINDOWS = [60, 300, 600, 1800, 3600];
/** 하드웨어 감시가 있어야 하는 노드 지표(계획 82-6) */
const HW_METRICS = ["temp_max", "net_errors"];
const HW_LEVELS: readonly HwLevel[] = ["warning", "critical"];

/** 수 표기(소수 둘째 자리까지) */
function num(v: number): string {
  return String(+v.toFixed(2));
}

function truthTone(truth: Truth): StatusTone {
  return truth === "true" ? "warning" : truth === "false" ? "success" : "neutral";
}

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
  const problems = useMemo(() => shapeProblems(root), [root]);
  const numbers = useMemo(() => new Map(leaves(root).map((b, i) => [b.id, i + 1])), [root]);
  const shown = useMemo(
    () => (shownResult && state.mode === "blocks" ? shownOf(root, shownResult) : null),
    [root, shownResult, state.mode],
  );
  const hwReady = useHardwareReady();
  const ctx: Ctx = {
    hwReady,
    root,
    setRoot: (next) => {
      setShownResult(null);
      onRoot(next);
    },
    setBad: onBad,
    server: state.server,
    problems,
    shown,
    number: (id) => numbers.get(id) ?? 0,
  };

  function toExpr() {
    onState({
      mode: "expr",
      text: printRule(toCondition(root), ruleForSecs ?? 0),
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
  return (
    <BuilderCtx.Provider value={ctx}>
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
                ctx.setRoot(next);
              }}
            />
          </span>
        </div>
        {state.mode === "blocks" ? (
          <>
            <Tree />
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
          spec={previewSpec}
          fix={state.mode === "blocks" ? "rules.fixFirst" : "rules.fixExpr"}
          onResult={(r) => setShownResult(r)}
          onError={(message) =>
            onState({
              server: { ids: blocksInMessage(root, message), message },
            })
          }
        />
      </div>
    </BuilderCtx.Provider>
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

/** 끌어 놓기 칸 id: `묶음 id@자리` */
function slotOf(id: string): { group: string; index: number } {
  const at = id.lastIndexOf("@");
  return { group: id.slice(0, at), index: Number(id.slice(at + 1)) };
}

function Tree() {
  const { t } = useTranslation();
  const { root, setRoot } = useCtx();
  // 틀(DndProvider)은 그릴 때마다 놓기 규칙을 새로 받는다 — 지금 트리로 셈한다.
  const groupName = (id: string) => {
    const g = find(root, id)?.block.cond;
    return g && isGroup(g) ? t(`rules.groupName.${g.kind}`) : "";
  };
  return (
    <DndProvider<{ id: string; label: string }>
      accepts={(item, slot) => {
        const { group, index } = slotOf(slot);
        const next = move(root, item.id, group, index);
        if (next === root) {
          return { ok: false };
        }
        return withinLimits(next)
          ? { ok: true }
          : { ok: false, reason: { key: "rules.dropLimit" } };
      }}
      onDrop={(item, slot) => {
        const { group, index } = slotOf(slot);
        setRoot(move(root, item.id, group, index));
        return t("rules.dropped", { group: groupName(group), n: index + 1 });
      }}
    >
      <GroupBox block={root} parent={null} index={0} />
    </DndProvider>
  );
}

function Slot({ group, index }: { group: Block; index: number }) {
  const { t } = useTranslation();
  const g = group.cond as Group;
  const { ref: slotRef, props } = useDropSlot<HTMLDivElement>(
    `${group.id}@${index}`,
    t("rules.slot", { group: t(`rules.groupName.${g.kind}`), n: index + 1 }),
  );
  return (
    <div
      ref={slotRef}
      {...props}
      className="h-0 rounded-md outline-none data-[drop=ok]:my-1 data-[drop=ok]:h-6 data-[drop=ok]:border-2 data-[drop=ok]:border-dashed data-[drop=ok]:border-brand/50 data-[over]:bg-brand/15 focus-visible:ring-3 focus-visible:ring-ring/50"
    />
  );
}

function Handle({ block, name }: { block: Block; name: string }) {
  const { t } = useTranslation();
  const drag = useDraggable({ id: block.id, label: name });
  return (
    <button
      type="button"
      {...drag}
      aria-label={t("rules.move", { name })}
      className="inline-flex size-7 shrink-0 cursor-grab touch-none items-center justify-center rounded-md text-muted-foreground outline-none hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring/50 data-[held]:bg-brand/15"
    >
      <GripVertical className="size-4" />
    </button>
  );
}

/** 블록의 이름(화면 읽기·알림 줄): "조건 2: 노드 지표", "또는 묶음" */
function useBlockName(block: Block): string {
  const { t } = useTranslation();
  const { number } = useCtx();
  if (isGroup(block.cond)) {
    return t(`rules.groupName.${block.cond.kind}`);
  }
  return `${t("rules.leafName", { n: number(block.id) })}: ${kindName(t, block.cond.kind)}`;
}

/** 블록 오른쪽의 위·아래·더 보기·지우기 */
function Actions({
  block,
  parent,
  index,
  name,
}: {
  block: Block;
  parent: Block;
  index: number;
  name: string;
}) {
  const { t } = useTranslation();
  const { root, setRoot } = useCtx();
  const siblings = (parent.cond as Group).of;
  const other: GroupKind = (parent.cond as Group).kind === "all" ? "any" : "all";
  const wrapped = wrap(root, block.id, other, defaultLeaf(root));
  const negated = update(root, block.id, (b) => ({ ...b, not: !b.not, notFor: 0 }));
  const copied = insert(root, parent.id, index + 1, clone(block));
  return (
    <div className="ml-auto flex items-center gap-0.5">
      <Button
        type="button"
        variant="ghost"
        size="icon-xs"
        aria-label={t("rules.up")}
        disabled={index === 0}
        onClick={() => setRoot(move(root, block.id, parent.id, index - 1))}
      >
        <ArrowUp />
      </Button>
      <Button
        type="button"
        variant="ghost"
        size="icon-xs"
        aria-label={t("rules.down")}
        disabled={index === siblings.length - 1}
        onClick={() => setRoot(move(root, block.id, parent.id, index + 2))}
      >
        <ArrowDown />
      </Button>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={t("rules.more", { name })}
          >
            <MoreHorizontal />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuItem disabled={!withinLimits(negated)} onSelect={() => setRoot(negated)}>
            {t(block.not ? "rules.unnegate" : "rules.negate")}
          </DropdownMenuItem>
          <DropdownMenuItem disabled={!withinLimits(wrapped)} onSelect={() => setRoot(wrapped)}>
            {t("rules.wrap")}
          </DropdownMenuItem>
          {isGroup(block.cond) && (
            <DropdownMenuItem onSelect={() => setRoot(unwrap(root, block.id))}>
              {t("rules.unwrap")}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem disabled={!withinLimits(copied)} onSelect={() => setRoot(copied)}>
            {t("rules.copy")}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      <Button
        type="button"
        variant="ghost"
        size="icon-xs"
        aria-label={t("rules.remove", { name })}
        onClick={() => setRoot(remove(root, block.id))}
      >
        <X />
      </Button>
    </div>
  );
}

/** 블록 아래의 서버 오류·모양 문제 */
function Problems({ id }: { id: string }) {
  const { t } = useTranslation();
  const { server, problems } = useCtx();
  const problem = problems.get(id);
  const mine = server?.ids.includes(id) ? server.message : null;
  if (!problem && !mine) {
    return null;
  }
  return (
    <div className="flex flex-col gap-0.5 text-xs break-words text-destructive">
      {problem && <p>{t(problem)}</p>}
      {mine && <p>{mine}</p>}
    </div>
  );
}

/** 지금 평가에서 고른 대상의 이 블록 결과 */
function Result({ id }: { id: string }) {
  const { t } = useTranslation();
  const { shown } = useCtx();
  const s = shown?.get(id);
  if (!s) {
    return null;
  }
  const detail =
    s.value === undefined
      ? ""
      : s.threshold === undefined
        ? ` · ${t("rules.preview.value", { value: num(s.value) })}`
        : ` · ${t("rules.preview.valueThreshold", { value: num(s.value), threshold: num(s.threshold) })}`;
  return (
    <StatusChip tone={truthTone(s.truth)} className="tabular-nums">
      {t(`rules.preview.truth.${s.truth}`)}
      {detail}
    </StatusChip>
  );
}

function NotChip() {
  const { t } = useTranslation();
  return (
    <StatusChip tone="danger" title={t("rules.notHint")}>
      {t("rules.not")}
    </StatusChip>
  );
}

/** 지속 시간 고르기(0 = 바로) */
function DurationSelect({
  value,
  label,
  onValue,
}: {
  value: number;
  label: string;
  onValue(secs: number): void;
}) {
  const { t } = useTranslation();
  const options = DURATIONS.includes(value)
    ? DURATIONS
    : [...DURATIONS, value].sort((a, b) => a - b);
  return (
    <NativeSelect
      size="sm"
      aria-label={label}
      value={String(value)}
      onChange={(e) => onValue(Number(e.target.value))}
    >
      {options.map((s) => (
        <NativeSelectOption key={s} value={String(s)}>
          {s === 0 ? t("rules.forNone") : t("rules.forValue", { d: durText(t, s) })}
        </NativeSelectOption>
      ))}
    </NativeSelect>
  );
}

function GroupBox({ block, parent, index }: { block: Block; parent: Block | null; index: number }) {
  const { t } = useTranslation();
  const { root, setRoot } = useCtx();
  const g = block.cond as Group;
  const name = useBlockName(block);
  const join = t(`rules.join.${g.kind}`);
  const addedLeaf = insert(root, block.id, g.of.length, defaultLeaf(root));
  const other: GroupKind = g.kind === "all" ? "any" : "all";
  const addedGroup = insert(
    root,
    block.id,
    g.of.length,
    groupBlock(other, [defaultLeaf(root), defaultLeaf(root)]),
  );
  const leafOk = withinLimits(addedLeaf);
  const groupOk = withinLimits(addedGroup);
  const why = !leafOk
    ? leaves(root).length >= MAX_LEAVES
      ? t("rules.limitLeaves")
      : t("rules.limitDepth")
    : !groupOk
      ? leaves(root).length + 2 > MAX_LEAVES
        ? t("rules.limitLeaves")
        : t("rules.limitDepth")
      : null;
  const setKind = (kind: GroupKind) =>
    kind !== g.kind && setRoot(update(root, block.id, (b) => ({ ...b, cond: { ...g, kind } })));
  return (
    <section
      aria-label={name}
      className="flex min-w-0 flex-col gap-2 rounded-lg border border-border bg-muted/30 p-2 data-[not]:border-danger/60 sm:p-2.5"
      data-not={block.not ? "" : undefined}
    >
      <div className="flex flex-wrap items-center gap-1.5">
        {parent && <Handle block={block} name={name} />}
        {block.not && <NotChip />}
        <div
          role="group"
          aria-label={t("rules.groupKind")}
          className="inline-flex rounded-md bg-muted p-0.5"
        >
          {(["all", "any"] as const).map((k) => (
            <Button
              key={k}
              type="button"
              size="xs"
              variant="ghost"
              className="text-muted-foreground aria-pressed:bg-background aria-pressed:font-medium aria-pressed:text-foreground aria-pressed:shadow-sm"
              aria-pressed={k === g.kind}
              onClick={() => setKind(k)}
            >
              {t(`rules.${k}`)}
            </Button>
          ))}
        </div>
        {parent && (
          <DurationSelect
            label={`${name} ${t("rules.for")}`}
            value={block.forSecs}
            onValue={(forSecs) => setRoot(update(root, block.id, (b) => ({ ...b, forSecs })))}
          />
        )}
        <Result id={block.id} />
        {parent && <Actions block={block} parent={parent} index={index} name={name} />}
      </div>
      <Problems id={block.id} />
      <ul aria-label={name} className="flex flex-col">
        {g.of.map((c, i) => (
          <li key={c.id} className="flex min-w-0 flex-col">
            <Slot group={block} index={i} />
            {i > 0 && (
              <span aria-hidden className="py-1 pl-2 text-xs font-medium text-muted-foreground">
                {join}
              </span>
            )}
            {i > 0 && <span className="sr-only">{join}</span>}
            {isGroup(c.cond) ? (
              <GroupBox block={c} parent={block} index={i} />
            ) : (
              <LeafCard block={c} parent={block} index={i} />
            )}
          </li>
        ))}
      </ul>
      <Slot group={block} index={g.of.length} />
      <div className="flex flex-wrap items-center gap-2">
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={!leafOk}
          aria-label={t("rules.addLeafIn", { group: name })}
          onClick={() => setRoot(addedLeaf)}
        >
          <Plus />
          {t("rules.addLeaf")}
        </Button>
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={!groupOk}
          aria-label={t("rules.addGroupIn", { group: name })}
          onClick={() => setRoot(addedGroup)}
        >
          <Layers />
          {t("rules.addGroup")}
        </Button>
        {why && <span className="text-xs text-muted-foreground">{why}</span>}
      </div>
    </section>
  );
}

/** 숫자 칸: 입력 그대로 두고 맞는 수일 때만 조건에 넣는다(틀리면 대화상자가 보내지 않는다). */
function NumField({
  id,
  label,
  value,
  check,
  onValue,
}: {
  id: string;
  label: string;
  value: number;
  check(n: number): boolean;
  onValue(n: number): void;
}) {
  const { t } = useTranslation();
  const { setBad } = useCtx();
  const [text, setText] = useState(String(value));
  const [bad, setBadHere] = useState(false);
  useEffect(() => () => setBad(id, false), []); // eslint-disable-line react-hooks/exhaustive-deps
  return (
    <span className="inline-flex flex-col gap-0.5">
      <Input
        aria-label={label}
        aria-invalid={bad || undefined}
        aria-describedby={bad ? `${id}-error` : undefined}
        inputMode="decimal"
        autoComplete="off"
        className="h-7 w-24 text-sm"
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          const s = e.target.value.trim();
          const n = Number(s);
          const ok = s !== "" && Number.isFinite(n) && check(n);
          setBadHere(!ok);
          setBad(id, !ok);
          if (ok) {
            onValue(n);
          }
        }}
      />
      {bad && (
        <span id={`${id}-error`} className="text-xs text-destructive">
          {t("rules.invalidNumber")}
        </span>
      )}
    </span>
  );
}

/** 이름 목록 칸(쉼표로 나눔, 비면 칸을 뺀다) */
function NamesField({
  label,
  value,
  onValue,
  placeholder,
}: {
  label: string;
  value: string;
  onValue(text: string): void;
  placeholder?: string;
}) {
  const [text, setText] = useState(value);
  return (
    <Input
      aria-label={label}
      autoComplete="off"
      spellCheck={false}
      placeholder={placeholder}
      className="h-7 w-40 text-sm"
      value={text}
      onChange={(e) => {
        setText(e.target.value);
        onValue(e.target.value);
      }}
    />
  );
}

/** 체크 상자 하나와 이름(카드 안 한 줄) */
function CheckField({
  id,
  label,
  title,
  checked,
  disabled,
  onChecked,
}: {
  id: string;
  label: string;
  title?: string;
  checked: boolean;
  disabled?: boolean;
  onChecked(on: boolean): void;
}) {
  return (
    <span className="inline-flex items-center gap-1.5 pt-1" title={title}>
      <Checkbox
        id={id}
        checked={checked}
        disabled={disabled}
        onCheckedChange={(on) => onChecked(on === true)}
      />
      <Label htmlFor={id} className="text-sm font-normal whitespace-nowrap">
        {label}
      </Label>
    </span>
  );
}

/** 숫자 칸 앞의 이름과 뒤의 단위("마모 [90] %") */
function UnitField({
  label,
  unit,
  children,
}: {
  label: string;
  unit: string;
  children: ReactNode;
}) {
  return (
    <span className="inline-flex items-start gap-1.5">
      <span aria-hidden className="pt-1 text-sm whitespace-nowrap text-muted-foreground">
        {label}
      </span>
      {children}
      <span aria-hidden className="pt-1 text-sm whitespace-nowrap text-muted-foreground">
        {unit}
      </span>
    </span>
  );
}

function LeafCard({ block, parent, index }: { block: Block; parent: Block; index: number }) {
  const { t } = useTranslation();
  const { root, setRoot, hwReady } = useCtx();
  const leaf = block.cond as Leaf;
  const name = useBlockName(block);
  const set = (next: Leaf) => setRoot(update(root, block.id, (b) => ({ ...b, cond: next })));
  const event = isEventKind(leaf.kind);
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
      kinds: ["certificate_expiring", "certificate_renew_failed", "apply_set_drift"],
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
    <div
      role="group"
      aria-label={name}
      className="flex min-w-0 flex-col gap-1.5 rounded-md border bg-card p-2 data-[not]:border-danger/60"
      data-not={block.not ? "" : undefined}
    >
      <div className="flex flex-wrap items-start gap-1.5">
        <Handle block={block} name={name} />
        {block.not && (
          <span className="pt-1">
            <NotChip />
          </span>
        )}
        <NativeSelect
          size="sm"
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
        {leaf.kind === "certificate_expiring" && (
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
        {(leaf.kind === "dr_rpo_exceeded" || leaf.kind === "dr_source_returned") && (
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
        {event ? (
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
        <span className="pt-1">
          <Result id={block.id} />
        </span>
        <Actions block={block} parent={parent} index={index} name={name} />
      </div>
      <Problems id={block.id} />
    </div>
  );
}

/** 사용자마다 5초에 한 번(서버 429 `preview_rate_limited`) */
const PREVIEW_EVERY_MS = 5000;
/** 바꾼 뒤 이만큼 기다렸다 묻는다 */
const PREVIEW_DEBOUNCE_MS = 800;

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
  const [error, setError] = useState<string | null>(null);
  const [waitUntil, setWaitUntil] = useState(0);
  const [now, setNow] = useState(() => Date.now());
  const [picked, setPicked] = useState<number | null>(null);
  // 다시 묻기를 깨우는 수(429 뒤)
  const [wake, setWake] = useState(0);
  const sent = useRef<string | null>(null);
  const next = useRef(0);
  const body = spec ? JSON.stringify(spec) : null;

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
      const keep = picked !== null && picked < data.subjects.length ? picked : null;
      setPicked(keep);
      onResult(keep === null ? null : data.subjects[keep]!.tree);
    } catch (e) {
      next.current = Date.now() + PREVIEW_EVERY_MS;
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
          <p className="text-sm tabular-nums">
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
              className="flex max-h-64 flex-col overflow-y-auto"
            >
              {result.subjects.map((s, i) => {
                const name = subjectText(s.subject);
                return (
                  <li
                    key={`${s.subject.kind}/${s.subject.id}/${s.subject.port ?? ""}`}
                    className="py-0.5"
                  >
                    <button
                      type="button"
                      aria-pressed={picked === i}
                      aria-label={`${t("rules.preview.result", {
                        name,
                        truth: t(`rules.preview.truth.${s.truth}`),
                      })} — ${t("rules.preview.show", { name })}`}
                      onClick={() => {
                        const pick = picked === i ? null : i;
                        setPicked(pick);
                        onResult(pick === null ? null : s.tree);
                      }}
                      className="flex w-full min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 rounded-md px-1.5 py-1 text-left text-xs outline-none hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring/50 aria-pressed:bg-brand/10"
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
    ...result.notes,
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
