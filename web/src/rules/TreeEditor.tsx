// 조건 트리 편집기(계획 82-3 §6, 82-7에서 나눔, 12-30 다시 짬): 조건을 번호가 붙은 줄로 늘어놓고, 줄 사이의 "그리고·또는"을 눌러
// 바꾼다. 둘이 섞이면 무엇을 먼저 묶는지에 따라 뜻이 다르므로 고를 수 있는 결과를 식("1 그리고 (2 또는 3)")으로 보인다. 줄마다
// "+ 또는"(담은 묶음과 다른 연결)로 그 조건에 바로 잇고, 아래에서 전체에 잇는다 — 묶음은 저절로 생기고 풀린다. 맨 위에 지금 식.
// "아님" 칩, 끌어 옮기기(계획 71 `dnd` — 마우스·키보드 Space로 들고 화살표로 자리 고르기), 한도 안내, 서버 오류의 경로를 그
// 블록에 단다. 잎 종류(경보 조건·HA 검사 조건)마다 다른 것 — 잎 카드 칸, 새 잎, 종류 이름, 한도 — 는 `TreeKit`으로 받는다.
// 경보 규칙(`RuleTree.tsx`)과 HA 검사 편집기(`ha-checks/HaCheckEditor.tsx`)가 같이 쓴다.
import { ChevronDown, GripVertical, MoreHorizontal, Plus, X } from "lucide-react";
import {
  type ComponentType,
  createContext,
  type ReactNode,
  type RefObject,
  useContext,
  useEffect,
  useMemo,
  useRef,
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
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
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
  type GroupKind,
  insert,
  isGroup,
  joinTo,
  leaves,
  type Limits,
  linkChoices,
  move,
  remove,
  shapeProblems,
  unwrap,
  update,
  withinLimits,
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
  /** 방금 더한 잎 — 그 줄의 첫 칸에 초점을 준다 */
  freshRef: RefObject<string | null>;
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
  const freshRef = useRef<string | null>(null);
  const ctx: Ctx = {
    root: r,
    setRoot: (next) => onRoot(next as unknown as AnyBlock<L>),
    setBad: onBad,
    server,
    problems,
    shown,
    marked,
    number: (id) => numbers.get(id) ?? 0,
    freshRef,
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
      <div className="flex min-w-0 flex-col gap-2">
        <Overview />
        <GroupBox block={root} parent={null} index={0} />
      </div>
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

/** 블록의 이름(화면 읽기·알림 줄): "조건 2: 노드 지표", 맨 위 "또는 그룹", 안쪽 "또는 그룹(2~3)" */
function useBlockName(block: Block): string {
  const { t } = useTranslation();
  const { root, number, kit } = useCtx();
  if (isGroup(block.cond)) {
    const group = t(`rules.groupName.${block.cond.kind}`);
    const inside = leaves(block);
    return block.id === root.id || inside.length === 0
      ? group
      : t("rules.groupRange", {
          group,
          from: number(inside[0]!.id),
          to: number(inside[inside.length - 1]!.id),
        });
  }
  return `${t("rules.leafName", { n: number(block.id) })}: ${kit.kindName(block.cond)}`;
}

const JOIN_TONE: Record<GroupKind, string> = {
  all: "text-foreground",
  any: "text-brand-fg",
};

/** 묶음의 짜임을 번호로: "1 그리고 (2 또는 3)". `number`가 없는 잎은 새 조건이다. */
function Formula({ block, number }: { block: Block; number(id: string): number }) {
  const { t } = useTranslation();
  const walk = (b: Block, top: boolean): ReactNode => {
    if (!isGroup(b.cond)) {
      const text = String(number(b.id) || t("rules.newLeaf"));
      return b.not ? t("rules.notOf", { of: text }) : text;
    }
    const { kind, of } = b.cond;
    return (
      <>
        {b.not && `${t("rules.not")} `}
        {(!top || b.not) && "("}
        {of.map((c, i) => (
          <span key={c.id}>
            {i > 0 && (
              <span className={`font-medium ${JOIN_TONE[kind]}`}> {t(`rules.join.${kind}`)} </span>
            )}
            {walk(c, false)}
          </span>
        ))}
        {(!top || b.not) && ")"}
      </>
    );
  };
  return <span className="tabular-nums">{walk(block, true)}</span>;
}

/** 맨 위 줄: 지금 짜임과 바꾸는 법, 고른 대상의 전체 결과 */
function Overview() {
  const { t } = useTranslation();
  const { root, number } = useCtx();
  if (leaves(root).length < 2) {
    return null;
  }
  return (
    <div className="flex min-w-0 flex-col gap-0.5 rounded-md bg-muted/50 px-2.5 py-1.5">
      <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm">
        <span className="text-xs text-muted-foreground">{t("rules.formula")}</span>
        <Formula block={root} number={number} />
        <Result id={root.id} />
      </p>
      <p className="text-xs break-keep text-muted-foreground">{t("rules.formulaHint")}</p>
    </div>
  );
}

/** 새 조건 하나를 블록(맨 위면 전체)에 잇는 단추. 올리면 이은 뒤의 식을 보인다. */
function JoinButton({
  id,
  kind,
  label,
  children,
  ...button
}: {
  id: string;
  kind: GroupKind;
  label: string;
  children: ReactNode;
  size: "xs" | "sm";
  variant: "ghost" | "outline";
}) {
  const { root, setRoot, kit, freshRef, number } = useCtx();
  const extra = kit.newLeaf(root);
  const next = joinTo(root, id, kind, extra);
  const add = (
    <Button
      type="button"
      {...button}
      aria-label={label}
      disabled={!withinLimits(next, kit.limits)}
      onClick={() => {
        freshRef.current = extra.id;
        setRoot(next);
      }}
    >
      <Plus />
      {children}
    </Button>
  );
  // 섞이지 않으면(이어 붙이기만) 식을 미리 보일 것이 없다.
  return leaves(next).length < 3 ? (
    add
  ) : (
    <Tooltip>
      <TooltipTrigger asChild>{add}</TooltipTrigger>
      <TooltipContent className="max-w-80 whitespace-normal">
        <Formula block={next} number={number} />
      </TooltipContent>
    </Tooltip>
  );
}

/** 두 블록 사이의 "그리고·또는": 눌러서 다른 연결로 바꾼다. 섞이는 길마다 결과 식을 보이고 고르게 한다. */
function Link({ group, index, name }: { group: Block; index: number; name: string }) {
  const { t } = useTranslation();
  const { root, setRoot, kit, number } = useCtx();
  const { kind } = group.cond as Group;
  const other: GroupKind = kind === "all" ? "any" : "all";
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          size="xs"
          variant="outline"
          className={`my-1 ml-1 w-fit rounded-full ${JOIN_TONE[kind]} ${kind === "any" ? "border-brand/50 bg-brand-soft" : ""}`}
          aria-label={t("rules.linkBefore", { join: t(`rules.join.${kind}`), name })}
        >
          {t(`rules.join.${kind}`)}
          <ChevronDown />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="w-auto max-w-96">
        {linkChoices(root, group.id, index).map((c) => (
          <DropdownMenuItem
            key={c.how}
            className="flex-col items-start gap-0.5"
            disabled={!withinLimits(c.root, kit.limits)}
            onSelect={() => setRoot(c.root)}
          >
            <span>{t(`rules.link.${c.how}.${other}`)}</span>
            <span className="text-xs text-muted-foreground">
              <Formula block={c.group} number={number} />
            </span>
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** 블록 오른쪽의 잇기("+ 또는")·더 보기(옮기기·아님·복제)·지우기 */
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
  const fits = (next: Block) => withinLimits(next, kit.limits);
  const negated = update(root, block.id, (b) => ({ ...b, not: !b.not, notFor: 0 }));
  const copied = insert(root, parent.id, index + 1, clone(block));
  return (
    <div className="ml-auto flex h-7 shrink-0 items-center gap-0.5">
      {!isGroup(block.cond) && (
        <JoinButton
          id={block.id}
          kind={other}
          size="xs"
          variant="ghost"
          label={t(`rules.joinLeaf.${other}`, { name })}
        >
          {t(`rules.join.${other}`)}
        </JoinButton>
      )}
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
          <DropdownMenuItem
            disabled={index === 0}
            onSelect={() => setRoot(move(root, block.id, parent.id, index - 1))}
          >
            {t("rules.up")}
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={index === siblings.length - 1}
            onSelect={() => setRoot(move(root, block.id, parent.id, index + 2))}
          >
            {t("rules.down")}
          </DropdownMenuItem>
          <DropdownMenuItem disabled={!fits(negated)} onSelect={() => setRoot(negated)}>
            {t(block.not ? "rules.unnegate" : "rules.negate")}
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

/** 새 조건을 더 넣지 못하는 까닭(잎 수나 단계의 한도) */
function useLimitText(): string | null {
  const { t } = useTranslation();
  const { root, kit } = useCtx();
  const { keys, leaves: most } = kit.limits;
  if (leaves(root).length >= most) {
    return t(`${keys}.limitLeaves`);
  }
  // 한 단계도 더 묶을 수 없으면 다른 연결로 잇기가 막힌다.
  const deeper = (["all", "any"] as const).some(
    (k) => !withinLimits(joinTo(root, root.id, k, kit.newLeaf(root)), kit.limits),
  );
  return deeper ? t(`${keys}.limitDepth`) : null;
}

/** 묶음: 맨 위는 상자 없이 줄만, 안쪽은 왼쪽 굵은 선과 머리 줄(하나라도·모두 충족)이 있는 상자 */
function GroupBox({ block, parent, index }: { block: Block; parent: Block | null; index: number }) {
  const { t } = useTranslation();
  const { root, setRoot, kit, marked } = useCtx();
  const g = block.cond as Group;
  const name = useBlockName(block);
  const why = useLimitText();
  const add = (kind: GroupKind) => (
    <JoinButton
      // 안쪽 묶음의 끝에 잇기 = 마지막 블록 뒤에 같은 연결로
      id={parent ? g.of[g.of.length - 1]!.id : root.id}
      kind={kind}
      size="sm"
      variant="outline"
      label={kind === g.kind ? t("rules.addLeafIn", { group: name }) : t(`rules.joinWhole.${kind}`)}
    >
      {g.of.length === 0 ? t("rules.addLeaf") : t(`rules.joinAdd.${kind}`)}
    </JoinButton>
  );
  return (
    <section
      aria-label={name}
      className={`flex min-w-0 flex-col data-[marked]:rounded-lg data-[marked]:border-2 data-[marked]:border-destructive data-[not]:border-danger/60 ${
        parent
          ? `gap-1.5 rounded-lg border border-l-4 bg-muted/30 p-2 ${g.kind === "any" ? "border-l-brand" : "border-l-muted-foreground/50"}`
          : "gap-2"
      }`}
      data-not={block.not ? "" : undefined}
      data-marked={marked?.has(block.id) ? "" : undefined}
    >
      {parent && (
        <div className="flex flex-wrap items-center gap-1.5">
          <Handle block={block} name={name} />
          {block.not && <NotChip />}
          <span className="text-sm font-medium">{t(`rules.${g.kind}`)}</span>
          {kit.groupDuration && (
            <DurationSelect
              label={`${name} ${t("rules.for")}`}
              value={block.forSecs}
              onValue={(forSecs) => setRoot(update(root, block.id, (b) => ({ ...b, forSecs })))}
            />
          )}
          <Result id={block.id} />
          <Actions block={block} parent={parent} index={index} name={name} />
        </div>
      )}
      <Problems id={block.id} />
      <ul aria-label={name} className="flex flex-col">
        {g.of.map((c, i) => (
          <Item key={c.id} block={c} parent={block} index={i} />
        ))}
      </ul>
      <Slot group={block} index={g.of.length} />
      <div className="flex flex-wrap items-center gap-2">
        {parent || g.of.length === 0 ? (
          add(g.kind)
        ) : (
          <>
            {add("all")}
            {add("any")}
          </>
        )}
        {!parent && why && <span className="text-xs text-muted-foreground">{why}</span>}
      </div>
    </section>
  );
}

/** 묶음의 항 하나: 앞 항과의 연결, 놓기 칸, 카드나 안쪽 묶음 */
function Item({ block, parent, index }: { block: Block; parent: Block; index: number }) {
  const name = useBlockName(block);
  return (
    <li className="flex min-w-0 flex-col">
      <Slot group={parent} index={index} />
      {index > 0 && <Link group={parent} index={index} name={name} />}
      {isGroup(block.cond) ? (
        <GroupBox block={block} parent={parent} index={index} />
      ) : (
        <LeafCard block={block} parent={parent} index={index} />
      )}
    </li>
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

/** 잎 카드 한 줄: 끌기 손잡이·번호·아님 칩·잎 칸(`kit.LeafFields`)·지금 평가, 오른쪽에 단추, 아래에 문제 */
function LeafCard({ block, parent, index }: { block: Block; parent: Block; index: number }) {
  const { kit, marked, number, freshRef } = useCtx();
  const name = useBlockName(block);
  const Fields = kit.LeafFields;
  const card = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (freshRef.current === block.id) {
      freshRef.current = null;
      card.current?.querySelector<HTMLElement>("select, input")?.focus();
    }
  }, [freshRef, block.id]);
  return (
    <div
      ref={card}
      role="group"
      aria-label={name}
      className="flex min-w-0 flex-col gap-1.5 rounded-md border bg-card p-2 data-[marked]:border-2 data-[marked]:border-destructive data-[not]:border-danger/60"
      data-not={block.not ? "" : undefined}
      data-marked={marked?.has(block.id) ? "" : undefined}
    >
      <div className="flex flex-wrap items-start gap-1.5 sm:flex-nowrap">
        <Handle block={block} name={name} />
        <span
          aria-hidden
          className="mt-1 inline-flex h-5 min-w-5 shrink-0 items-center justify-center rounded bg-muted px-1 text-xs font-medium tabular-nums"
        >
          {number(block.id)}
        </span>
        <div className="order-last flex min-w-0 basis-full flex-wrap items-start gap-1.5 sm:order-none sm:flex-1 sm:basis-0">
          {block.not && (
            <span className="pt-1">
              <NotChip />
            </span>
          )}
          <Fields block={block} name={name} />
          <span className="pt-1">
            <Result id={block.id} />
          </span>
        </div>
        <Actions block={block} parent={parent} index={index} name={name} />
      </div>
      <Problems id={block.id} />
    </div>
  );
}
