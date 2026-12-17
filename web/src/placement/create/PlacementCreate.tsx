// 배치 규칙 작성기 서랍(만들기 개편 CX-7, 설계 §10 줄 29·§11): 가운데 종류(모으기/떼기 × 엄격/선호 2×2 카드), 왼쪽 VM 쪽
// (이름 여럿 고르기·레이블), 오른쪽 노드 쪽(VM끼리·이름·레이블 — 노드를 고르면 노드 규칙), 아래 중요도·HA. 만들기와 고치기가 같은
// 작성기다. 값 꼴·검사·요청은 지금 폼 그대로(`placement/rules.ts`의 `RuleForm`·`checkRuleForm`·`ruleSpecOf` — 바이트 같음).
import { type ReactNode, useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Node, PlacementRule, RuleKind, Vm } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ChoiceCards, MultiPick, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { Problem } from "@/composer/problems";
import { uniqueName } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import type { CreateParams } from "@/lib/createParam";
import { PlacementPreview, type RulePreview } from "@/placement/create/PlacementPreview";
import { tagMatches } from "@/placement/hard";
import {
  checkRuleForm,
  DEFAULT_WEIGHT,
  emptyRuleForm,
  isHard,
  isVmRule,
  type RuleForm,
  ruleFormOf,
  ruleSpecOf,
} from "@/placement/rules";

interface PlacementWorld {
  /** 있는 규칙 이름(만들 때) */
  taken: readonly string[];
  /** 고칠 규칙 */
  rule: PlacementRule | null;
  vms: readonly Vm[];
  /** VM을 돌리는 노드(위트니스 빼고) */
  nodes: readonly Node[];
}

type Ctx = CreateCtx<PlacementWorld>;
type Spec = PlacementRule["spec"];
/** 지금 폼의 본문 그대로: 만들기 `{name, spec}`, 고치기 `{labels, spec}` */
type Req = { name: string; spec: Spec } | { labels?: Record<string, string>; spec: Spec };
type Picker = PickerProps<RuleForm, PlacementWorld>;

/** 종류의 두 축과 대상: 모으기(같은 노드·이 노드들에서)/떼기, 엄격(반드시)/선호(되도록), VM끼리/노드 */
const together = (kind: RuleKind) => !kind.includes("anti");
export function kindOf(vmRule: boolean, join: boolean, hard: boolean): RuleKind {
  return `${hard ? "" : "soft-"}${vmRule ? "" : "node-"}${join ? "" : "anti-"}affinity` as RuleKind;
}

const names = (text: string) =>
  text
    .split(",")
    .map((n) => n.trim())
    .filter((n) => n !== "");

/** 지금 맞는 VM·노드 수(이름이면 있는 것만, 레이블이면 그 레이블을 단 것) */
export function matched(v: RuleForm, w: PlacementWorld): { vms: number; nodes: number } {
  const vms =
    v.vmBy === "tag"
      ? w.vms.filter((vm) => tagMatches(v.vmTag.trim(), vm.labels)).length
      : names(v.vms).filter((n) => w.vms.some((vm) => vm.name === n)).length;
  const nodes = isVmRule(v.kind)
    ? 0
    : v.nodeBy === "tag"
      ? w.nodes.filter((n) => tagMatches(v.nodeTag.trim(), n.labels)).length
      : v.nodes.length;
  return { vms, nodes };
}

const PLACE: Record<string, [panel: string, field?: string]> = {
  name: ["name", "rule-name"],
  vms: ["vms"],
  nodes: ["nodes"],
  weight: ["options", "rule-weight"],
};

export function placementProblems(v: RuleForm, w: PlacementWorld): Problem[] {
  return Object.entries(checkRuleForm(v, w.rule ? null : [...w.taken])).map(([key, message]) => {
    const [at, field] = PLACE[key]!;
    return { at, key: message, level: "error", source: "browser", field };
  });
}

/** 비슷하게 만들기: 이름만 새로(같은 VM·노드·종류) */
export function similarRule(rule: PlacementRule, taken: readonly string[]): RuleForm {
  return { ...ruleFormOf(rule), name: uniqueName(rule.name, taken) };
}

/** 고르는 법(이름·레이블) 카드 — 고르면 창은 열린 채로 아래 칸이 바뀐다 */
function ByCards({
  label,
  choices,
}: {
  label: string;
  choices: { id: string; label: string; current: boolean; onChoose(): void }[];
}) {
  return <ChoiceCards label={label} choices={choices} focus={false} />;
}

/** 레이블 칸(창 안에서 바로 값에 넣는다 — 맞는 수를 함께 보인다) */
function TagField({
  id,
  label,
  help,
  value,
  count,
  onChange,
}: {
  id: string;
  label: string;
  help: string;
  value: string;
  count: number;
  onChange(value: string): void;
}) {
  const { t } = useTranslation();
  return (
    <Field id={id} label={label} help={help}>
      {(a11y) => (
        <div className="flex flex-col gap-1">
          <Input
            id={id}
            autoComplete="off"
            spellCheck={false}
            placeholder="app=web"
            value={value}
            onChange={(e) => onChange(e.target.value)}
            {...a11y}
          />
          <span className="text-xs text-muted-foreground">
            {t("placementCreate.matchCount", { count })}
          </span>
        </div>
      )}
    </Field>
  );
}

function VmPicker({ v, ctx, set }: Picker) {
  const { t } = useTranslation();
  const [extra, setExtra] = useState("");
  const chosen = names(v.vms);
  const items = [
    ...ctx.world.vms.map((vm) => ({
      id: vm.name,
      label: vm.name,
      detail: vm.spec.node ?? undefined,
    })),
    // 아직 없는 VM(나중에 만들 이름)도 고른 채로 보인다
    ...chosen
      .filter((n) => !ctx.world.vms.some((vm) => vm.name === n))
      .map((n) => ({ id: n, label: n, detail: t("placementCreate.notYet") })),
  ];
  return (
    <>
      <p className="text-xs text-muted-foreground">{t("placementCreate.vmByHelp")}</p>
      <ByCards
        label={t("placementCreate.vmBy")}
        choices={(["names", "tag"] as const).map((by) => ({
          id: by,
          label: t(by === "names" ? "placementCreate.byNames" : "placementCreate.byLabel"),
          current: v.vmBy === by,
          onChoose: () => set({ ...v, vmBy: by }),
        }))}
      />
      {v.vmBy === "names" ? (
        <>
          <MultiPick
            label={t("placementCreate.vmNames")}
            items={items}
            value={chosen}
            onChange={(next) => set({ ...v, vms: next.join(", ") })}
          />
          <div className="flex items-end gap-2">
            <Field
              id="rule-vm-extra"
              label={t("placementCreate.otherName")}
              help={t("placementCreate.otherNameHint")}
            >
              {(a11y) => (
                <Input
                  id="rule-vm-extra"
                  autoComplete="off"
                  spellCheck={false}
                  value={extra}
                  onChange={(e) => setExtra(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && extra.trim()) {
                      e.preventDefault();
                      set({ ...v, vms: [...chosen, extra.trim()].join(", ") });
                      setExtra("");
                    }
                  }}
                  {...a11y}
                />
              )}
            </Field>
            <Button
              type="button"
              variant="outline"
              size="sm"
              className="mb-6"
              disabled={extra.trim() === ""}
              onClick={() => {
                set({ ...v, vms: [...chosen, extra.trim()].join(", ") });
                setExtra("");
              }}
            >
              {t("placementCreate.add")}
            </Button>
          </div>
        </>
      ) : (
        <TagField
          id="rule-vm-tag"
          label={t("placementCreate.vmTag")}
          help={t("placementCreate.vmTagHint")}
          value={v.vmTag}
          count={matched(v, ctx.world).vms}
          onChange={(vmTag) => set({ ...v, vmTag })}
        />
      )}
    </>
  );
}

function NodePicker({ v, ctx, set }: Picker) {
  const { t } = useTranslation();
  const vmRule = isVmRule(v.kind);
  const join = together(v.kind);
  const hard = isHard(v.kind);
  const by = vmRule ? "none" : v.nodeBy;
  const nodeNames = [...ctx.world.nodes.map((n) => n.name)];
  for (const n of v.nodes) {
    if (!nodeNames.includes(n)) {
      nodeNames.push(n);
    }
  }
  nodeNames.sort();
  return (
    <>
      <p className="text-xs text-muted-foreground">{t("placementCreate.nodeByHelp")}</p>
      <ByCards
        label={t("placementCreate.nodeBy")}
        choices={(["none", "names", "tag"] as const).map((id) => ({
          id,
          label: t(`placementCreate.nodeChoice.${id}`),
          current: by === id,
          onChoose: () =>
            set({
              ...v,
              kind: kindOf(id === "none", join, hard),
              ...(id !== "none" && { nodeBy: id }),
            }),
        }))}
      />
      {by === "names" && (
        <MultiPick
          label={t("placementRules.nodes")}
          items={nodeNames.map((n) => ({ id: n, label: n }))}
          value={v.nodes}
          onChange={(nodes) => set({ ...v, nodes })}
        />
      )}
      {by === "tag" && (
        <TagField
          id="rule-node-tag"
          label={t("placementCreate.nodeTag")}
          help={t("placementCreate.nodeTagHint")}
          value={v.nodeTag}
          count={matched(v, ctx.world).nodes}
          onChange={(nodeTag) => set({ ...v, nodeTag })}
        />
      )}
    </>
  );
}

function NamePicker({ v, ctx, choose, tried }: Picker) {
  const { t } = useTranslation();
  const [name, setName] = useState(v.name);
  const error = checkRuleForm({ ...v, name }, [...ctx.world.taken]).name;
  return (
    <PickerForm onApply={() => choose({ ...v, name: name.trim() })}>
      <Field
        id="rule-name"
        label={t("common.name")}
        error={(tried || name !== "") && error ? error : undefined}
        help={t("placementCreate.nameHelp")}
      >
        {(a11y) => (
          <Input
            id="rule-name"
            autoComplete="off"
            spellCheck={false}
            value={name}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </PickerForm>
  );
}

function OptionsPicker({ v, set }: Picker) {
  const { t } = useTranslation();
  const hard = isHard(v.kind);
  const error = checkRuleForm(v, null).weight;
  const check = (id: string, label: ReactNode, on: boolean, change: (on: boolean) => void) => (
    <div className="flex items-center gap-2">
      <Checkbox id={id} checked={on} onCheckedChange={(x) => change(x === true)} />
      <Label htmlFor={id}>{label}</Label>
    </div>
  );
  return (
    <div className="flex flex-col gap-3">
      {hard ? (
        <div className="flex flex-col gap-1.5">
          {check("rule-ha-may-violate", t("placementCreate.haMayViolate"), v.haMayViolate, (on) =>
            set({ ...v, haMayViolate: on }),
          )}
          <p className="text-xs text-muted-foreground">{t("placementCreate.haMayViolateHint")}</p>
        </div>
      ) : (
        <Field
          id="rule-weight"
          label={t("placementRules.weight")}
          error={error}
          help={t("placementCreate.weightHint")}
          info="placementRules.weight"
        >
          {(a11y) => (
            <Input
              id="rule-weight"
              inputMode="numeric"
              placeholder={String(DEFAULT_WEIGHT)}
              value={v.weight}
              onChange={(e) => set({ ...v, weight: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
      {check("rule-enabled", t("placementCreate.enabled"), v.enabled, (on) =>
        set({ ...v, enabled: on }),
      )}
    </div>
  );
}

function placementSpec(
  t: TFunction,
  rule: PlacementRule | null,
  seed: (ctx: Ctx) => RuleForm,
): ComposerSpec<RuleForm, Req, PlacementWorld, { name: string; spec: Spec }, RulePreview> {
  const editing = rule !== null;
  const autoName = (ctx: Ctx) => uniqueName("spread", ctx.world.taken);
  return {
    id: "placement-rule",
    title: () =>
      editing
        ? t("placementCreate.editTitle", { name: rule.name })
        : t("placementRules.createTitle"),
    initial: seed,
    cols: 3,
    panels: [
      {
        id: "name",
        title: t("common.name"),
        required: true,
        at: { col: 2, row: 1 },
        visible: () => !editing,
        summary: (v) => v.name,
        auto: (v, ctx) => (v.name === autoName(ctx) ? t("placementCreate.nameAuto") : null),
        picker: (p) => <NamePicker {...p} />,
      },
      {
        id: "vms",
        title: t("placementRules.vms"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
        filled: (v) => (v.vmBy === "tag" ? v.vmTag.trim() !== "" : names(v.vms).length > 0),
        summary: (v) => (v.vmBy === "tag" ? v.vmTag.trim() : names(v.vms).join(", ")),
        picker: (p) => <VmPicker {...p} />,
      },
      {
        id: "kind",
        title: t("placementRules.kind"),
        required: true,
        wide: true,
        at: { col: 2, row: 2 },
        summary: (v) => t(`placementRules.kinds.${v.kind}`),
        picker: ({ v, choose }) => {
          const vmRule = isVmRule(v.kind);
          return (
            <ChoiceCards
              label={t("placementRules.kind")}
              choices={[true, false].flatMap((hard) =>
                [true, false].map((join) => {
                  const kind = kindOf(vmRule, join, hard);
                  return {
                    id: kind,
                    label: t(`placementRules.kinds.${kind}`),
                    description: t(`placementCreate.kindHint.${kind}`),
                    current: v.kind === kind,
                    onChoose: () => choose({ ...v, kind }),
                  };
                }),
              )}
            />
          );
        },
      },
      {
        id: "nodes",
        title: t("placementRules.nodes"),
        wide: true,
        at: { col: 3, row: 2 },
        required: false,
        filled: (v) =>
          isVmRule(v.kind) || (v.nodeBy === "tag" ? v.nodeTag.trim() !== "" : v.nodes.length > 0),
        summary: (v) =>
          isVmRule(v.kind)
            ? t("placementCreate.nodeChoice.none")
            : v.nodeBy === "tag"
              ? v.nodeTag.trim()
              : [...v.nodes].sort().join(", "),
        picker: (p) => <NodePicker {...p} />,
      },
      {
        id: "options",
        title: t("placementCreate.options"),
        at: { col: 2, row: 3 },
        summary: (v) =>
          [
            isHard(v.kind)
              ? t(v.haMayViolate ? "placementRules.haMayViolateShort" : "placementCreate.haKeeps")
              : t("placementCreate.weightIs", { weight: v.weight.trim() || DEFAULT_WEIGHT }),
            t(v.enabled ? "placementRules.state.enabled" : "placementRules.state.disabled"),
          ].join(" · "),
        auto: (v) =>
          !isHard(v.kind) && v.weight.trim() === "" && v.enabled
            ? t("placementCreate.weightDefault")
            : null,
        picker: (p) => <OptionsPicker {...p} />,
      },
    ],
    links: [
      { from: "vms", to: "kind" },
      { from: "kind", to: "nodes" },
    ],
    problems: (v, ctx) => placementProblems(v, ctx.world),
    request: (v) =>
      editing
        ? { labels: rule.labels, spec: ruleSpecOf(v) }
        : { name: v.name, spec: ruleSpecOf(v) },
    // 도우미 초안(CX-12): 만들기 본문을 고치기 값 꼴로(이름이 없으면 기본값)
    fromRequest: (body, v) => {
      const read = ruleFormOf(body as PlacementRule);
      return { ...read, name: read.name || v.name };
    },
    submit: async (body) => {
      if (!("name" in body)) {
        await call(
          api.PUT("/placement-rules/{key}", {
            params: { path: { key: rule!.id }, header: { "If-Match": rule!.revision } },
            body,
          }),
        );
        toast.success(t("placementCreate.saved", { name: rule!.name }));
        return { name: rule!.name };
      }
      await call(api.POST("/placement-rules", { body }));
      toast.success(t("placementCreate.created", { name: body.name }));
      return { name: body.name };
    },
    // 미리보기(계획 120): 저장하지 않은 규칙을 지금 VM에 — 어기는 VM과 균형 조정기가 옮길 노드
    serverCheck: {
      body: (v) => ({ name: rule?.name ?? "", spec: ruleSpecOf(v) }),
      run: (body, signal) =>
        call(api.POST("/placement-rules/-preview", { body, signal })) as Promise<RulePreview>,
      problems: () => [],
      view: (r) => <PlacementPreview t={t} preview={r} />,
    },
    sentence: (v, ctx) => {
      const m = matched(v, ctx.world);
      return t(isVmRule(v.kind) ? "placementCreate.sentenceVm" : "placementCreate.sentenceNode", {
        kind: t(`placementRules.kinds.${v.kind}`),
        vms: m.vms,
        nodes: m.nodes,
      });
    },
    presets: editing
      ? undefined
      : [
          {
            id: "spread",
            label: t("placementCreate.preset.spread"),
            apply: (v) => ({ ...v, kind: "anti-affinity" }),
          },
          {
            id: "together",
            label: t("placementCreate.preset.together"),
            apply: (v) => ({ ...v, kind: "soft-affinity" }),
          },
        ],
  };
}

export function PlacementCreate({
  rule = null,
  start = {},
  rules,
  onClose,
}: {
  /** 고칠 규칙(없으면 만들기) */
  rule?: PlacementRule | null;
  /** `?create=1`과 함께 온 것(프리셋·비슷하게) */
  start?: CreateParams;
  rules: readonly PlacementRule[];
  onClose(): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const vms = useList("vm");
  const nodes = useList("node");
  const world = useMemo<PlacementWorld>(
    () => ({
      rule,
      taken: rules.map((r) => r.name),
      vms: (vms.data ?? []).filter((vm) => !vm.spec.template),
      // 위트니스는 VM을 돌리지 않는다
      nodes: (nodes.data ?? []).filter((n) => !n.spec.witness),
    }),
    [rule, rules, vms.data, nodes.data],
  );
  const ctx = useMemo<Ctx>(() => ({ world, perms, folder: "", ready: true }), [world, perms]);
  const [spec] = useState(() => {
    const s = placementSpec(t, rule, (c) => {
      if (rule) {
        return ruleFormOf(rule);
      }
      const source = start.from
        ? rules.find((r) => r.id === start.from || r.name === start.from)
        : undefined;
      let v = source
        ? similarRule(source, c.world.taken)
        : { ...emptyRuleForm(), name: uniqueName("spread", c.world.taken) };
      const preset = s.presets?.find((x) => x.id === start.preset);
      if (preset) {
        v = preset.apply(v, c);
      }
      return v;
    });
    return s;
  });
  return (
    <Composer
      spec={spec}
      ctx={ctx}
      as="sheet"
      edit={rule !== null}
      onClose={onClose}
      draft={start.draft}
    />
  );
}
