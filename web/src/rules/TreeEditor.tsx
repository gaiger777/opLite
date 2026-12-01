// 조건 트리 편집기(계획 82-3 §6, 82-7에서 나눔): 그리고·또는 묶음과 조건 카드, 카드 사이 연결 글자 띠, "아님" 칩, 끌어 옮기기
// (계획 71 `dnd` — 마우스·키보드 Space로 들고 화살표로 자리 고르기)와 위·아래 단추, 묶음 넣기·풀기, 한도 안내, 서버 오류의
// 경로를 그 블록에 단다. 잎 종류(경보 조건·HA 검사 조건)마다 다른 것 — 잎 카드 칸, 새 잎, 종류 이름, 한도 — 는 `TreeKit`으로 받는다.
// 경보 규칙(`RuleTree.tsx`)과 HA 검사 편집기(`ha-checks/HaCheckEditor.tsx`)가 같이 쓴다.
import { ArrowDown, ArrowUp, GripVertical, Layers, MoreHorizontal, Plus, X } from "lucide-react";
import {
  type ComponentType,
  createContext,
  type ReactNode,
  useContext,
  useEffect,
  useMemo,
  useState,
} from "react";
import { useTranslation } from "react-i18next";

import type { components } from "@/api/schema";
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
import { durText } from "@/rules/describe";
import {
  type AnyLeaf,
  type Block as AnyBlock,
  clone,
  find,
  type Group as AnyGroup,
  groupBlock,
  type GroupKind,
  insert,
  isGroup,
  leaves,
  type Limits,
  move,
  remove,
  shapeProblems,
  unwrap,
  update,
  withinLimits,
  wrap,
} from "@/rules/tree";

type Truth = components["schemas"]["Truth"];
type Block = AnyBlock<AnyLeaf>;
type Group = AnyGroup<AnyLeaf>;

/** 블록에 다는 지금 평가 결과(경보: 값·문턱, HA: 잎 값 한 줄) */
export interface Shown {
  truth: Truth;
  value?: number;
  threshold?: number;
  text?: string;
}

/** 잎 종류마다 다른 것 */
export interface TreeKit {
  /** 한도와 그 문구 키(`rules` → `rules.limitLeaves`·`rules.problem.many`·`rules.dropLimit`) */
  limits: Limits;
  /** 새로 넣을 잎(트리에 맞는 흔한 것) */
  newLeaf(root: Block): Block;
  /** 잎의 종류 이름(블록 이름 "조건 2: 노드 지표") */
  kindName(leaf: AnyLeaf): string;
  /** 묶음에도 지속 시간을 고른다(경보 조건) */
  groupDuration: boolean;
  /** 잎 카드 가운데(종류 고르기·칸 — 끌기 손잡이·아님 칩 뒤, 결과·단추 앞) */
  LeafFields: ComponentType<{ block: Block; name: string }>;
  /** 잎 하나의 입력 문제(번역 키) — 카드 아래에 보인다 */
  problemOf?(leaf: AnyLeaf): string | undefined;
}

interface Ctx {
  root: Block;
  setRoot(root: Block): void;
  setBad(key: string, bad: boolean): void;
  server: { ids: string[]; message: string } | null;
  problems: Map<string, string>;
  shown: Map<string, Shown> | null;
  /** 빨간 테두리로 짚을 블록(HA 안전 검사가 어긴 가지) */
  marked?: ReadonlySet<string>;
  /** 잎의 차례(1부터) — "조건 2" */
  number(id: string): number;
  kit: TreeKit;
}

const TreeCtx = createContext<Ctx | null>(null);

function useCtx(): Ctx {
  return useContext(TreeCtx)!;
}

/** 잎 칸이 쓰는 트리·고치기(카드 안에서만 부른다) */
export function useTree(): Pick<Ctx, "root" | "setRoot" | "setBad"> {
  const { root, setRoot, setBad } = useCtx();
  return { root, setRoot, setBad };
}

const DURATIONS = [0, 30, 60, 120, 300, 600, 900, 1800, 3600, 21_600, 86_400];

/** 수 표기(소수 둘째 자리까지) */
export function num(v: number): string {
  return String(+v.toFixed(2));
}

export function truthTone(truth: Truth): StatusTone {
  return truth === "true" ? "warning" : truth === "false" ? "success" : "neutral";
}

/**
 * 트리 편집기: 맨 위 묶음과 그 안의 카드·묶음. `root`의 모양 문제(`shapeProblems`)는 편집기가 셈하고, 서버 오류(`server`)와
 * 지금 평가(`shown`)는 받은 대로 블록에 단다.
 */
export function TreeEditor<L extends AnyLeaf>({
  root,
  onRoot,
  onBad,
  server,
  shown,
  marked,
  kit,
}: {
  root: AnyBlock<L>;
  onRoot(root: AnyBlock<L>): void;
  /** 숫자 칸이 틀렸는지(`블록 id.칸`) */
  onBad(key: string, bad: boolean): void;
  server: { ids: string[]; message: string } | null;
  shown: Map<string, Shown> | null;
  marked?: ReadonlySet<string>;
  kit: TreeKit;
}) {
  const r = root as unknown as Block;
  const problems = useMemo(() => {
    const out = shapeProblems(r, kit.limits);
    for (const b of leaves(r)) {
      const p = isGroup(b.cond) ? undefined : kit.problemOf?.(b.cond);
      if (p && !out.has(b.id)) {
        out.set(b.id, p);
      }
    }
    return out;
  }, [r, kit]);
  const numbers = useMemo(() => new Map(leaves(r).map((b, i) => [b.id, i + 1])), [r]);
  const ctx: Ctx = {
    root: r,
    setRoot: (next) => onRoot(next as unknown as AnyBlock<L>),
    setBad: onBad,
    server,
    problems,
    shown,
    marked,
    number: (id) => numbers.get(id) ?? 0,
    kit,
  };
  return (
    <TreeCtx.Provider value={ctx}>
      <Tree />
    </TreeCtx.Provider>
  );
}

/** 끌어 놓기 칸 id: `묶음 id@자리` */
function slotOf(id: string): { group: string; index: number } {
  const at = id.lastIndexOf("@");
  return { group: id.slice(0, at), index: Number(id.slice(at + 1)) };
}

function Tree() {
  const { t } = useTranslation();
  const { root, setRoot, kit } = useCtx();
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
        return withinLimits(next, kit.limits)
          ? { ok: true }
          : { ok: false, reason: { key: `${kit.limits.keys}.dropLimit` } };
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
  const { number, kit } = useCtx();
  if (isGroup(block.cond)) {
    return t(`rules.groupName.${block.cond.kind}`);
  }
  return `${t("rules.leafName", { n: number(block.id) })}: ${kit.kindName(block.cond)}`;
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
  const { root, setRoot, kit } = useCtx();
  const siblings = (parent.cond as Group).of;
  const other: GroupKind = (parent.cond as Group).kind === "all" ? "any" : "all";
  const wrapped = wrap(root, block.id, other, kit.newLeaf(root));
  const fits = (next: Block) => withinLimits(next, kit.limits);
  const negated = update(root, block.id, (b) => ({ ...b, not: !b.not, notFor: 0 }));
  const copied = insert(root, parent.id, index + 1, clone(block));
  return (
    <div className="ml-auto flex items-center gap-0.5">
      <Button
        type="button"
        variant="ghost"
        size="icon-xs"
        aria-label={t("rules.up", { name })}
        disabled={index === 0}
        onClick={() => setRoot(move(root, block.id, parent.id, index - 1))}
      >
        <ArrowUp />
      </Button>
      <Button
        type="button"
        variant="ghost"
        size="icon-xs"
        aria-label={t("rules.down", { name })}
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
          <DropdownMenuItem disabled={!fits(negated)} onSelect={() => setRoot(negated)}>
            {t(block.not ? "rules.unnegate" : "rules.negate")}
          </DropdownMenuItem>
          <DropdownMenuItem disabled={!fits(wrapped)} onSelect={() => setRoot(wrapped)}>
            {t("rules.wrap")}
          </DropdownMenuItem>
          {isGroup(block.cond) && (
            <DropdownMenuItem onSelect={() => setRoot(unwrap(root, block.id))}>
              {t("rules.unwrap")}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem disabled={!fits(copied)} onSelect={() => setRoot(copied)}>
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
export function Result({ id }: { id: string }) {
  const { t } = useTranslation();
  const { shown } = useCtx();
  const s = shown?.get(id);
  if (!s) {
    return null;
  }
  const detail =
    s.text !== undefined
      ? ` · ${s.text}`
      : s.value === undefined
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

export function NotChip() {
  const { t } = useTranslation();
  return (
    <StatusChip tone="danger" title={t("rules.notHint")}>
      {t("rules.not")}
    </StatusChip>
  );
}

/** 지속 시간 고르기(0 = 바로) */
export function DurationSelect({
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
  const { root, setRoot, kit, marked } = useCtx();
  const g = block.cond as Group;
  const name = useBlockName(block);
  const join = t(`rules.join.${g.kind}`);
  const keys = kit.limits.keys;
  const addedLeaf = insert(root, block.id, g.of.length, kit.newLeaf(root));
  const other: GroupKind = g.kind === "all" ? "any" : "all";
  const addedGroup = insert(
    root,
    block.id,
    g.of.length,
    groupBlock(other, [kit.newLeaf(root), kit.newLeaf(root)]),
  );
  const leafOk = withinLimits(addedLeaf, kit.limits);
  const groupOk = withinLimits(addedGroup, kit.limits);
  const why = !leafOk
    ? leaves(root).length >= kit.limits.leaves
      ? t(`${keys}.limitLeaves`)
      : t(`${keys}.limitDepth`)
    : !groupOk
      ? leaves(root).length + 2 > kit.limits.leaves
        ? t(`${keys}.limitLeaves`)
        : t(`${keys}.limitDepth`)
      : null;
  const setKind = (kind: GroupKind) =>
    kind !== g.kind && setRoot(update(root, block.id, (b) => ({ ...b, cond: { ...g, kind } })));
  return (
    <section
      aria-label={name}
      className="flex min-w-0 flex-col gap-2 rounded-lg border border-border bg-muted/30 p-2 data-[marked]:border-2 data-[marked]:border-destructive data-[not]:border-danger/60 sm:p-2.5"
      data-not={block.not ? "" : undefined}
      data-marked={marked?.has(block.id) ? "" : undefined}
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
        {parent && kit.groupDuration && (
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
export function NumField({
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
export function NamesField({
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
export function CheckField({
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
export function UnitField({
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

/** 잎 카드: 끌기 손잡이·아님 칩·잎 칸(`kit.LeafFields`)·지금 평가·단추, 아래에 문제 */
function LeafCard({ block, parent, index }: { block: Block; parent: Block; index: number }) {
  const { kit, marked } = useCtx();
  const name = useBlockName(block);
  const Fields = kit.LeafFields;
  return (
    <div
      role="group"
      aria-label={name}
      className="flex min-w-0 flex-col gap-1.5 rounded-md border bg-card p-2 data-[marked]:border-2 data-[marked]:border-destructive data-[not]:border-danger/60"
      data-not={block.not ? "" : undefined}
      data-marked={marked?.has(block.id) ? "" : undefined}
    >
      <div className="flex flex-wrap items-start gap-1.5">
        <Handle block={block} name={name} />
        {block.not && (
          <span className="pt-1">
            <NotChip />
          </span>
        )}
        <Fields block={block} name={name} />
        <span className="pt-1">
          <Result id={block.id} />
        </span>
        <Actions block={block} parent={parent} index={index} name={name} />
      </div>
      <Problems id={block.id} />
    </div>
  );
}
