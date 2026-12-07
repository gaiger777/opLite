// HA 검사(한 대상) 작성기 서랍(만들기 개편 CX-6, 설계 §10 줄 25): [무엇을 검사 — 역할 카드] → [검사 종류 카드] → [대상(모든 노드에
// 있는 인터페이스·공유 풀 자동)] · [이름(대상에서)] · [실패하면] · [노드별 덮기] · [기다림·켜기]. rail은 늘 서버 미리 보기(지금
// 실패하는 노드 — `POST /ha-checks/-preview`). 만들기와 고치기가 같은 작성기다(여러 조건 검사는 편집기 화면 그대로). 값 꼴·검사·
// 요청은 지금 폼 그대로(`checks.ts`의 `CheckForm`·`checkErrors`·`toSpec` — 바이트 같음, 고치기는 `PUT` + `If-Match`).
import { Plus, X } from "lucide-react";
import { useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { HaCheck, HaCheckRole } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceCards, ChoiceList, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import { takeDraft } from "@/composer/draft";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import {
  allowedActions,
  checkErrors,
  DEFAULT_GRACE_SECS,
  defaultAction,
  emptyTarget,
  interfaceNames,
  ROLES,
  sameSpec,
  sharedPools,
  type TargetForm,
  type TargetKind,
  targetKinds,
  targetText,
  toSpec,
} from "@/ha-checks/checks";
import {
  autoTarget,
  checkFrom,
  checkNodes,
  checkProblems,
  type CheckValues,
  type CheckWorld,
  commonInterfaces,
  editCheck,
  initialCheck,
  previewBody,
  previewProblems,
  type PreviewRequest,
  type PreviewResponse,
  withAutoName,
} from "@/ha-checks/create/check";
import type { CreateParams } from "@/lib/createParam";
import { settled } from "@/networks/create/common";

type Ctx = CreateCtx<CheckWorld>;
type P = PickerProps<CheckValues, CheckWorld>;
type Request =
  { name: string; spec: HaCheck["spec"] } | { labels: HaCheck["labels"]; spec: HaCheck["spec"] };

/** 인터페이스 입력이 고르는 후보 목록(`datalist`)의 id */
const IFACES = "ha-check-ifaces";

/** 작은 폼(창 안에 들고 있다가 Enter·"적용"으로 넣음) */
function Draft({
  p,
  children,
}: {
  p: P;
  children(d: CheckValues, set: (patch: Partial<CheckValues>) => void): React.ReactNode;
}) {
  const [d, setD] = useState(p.v);
  return (
    <PickerForm onApply={() => p.choose(withAutoName(d, p.ctx.world))}>
      {children(d, (patch) => setD((x) => ({ ...x, ...patch })))}
    </PickerForm>
  );
}

/** 대상 종류에 맞는 입력. `id`는 입력 id의 앞부분, `label`은 줄의 이름(노드별 덮기면 노드 이름)이다. */
function TargetFields({
  id,
  kind,
  value,
  invalid,
  pools,
  label,
  onChange,
}: {
  id: string;
  kind: TargetKind;
  value: TargetForm;
  invalid: boolean;
  pools: string[];
  label?: string;
  onChange(value: TargetForm): void;
}) {
  const { t } = useTranslation();
  const set = (part: Partial<TargetForm>) => onChange({ ...value, ...part });
  // 덮기 줄의 입력은 노드 이름을 넣어 이름 짓는다.
  const name = (key: string) =>
    label ? t("protectCreate.haChecks.ofNode", { field: t(key), node: label }) : t(key);
  const aria = invalid ? { "aria-invalid": true as const } : {};
  if (kind === "link") {
    return (
      <div className="flex flex-col gap-1.5">
        {!label && <Label htmlFor={`${id}-iface`}>{t("haChecks.iface")}</Label>}
        <Input
          id={`${id}-iface`}
          list={IFACES}
          placeholder="bond0"
          autoComplete="off"
          aria-label={label ? name("haChecks.iface") : undefined}
          value={value.iface}
          onChange={(e) => set({ iface: e.target.value })}
          {...aria}
        />
      </div>
    );
  }
  if (kind === "pool") {
    const names = value.pool && !pools.includes(value.pool) ? [...pools, value.pool] : pools;
    return (
      <div className="flex flex-col gap-1.5">
        {!label && <Label htmlFor={`${id}-pool`}>{t("haChecks.pool")}</Label>}
        <NativeSelect
          id={`${id}-pool`}
          className="w-full"
          aria-label={label ? name("haChecks.pool") : undefined}
          value={value.pool}
          onChange={(e) => set({ pool: e.target.value })}
          {...aria}
        >
          <NativeSelectOption value="">{t("haChecks.choosePool")}</NativeSelectOption>
          {names.map((p) => (
            <NativeSelectOption key={p} value={p}>
              {p}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </div>
    );
  }
  return (
    <div className="flex flex-wrap items-end gap-2">
      <div className="flex min-w-40 flex-1 flex-col gap-1.5">
        {!label && <Label htmlFor={`${id}-addresses`}>{t("haChecks.addresses")}</Label>}
        <Input
          id={`${id}-addresses`}
          placeholder="10.0.0.1, 10.0.0.2"
          autoComplete="off"
          aria-label={label ? name("haChecks.addresses") : undefined}
          value={value.addresses}
          onChange={(e) => set({ addresses: e.target.value })}
          {...aria}
        />
      </div>
      <div className="flex w-24 flex-col gap-1.5">
        {!label && <Label htmlFor={`${id}-via`}>{t("haChecks.via")}</Label>}
        <Input
          id={`${id}-via`}
          list={IFACES}
          autoComplete="off"
          aria-label={label ? name("haChecks.via") : undefined}
          value={value.via}
          onChange={(e) => set({ via: e.target.value })}
          {...aria}
        />
      </div>
      <div className="flex w-16 flex-col gap-1.5">
        {!label && <Label htmlFor={`${id}-need`}>{t("haChecks.need")}</Label>}
        <Input
          id={`${id}-need`}
          inputMode="numeric"
          placeholder="1"
          aria-label={label ? name("haChecks.need") : undefined}
          value={value.need}
          onChange={(e) => set({ need: e.target.value })}
          {...aria}
        />
      </div>
    </div>
  );
}

function Ifaces({ w }: { w: CheckWorld }) {
  return (
    <datalist id={IFACES}>
      {interfaceNames(w.nodes).map((name) => (
        <option key={name} value={name} />
      ))}
    </datalist>
  );
}

/** 대상: 링크는 모든 노드에 있는 인터페이스를 고르거나 치고, 풀은 공유 풀, 핑은 주소 */
function TargetPicker(p: P) {
  const { t } = useTranslation();
  const { v, ctx, choose } = p;
  const w = ctx.world;
  const pools = sharedPools(w.pools);
  const tried = p.tried;
  const common = v.kind === "link" ? commonInterfaces(checkNodes(w)) : [];
  const pick = (target: TargetForm) => choose(withAutoName({ ...v, target, targetAuto: false }, w));
  return (
    <div className="flex flex-col gap-3">
      {v.kind === "pool" && pools.length > 0 && (
        <ChoiceList
          label={t("haChecks.pool")}
          choices={pools.map((pool) => ({
            id: pool,
            label: pool,
            current: v.target.pool === pool,
            onChoose: () => pick({ ...emptyTarget(), pool }),
          }))}
        />
      )}
      {v.kind === "pool" && pools.length === 0 && (
        <p id="check-target-pool" role="alert" className="text-sm text-muted-foreground">
          {t("protectCreate.check.noSharedPools")}
        </p>
      )}
      {v.kind === "link" && common.length > 0 && (
        <ChoiceList
          label={t("protectCreate.check.everyNode")}
          choices={common.map((iface) => ({
            id: iface,
            label: iface,
            detail: t("protectCreate.check.onEveryNode"),
            current: v.target.iface === iface,
            onChoose: () => pick({ ...emptyTarget(), iface }),
          }))}
        />
      )}
      {v.kind !== "pool" && (
        <Draft p={p}>
          {(d, set) => {
            const error = checkErrors(d, null).target;
            const shown = tried || d.target.iface + d.target.addresses !== "" ? error : undefined;
            return (
              <>
                <Ifaces w={w} />
                <TargetFields
                  id="check-target"
                  kind={d.kind}
                  value={d.target}
                  invalid={!!shown}
                  pools={pools}
                  onChange={(target) => set({ target, targetAuto: false })}
                />
                <p className={shown ? "text-xs text-destructive" : "text-xs text-muted-foreground"}>
                  {t(shown ?? `protectCreate.haChecks.kindHint.${d.kind}`)}
                </p>
              </>
            );
          }}
        </Draft>
      )}
    </div>
  );
}

function OverridesPicker(p: P) {
  const { t } = useTranslation();
  const w = p.ctx.world;
  const nodeNames = checkNodes(w).map((n) => n.name);
  const pools = sharedPools(w.pools);
  return (
    <Draft p={p}>
      {(d, set) => {
        const errors = checkErrors(d, null);
        const used = new Set(d.overrides.map((o) => o.node));
        const free = nodeNames.filter((n) => !used.has(n));
        const rows = (overrides: CheckValues["overrides"]) => set({ overrides });
        return (
          <fieldset id="check-overrides" tabIndex={-1} className="flex flex-col gap-2 outline-none">
            <legend className="sr-only">{t("haChecks.overrides")}</legend>
            <Ifaces w={w} />
            {d.overrides.map((o, i) => (
              <div key={i} className="flex flex-col gap-1.5">
                <div className="flex items-start gap-2">
                  <NativeSelect
                    className="w-28"
                    aria-label={t("protectCreate.haChecks.overrideNode", { n: i + 1 })}
                    value={o.node}
                    onChange={(e) =>
                      rows(
                        d.overrides.map((r, j) => (j === i ? { ...r, node: e.target.value } : r)),
                      )
                    }
                  >
                    <NativeSelectOption value="">
                      {t("protectCreate.haChecks.chooseNode")}
                    </NativeSelectOption>
                    {[o.node, ...free]
                      .filter((n) => n !== "")
                      .map((n) => (
                        <NativeSelectOption key={n} value={n}>
                          {n}
                        </NativeSelectOption>
                      ))}
                  </NativeSelect>
                  <div className="min-w-0 flex-1">
                    <TargetFields
                      id={`check-override-${i}`}
                      kind={d.kind}
                      value={o.target}
                      invalid={!!errors[`override.${i}`]}
                      pools={pools}
                      label={o.node || String(i + 1)}
                      onChange={(target) =>
                        rows(d.overrides.map((r, j) => (j === i ? { ...r, target } : r)))
                      }
                    />
                  </div>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-sm"
                    aria-label={t("protectCreate.haChecks.removeOverride", {
                      node: o.node || String(i + 1),
                    })}
                    onClick={() => rows(d.overrides.filter((_, j) => j !== i))}
                  >
                    <X />
                  </Button>
                </div>
                {errors[`override.${i}`] && (
                  <p className="text-xs text-destructive">{t(errors[`override.${i}`]!)}</p>
                )}
              </div>
            ))}
            <div>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={free.length === 0}
                onClick={() =>
                  rows([...d.overrides, { node: free[0] ?? "", target: emptyTarget() }])
                }
              >
                <Plus />
                {t("protectCreate.haChecks.addOverride")}
              </Button>
            </div>
            <p className="text-xs text-muted-foreground">
              {t("protectCreate.haChecks.overridesHint")}
            </p>
          </fieldset>
        );
      }}
    </Draft>
  );
}

function OptionsPicker(p: P) {
  const { t } = useTranslation();
  return (
    <Draft p={p}>
      {(d, set) => (
        <>
          <Field
            id="check-grace"
            label={t("haChecks.graceLabel")}
            error={checkErrors(d, null).grace}
            help={t("protectCreate.haChecks.graceHint")}
            info="haChecks.grace"
          >
            {(a11y) => (
              <Input
                id="check-grace"
                inputMode="numeric"
                placeholder={String(DEFAULT_GRACE_SECS)}
                value={d.grace}
                onChange={(e) => set({ grace: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <div className="flex items-center gap-2">
            <Checkbox
              id="check-enabled"
              checked={d.enabled}
              onCheckedChange={(on) => set({ enabled: on === true })}
            />
            <Label htmlFor="check-enabled">{t("haChecks.enabledLabel")}</Label>
          </div>
        </>
      )}
    </Draft>
  );
}

function NamePicker(p: P) {
  const { t } = useTranslation();
  const [name, setName] = useState(p.v.name);
  const w = p.ctx.world;
  const error =
    p.tried || name !== ""
      ? checkErrors(
          { ...p.v, name },
          w.checks.map((c) => c.name),
        ).name
      : undefined;
  return (
    <PickerForm
      onApply={() => p.choose({ ...p.v, name, nameAuto: p.v.nameAuto && name === p.v.name })}
    >
      <Field id="check-name" label={t("common.name")} error={error} help={t("help.haChecks.name")}>
        {(a11y) => (
          <Input
            id="check-name"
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

function targetSummary(v: CheckValues): string {
  const t = v.target;
  if (
    v.kind === "link"
      ? t.iface.trim() === ""
      : v.kind === "pool"
        ? t.pool === ""
        : t.addresses.trim() === ""
  ) {
    return "";
  }
  return targetText(toSpec(v).target!);
}

export function checkSpec(
  t: TFunction,
  check: HaCheck | null,
  start: (ctx: Ctx) => CheckValues,
): ComposerSpec<CheckValues, Request, CheckWorld, PreviewRequest, PreviewResponse> {
  const editing = check !== null;
  const setRole = (v: CheckValues, role: HaCheckRole, w: CheckWorld): CheckValues => {
    // 역할이 받지 않는 대상 종류·대응은 버린다(지금 폼 규칙)
    const keep = targetKinds(role).includes(v.kind);
    const onFail = v.onFail !== "" && allowedActions(role).includes(v.onFail) ? v.onFail : "";
    if (keep) {
      return { ...v, role, onFail };
    }
    const { target, auto } = autoTarget("link", w);
    return withAutoName(
      {
        ...v,
        role,
        onFail,
        kind: "link",
        target,
        targetAuto: auto,
        overrides: v.overrides.map((o) => ({ ...o, target: emptyTarget() })),
      },
      w,
    );
  };
  const setKind = (v: CheckValues, kind: TargetKind, w: CheckWorld): CheckValues => {
    if (kind === v.kind) {
      return v;
    }
    // 덮기의 종류는 본 대상과 같아야 하므로 함께 비운다(지금 폼 규칙)
    const { target, auto } = autoTarget(kind, w);
    return withAutoName(
      {
        ...v,
        kind,
        target,
        targetAuto: auto,
        overrides: v.overrides.map((o) => ({ ...o, target: emptyTarget() })),
      },
      w,
    );
  };
  return {
    id: "ha-check",
    title: () =>
      editing
        ? t("protectCreate.haChecks.editTitle", { name: check.name })
        : t("haChecks.createTitle"),
    initial: start,
    cols: 2,
    panels: [
      {
        id: "role",
        title: t("haChecks.role"),
        required: true,
        wide: true,
        at: { col: 1, row: 1 },
        summary: (v) => t(`haChecks.roles.${v.role}`),
        picker: ({ v, ctx, choose }) => (
          <ChoiceCards
            label={t("haChecks.role")}
            choices={ROLES.map((role) => ({
              id: role,
              label: t(`haChecks.roles.${role}`),
              description: t(`protectCreate.haChecks.roleHint.${role}`),
              current: v.role === role,
              onChoose: () => choose(setRole(v, role, ctx.world)),
            }))}
          />
        ),
      },
      {
        id: "kind",
        title: t("protectCreate.haChecks.targetKind"),
        required: true,
        wide: true,
        at: { col: 2, row: 1 },
        summary: (v) => t(`protectCreate.haChecks.kinds.${v.kind}`),
        picker: ({ v, ctx, choose }) => (
          <ChoiceCards
            label={t("protectCreate.haChecks.targetKind")}
            choices={(["link", "ping", "pool"] as const).map((kind) => ({
              id: kind,
              label: t(`protectCreate.haChecks.kinds.${kind}`),
              description: t(`protectCreate.haChecks.kindHint.${kind}`),
              current: v.kind === kind,
              reason: targetKinds(v.role).includes(kind)
                ? undefined
                : t("haChecks.errors.poolRole"),
              onChoose: () => choose(setKind(v, kind, ctx.world)),
            }))}
          />
        ),
      },
      {
        id: "target",
        title: t("haChecks.target"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
        summary: targetSummary,
        auto: (v) => (v.targetAuto ? t(`protectCreate.check.targetWhy.${v.kind}`) : null),
        picker: (p) => <TargetPicker {...p} />,
      },
      {
        id: "name",
        title: t("common.name"),
        required: true,
        visible: () => !editing,
        at: { col: 2, row: 2 },
        summary: (v) => v.name,
        auto: (v) => (v.nameAuto ? t("protectCreate.check.nameWhy") : null),
        picker: (p) => <NamePicker {...p} />,
      },
      {
        id: "onFail",
        title: t("haChecks.onFail"),
        at: { col: 1, row: 3 },
        summary: (v) =>
          v.onFail
            ? t(`haChecks.actions.${v.onFail}`)
            : t("protectCreate.haChecks.defaultAction", {
                action: t(`haChecks.actions.${defaultAction(v.role)}`),
              }),
        picker: ({ v, choose }) => (
          <ChoiceList
            label={t("haChecks.onFail")}
            choices={[
              {
                id: "default",
                label: t("protectCreate.haChecks.defaultAction", {
                  action: t(`haChecks.actions.${defaultAction(v.role)}`),
                }),
                current: v.onFail === "",
                onChoose: () => choose({ ...v, onFail: "" }),
              },
              ...allowedActions(v.role).map((action) => ({
                id: action,
                label: t(`haChecks.actions.${action}`),
                current: v.onFail === action,
                onChoose: () => choose({ ...v, onFail: action }),
              })),
            ]}
          />
        ),
      },
      {
        id: "options",
        title: t("protectCreate.check.options"),
        wide: true,
        at: { col: 2, row: 3 },
        summary: (v) =>
          [
            t("haChecks.seconds", { n: Number(v.grace.trim() || DEFAULT_GRACE_SECS) }),
            v.enabled ? "" : t("haChecks.disabled"),
          ]
            .filter(Boolean)
            .join(" · "),
        picker: (p) => <OptionsPicker {...p} />,
      },
      {
        id: "overrides",
        title: t("haChecks.overrides"),
        wide: true,
        at: { col: 1, row: 4, span: editing ? 2 : 1 },
        summary: (v) =>
          v.overrides.length === 0
            ? t("protectCreate.check.noOverrides")
            : v.overrides.map((o) => o.node || "…").join(", "),
        picker: (p) => <OverridesPicker {...p} />,
      },
    ],
    links: [
      { from: "role", to: "kind" },
      { from: "kind", to: "target" },
    ],
    problems: (v, ctx) => checkProblems(v, ctx.world),
    serverCheck: {
      body: (v) => previewBody(v),
      run: (body, signal) => call(api.POST("/ha-checks/-preview", { body, signal })),
      problems: previewProblems,
      supported: (ctx) => ctx.world.preview,
    },
    request: (v) =>
      check ? { labels: check.labels, spec: toSpec(v) } : { name: v.name, spec: toSpec(v) },
    // 도우미 초안(CX-12): 만들기 본문을 고치기 값 꼴로(이름이 없으면 기본값)
    fromRequest: (body, v) => {
      const read = editCheck(body as HaCheck);
      return { ...read, name: read.name || v.name };
    },
    submit: async (body) => {
      if (check) {
        // 바꾼 것이 없으면 보내지 않는다(옛 서랍은 저장 단추를 막았다)
        if (!sameSpec(check.spec, body.spec)) {
          await call(
            api.PUT("/ha-checks/{key}", {
              params: { path: { key: check.id }, header: { "If-Match": check.revision } },
              body: body as { labels: HaCheck["labels"]; spec: HaCheck["spec"] },
            }),
          );
          toast.success(t("haChecks.saved", { name: check.name }));
        }
        return { name: check.name };
      }
      const req = body as { name: string; spec: HaCheck["spec"] };
      await call(api.POST("/ha-checks", { body: req }));
      toast.success(t("haChecks.created", { name: req.name }));
      return { name: req.name };
    },
    sentence: (v) =>
      t("protectCreate.check.sentence", {
        target: targetSummary(v) || "…",
        role: t(`haChecks.roles.${v.role}`),
        action: t(`haChecks.actions.${v.onFail || defaultAction(v.role)}`),
        secs: Number(v.grace.trim() || DEFAULT_GRACE_SECS),
      }),
  };
}

export function CheckCreate({
  check,
  checks,
  start = {},
  preview,
  onClose,
  onSaved,
}: {
  check: HaCheck | null;
  /** 있는 검사(HA 검사는 watch 종류가 아니어서 목록 화면이 읽은 것) */
  checks: readonly HaCheck[];
  start?: CreateParams;
  /** 모든 노드가 미리 보기를 안다 */
  preview: boolean;
  onClose(): void;
  onSaved(): Promise<unknown>;
}) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const ready = settled(nodes) && settled(pools);
  const world: CheckWorld = {
    checks,
    nodes: nodes.data ?? [],
    pools: pools.data ?? [],
    check,
    preview,
  };
  const ctx: Ctx = { world, perms, folder: "", ready };
  const { from, draft } = start;
  const spec = useMemo(
    () => {
      const s = checkSpec(t, check, (c) => {
        if (check) {
          return editCheck(check);
        }
        const drafted = draft ? takeDraft<Partial<CheckValues>>("ha-check", draft) : null;
        const source = from
          ? c.world.checks.find((x) => x.id === from || x.name === from)
          : undefined;
        const v = source ? checkFrom(source, c.world) : initialCheck(c.world);
        return drafted ? { ...v, ...drafted } : v;
      });
      const submit = s.submit;
      s.submit = async (body, signal) => {
        const made = await submit(body, signal);
        await onSaved();
        return made;
      };
      return s;
    },
    // 문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language, check],
  );
  if (!ready) {
    return null;
  }
  return (
    <Composer
      spec={spec}
      ctx={ctx}
      as="sheet"
      edit={check !== null}
      onClose={onClose}
      draft={draft}
    />
  );
}
