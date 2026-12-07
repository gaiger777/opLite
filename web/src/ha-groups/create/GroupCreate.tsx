// HA 그룹 작성기 서랍(만들기 개편 CX-6, 설계 §10 줄 24): [노드 차례(끌어 놓기 — 위가 먼저, 우선순위 값은 차례에서)] · [이름] ·
// [선택(그룹 노드만·되돌아가지 않음)]. 만들기와 고치기가 같은 작성기다. 값 꼴·검사·요청은 지금 폼 그대로(`groups.ts`의 `GroupForm`·
// `checkGroupForm`·`groupSpecOf` — 바이트 같음, 고치기는 `PUT` + `If-Match`).
import { ArrowDown, ArrowUp, GripVertical, Plus, X } from "lucide-react";
import { useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { HaGroup } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import { takeDraft } from "@/composer/draft";
import type { Problem } from "@/composer/problems";
import { uniqueName } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import {
  addNode,
  isEqual,
  moveNode,
  orderOf,
  removeNode,
  setEqual,
} from "@/ha-groups/create/order";
import {
  checkGroupForm,
  emptyGroupForm,
  type GroupForm,
  groupFormOf,
  groupSpecOf,
  sameGroupSpec,
} from "@/ha-groups/groups";
import type { CreateParams } from "@/lib/createParam";
import { settled } from "@/networks/create/common";

export interface GroupValues extends GroupForm {
  nameAuto: boolean;
  /** 노드가 첫 값(모든 노드, 같은 차례)이다 */
  nodesAuto: boolean;
}

export interface GroupWorld {
  groups: readonly HaGroup[];
  /** 고를 수 있는 노드(위트니스 빼고) */
  nodes: readonly string[];
  group: HaGroup | null;
}

type Ctx = CreateCtx<GroupWorld>;
type P = PickerProps<GroupValues, GroupWorld>;
type Request =
  { name: string; spec: HaGroup["spec"] } | { labels: HaGroup["labels"]; spec: HaGroup["spec"] };

/** 새 그룹: 이름 `ha-group`(겹치지 않게), 모든 노드 같은 차례 */
export function initialGroup(w: GroupWorld): GroupValues {
  return {
    ...emptyGroupForm(),
    name: uniqueName(
      "ha-group",
      w.groups.map((g) => g.name),
    ),
    nodes: Object.fromEntries(w.nodes.map((n) => [n, "0"])),
    nameAuto: true,
    nodesAuto: true,
  };
}

/** 비슷하게: 노드 차례·선택을 베끼고 이름은 겹치지 않게 */
export function groupFrom(group: HaGroup, w: GroupWorld): GroupValues {
  return {
    ...groupFormOf(group),
    name: uniqueName(
      group.name,
      w.groups.map((g) => g.name),
    ),
    nameAuto: false,
    nodesAuto: false,
  };
}

export function groupProblems(v: GroupValues, w: GroupWorld): Problem[] {
  const errors = checkGroupForm(v, w.group ? null : w.groups.map((g) => g.name));
  return Object.entries(errors).map(([key, message]) => ({
    at: key === "name" ? "name" : "nodes",
    field: key === "name" ? "group-name" : "group-nodes",
    key: message,
    level: "error" as const,
    source: "browser" as const,
  }));
}

function orderText(t: TFunction, v: GroupValues) {
  const order = orderOf(v.nodes);
  if (order.length === 0) {
    return "";
  }
  return isEqual(v.nodes) && order.length > 1
    ? t("protectCreate.group.equalOrder", { nodes: order.join(", ") })
    : order.join(" › ");
}

/** 노드 차례 고르기(설계 §4.3 꼴 5): 끌어 놓기·위아래 단추로 차례, 같은 차례 스위치, 더하기·빼기 */
function NodeOrder({ v, ctx, set, tried }: P) {
  const { t } = useTranslation();
  const [dragging, setDragging] = useState<number | null>(null);
  const order = orderOf(v.nodes);
  const equal = isEqual(v.nodes) && order.length > 1;
  // 지운 노드가 그룹에 남아 있으면 그 이름도 보인다(서버가 저장할 때 거절한다)
  const others = ctx.world.nodes.filter((n) => !(n in v.nodes));
  const change = (nodes: GroupForm["nodes"]) => set({ ...v, nodes, nodesAuto: false });
  const error = tried || order.length > 0 ? checkGroupForm(v, null).nodes : undefined;
  return (
    <div id="group-nodes" tabIndex={-1} className="flex flex-col gap-3 outline-none">
      <p className="text-xs text-muted-foreground">{t("protectCreate.group.orderHint")}</p>
      {order.length > 0 && (
        <ol aria-label={t("protectCreate.group.order")} className="flex flex-col gap-1">
          {order.map((node, i) => (
            <li
              key={node}
              draggable
              data-dragging={dragging === i ? "" : undefined}
              className="flex items-center gap-2 rounded-lg border bg-background px-2 py-1.5 data-[dragging]:opacity-50"
              onDragStart={(e) => {
                setDragging(i);
                e.dataTransfer.effectAllowed = "move";
                e.dataTransfer.setData("text/plain", node);
              }}
              onDragEnd={() => setDragging(null)}
              onDragOver={(e) => {
                if (dragging !== null) {
                  e.preventDefault();
                }
              }}
              onDrop={(e) => {
                e.preventDefault();
                if (dragging !== null) {
                  change(moveNode(v.nodes, dragging, i));
                }
                setDragging(null);
              }}
            >
              <GripVertical
                aria-hidden
                className="size-4 shrink-0 cursor-grab text-muted-foreground"
              />
              <span className="w-5 text-right text-xs text-muted-foreground tabular-nums">
                {equal ? "=" : i + 1}
              </span>
              <span className="min-w-0 flex-1 truncate text-sm font-medium">{node}</span>
              <span className="text-xs text-muted-foreground tabular-nums">
                {t("protectCreate.group.priority", { n: Number(v.nodes[node]?.trim() || "0") })}
              </span>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t("protectCreate.group.up", { node })}
                disabled={i === 0}
                onClick={() => change(moveNode(v.nodes, i, i - 1))}
              >
                <ArrowUp />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t("protectCreate.group.down", { node })}
                disabled={i === order.length - 1}
                onClick={() => change(moveNode(v.nodes, i, i + 1))}
              >
                <ArrowDown />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t("protectCreate.group.remove", { node })}
                onClick={() => change(removeNode(v.nodes, node))}
              >
                <X />
              </Button>
            </li>
          ))}
        </ol>
      )}
      {order.length > 1 && (
        <div className="flex items-center gap-2">
          <Checkbox
            id="group-equal"
            checked={equal}
            onCheckedChange={(on) => change(setEqual(v.nodes, on === true))}
          />
          <Label htmlFor="group-equal">{t("protectCreate.group.equal")}</Label>
        </div>
      )}
      {others.length > 0 && (
        <div className="flex flex-col gap-1.5">
          <p className="text-xs font-medium text-muted-foreground">
            {t("protectCreate.group.others")}
          </p>
          <div className="flex flex-wrap gap-1.5">
            {others.map((node) => (
              <Button
                key={node}
                type="button"
                variant="outline"
                size="sm"
                aria-label={t("protectCreate.group.add", { node })}
                onClick={() => change(addNode(v.nodes, node))}
              >
                <Plus />
                {node}
              </Button>
            ))}
          </div>
        </div>
      )}
      {error && <p className="text-xs text-destructive">{t(error)}</p>}
    </div>
  );
}

function NamePicker({ v, ctx, choose, tried }: P) {
  const { t } = useTranslation();
  const [name, setName] = useState(v.name);
  const error =
    tried || name !== ""
      ? checkGroupForm(
          { ...v, name },
          ctx.world.groups.map((g) => g.name),
        ).name
      : undefined;
  return (
    <PickerForm onApply={() => choose({ ...v, name, nameAuto: v.nameAuto && name === v.name })}>
      <Field id="group-name" label={t("common.name")} error={error} help={t("help.haGroups.name")}>
        {(a11y) => (
          <Input
            id="group-name"
            autoComplete="off"
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </PickerForm>
  );
}

function OptionsPicker({ v, choose }: P) {
  const { t } = useTranslation();
  const [d, setD] = useState({ restricted: v.restricted, nofailback: v.nofailback });
  const box = (id: string, key: "restricted" | "nofailback", label: string, hint: string) => (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center gap-2">
        <Checkbox
          id={id}
          checked={d[key]}
          aria-describedby={`${id}-hint`}
          onCheckedChange={(on) => setD({ ...d, [key]: on === true })}
        />
        <Label htmlFor={id}>{label}</Label>
      </div>
      <p id={`${id}-hint`} className="text-xs text-muted-foreground">
        {hint}
      </p>
    </div>
  );
  return (
    <PickerForm onApply={() => choose({ ...v, ...d })}>
      {box(
        "group-restricted",
        "restricted",
        t("protectCreate.haGroups.restrictedLabel"),
        t("protectCreate.haGroups.restrictedHint"),
      )}
      {box(
        "group-nofailback",
        "nofailback",
        t("protectCreate.haGroups.nofailbackLabel"),
        t("protectCreate.haGroups.nofailbackHint"),
      )}
    </PickerForm>
  );
}

export function groupSpec(
  t: TFunction,
  group: HaGroup | null,
  start: (ctx: Ctx) => GroupValues,
): ComposerSpec<GroupValues, Request, GroupWorld> {
  const editing = group !== null;
  return {
    id: "ha-group",
    title: () =>
      editing
        ? t("protectCreate.haGroups.editTitle", { name: group.name })
        : t("haGroups.createTitle"),
    initial: start,
    cols: 2,
    panels: [
      {
        id: "nodes",
        title: t("protectCreate.group.order"),
        required: true,
        wide: true,
        at: { col: 1, row: 1, span: 2 },
        summary: (v) => orderText(t, v),
        auto: (v) => (v.nodesAuto ? t("protectCreate.group.nodesWhy") : null),
        picker: (p) => <NodeOrder {...p} />,
      },
      {
        id: "name",
        title: t("common.name"),
        required: true,
        visible: () => !editing,
        at: { col: 1, row: 2 },
        summary: (v) => v.name,
        auto: (v) => (v.nameAuto ? t("protectCreate.group.nameWhy") : null),
        picker: (p) => <NamePicker {...p} />,
      },
      {
        id: "options",
        title: t("haGroups.options"),
        wide: true,
        at: { col: editing ? 1 : 2, row: 2 },
        summary: (v) =>
          [
            v.restricted ? t("haGroups.restricted") : "",
            v.nofailback ? t("haGroups.nofailback") : "",
          ]
            .filter(Boolean)
            .join(" · ") || t("protectCreate.group.noOptions"),
        picker: (p) => <OptionsPicker {...p} />,
      },
    ],
    problems: (v, ctx) => groupProblems(v, ctx.world),
    request: (v) =>
      group
        ? { labels: group.labels, spec: groupSpecOf(v) }
        : { name: v.name, spec: groupSpecOf(v) },
    // 도우미 초안(CX-12): 만들기 본문을 고치기 값 꼴로
    fromRequest: (body, v) => ({
      ...v,
      ...groupFormOf(body as HaGroup),
      nameAuto: false,
      nodesAuto: false,
    }),
    submit: async (body) => {
      if (group) {
        // 바꾼 것이 없으면 보내지 않는다(옛 서랍은 저장 단추를 막았다)
        if (!sameGroupSpec(group.spec, body.spec)) {
          await call(
            api.PUT("/ha-groups/{key}", {
              params: { path: { key: group.id }, header: { "If-Match": group.revision } },
              body: body as { labels: HaGroup["labels"]; spec: HaGroup["spec"] },
            }),
          );
          toast.success(t("protectCreate.haGroups.saved", { name: group.name }));
        }
        return { name: group.name };
      }
      const req = body as { name: string; spec: HaGroup["spec"] };
      await call(api.POST("/ha-groups", { body: req }));
      toast.success(t("protectCreate.haGroups.created", { name: req.name }));
      return { name: req.name };
    },
    sentence: (v) =>
      t("protectCreate.group.sentence", {
        name: v.name || "…",
        order: orderText(t, v) || "…",
      }),
  };
}

export function GroupCreate({
  group,
  start = {},
  onClose,
}: {
  group: HaGroup | null;
  start?: CreateParams;
  onClose(): void;
}) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const groups = useList("ha-group");
  const nodes = useList("node");
  const ready = settled(groups) && settled(nodes);
  // 위트니스는 VM을 돌리지 않는다. 지운 노드가 그룹에 남아 있으면 그 이름도(서버가 저장할 때 거절한다).
  const names = (nodes.data ?? []).filter((n) => !n.spec.witness).map((n) => n.name);
  for (const n of group?.spec.nodes ?? []) {
    if (!names.includes(n.node)) {
      names.push(n.node);
    }
  }
  names.sort();
  const world: GroupWorld = { groups: groups.data ?? [], nodes: names, group };
  const ctx: Ctx = { world, perms, folder: "", ready };
  const { from, draft } = start;
  const spec = useMemo(
    () =>
      groupSpec(t, group, (c) => {
        if (group) {
          return { ...groupFormOf(group), nameAuto: false, nodesAuto: false };
        }
        const drafted = draft ? takeDraft<Partial<GroupValues>>("ha-group", draft) : null;
        const source = from
          ? c.world.groups.find((g) => g.id === from || g.name === from)
          : undefined;
        const v = source ? groupFrom(source, c.world) : initialGroup(c.world);
        return drafted ? { ...v, ...drafted } : v;
      }),
    // 문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language, group],
  );
  if (!ready) {
    return null;
  }
  return (
    <Composer
      spec={spec}
      ctx={ctx}
      as="sheet"
      edit={group !== null}
      onClose={onClose}
      draft={draft}
    />
  );
}
