// HA 검사 편집기(계획 82 §6.2·§8): 다중 조건 검사(`when`)를 경보 빌더와 같은 트리 편집기(`rules/TreeEditor`)로 만든다.
// 머리에 이름·역할·실패하면·기다릴 시간·관찰 모드, 가운데 조건 트리(HA 잎 — 네트워크·스토리지·하드웨어·전원), 오른쪽에 문장,
// 안전 검사 결과(서버 400의 가지를 카드에 빨간 테두리로), 지금 평가(`POST /ha-checks/-preview` — 바꿀 때마다 800 ms 늦춰),
// CLI로 보기. `/ha-checks/-new`·`/ha-checks/{name}`. 한 대상 검사는 목록의 빠른 대화상자가 그대로 만든다.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowLeft, ShieldAlert, ShieldCheck } from "lucide-react";
import { createContext, useContext, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate, useParams } from "react-router";
import { toast } from "sonner";

import { api, ApiError, call, NetworkError, toApiError } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { HaCheck, HaCheckAction, HaCheckRole } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { CopyButton } from "@/components/CopyButton";
import { Field } from "@/components/Field";
import { PageHeader } from "@/components/PageHeader";
import { useSideColumn } from "@/components/resize";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Switch } from "@/components/ui/switch";
import {
  allowedActions,
  AUTO_PREFIX,
  DEFAULT_GRACE_SECS,
  defaultAction,
  interfaceNames,
  MAX_GRACE_SECS,
  MIN_GRACE_SECS,
  sharedPools,
  useRuleBuilderMissing,
} from "@/ha-checks/checks";
import {
  blocksInBranch,
  describeHa,
  HA_KIND_GROUPS,
  HA_LEVELS,
  HA_LIMITS,
  HA_PARTS,
  HA_ROLES,
  type HaBlock,
  type HaLeaf,
  type HaLeafKind,
  haLeafOf,
  type HaLevel,
  type HaPart,
  haRoot,
  hasPositive,
  isDangerous,
  kindAllowed,
  leafProblem,
  roleFits,
  type SafetyError,
  safetyError,
  toWhen,
} from "@/ha-checks/haTree";
import i18n from "@/i18n";
import { errorMessage } from "@/i18n/errors";
import {
  CheckField,
  NumField,
  type Shown,
  TreeEditor,
  type TreeKit,
  truthTone,
  useTree,
} from "@/rules/TreeEditor";
import {
  type AnyLeaf,
  type Block,
  blocksInMessage,
  height,
  isGroup,
  leaves,
  newId,
  shapeProblems,
  update,
} from "@/rules/tree";
import { validName } from "@/vms/form";

type Schemas = components["schemas"];
type Spec = HaCheck["spec"];
type PreviewResponse = Schemas["HaCheckPreviewResponse"];
type PreviewNode = Schemas["HaPreviewNode"];

/** 목록과 같은 캐시 키(`HaChecksPage`) */
const CHECKS_KEY = ["ha-checks"] as const;
/** 인터페이스 입력이 고르는 후보(`datalist`) */
const IFACES = "ha-editor-ifaces";
/** 바꾼 뒤 이만큼 기다렸다 지금 평가를 묻는다 */
const PREVIEW_DEBOUNCE_MS = 800;

/** 잎 칸이 쓰는 검사 머리 값(역할)과 고를 거리(공유 풀) */
const FieldsCtx = createContext<{ role: HaCheckRole; pools: string[]; iface?: string }>({
  role: "node",
  pools: [],
});

/** `/ha-checks/-new`·`/ha-checks/{name}`: 목록·노드·풀을 읽은 뒤 편집기를 연다. */
export function HaCheckEditorPage() {
  const { t } = useTranslation();
  const { name } = useParams();
  const creating = name === undefined || name === "-new";
  const perms = usePermissions();
  const checks = useQuery({
    queryKey: CHECKS_KEY,
    queryFn: () => call(api.GET("/ha-checks")),
    select: (list) => list.items,
  });
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const feature = useRuleBuilderMissing();
  const check = creating ? null : (checks.data ?? []).find((c) => c.name === name);
  const title = creating ? t("rules.ha.newTitle") : t("rules.ha.editTitle", { name });
  const back = (
    <Button asChild variant="outline">
      <Link to="/ha-checks">
        <ArrowLeft />
        {t("rules.ha.back")}
      </Link>
    </Button>
  );
  if (!checks.isSuccess || !nodes.isSuccess || !pools.isSuccess) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader id="ha-editor-title" title={title} actions={back} />
        <p className="text-sm text-muted-foreground">
          {checks.error || nodes.error || pools.error
            ? errorMessage(t, checks.error ?? nodes.error ?? pools.error)
            : t("common.loading")}
        </p>
      </div>
    );
  }
  const problem = !perms.can("write", "ha-check")
    ? t("rules.ha.noPermission")
    : !feature.ready
      ? t("rules.ha.oldNodes", { nodes: feature.old.join(", ") })
      : check === undefined
        ? t("rules.ha.notFound", { name })
        : null;
  if (problem) {
    return (
      <div className="flex flex-col gap-4">
        <PageHeader id="ha-editor-title" title={title} actions={back} />
        <p className="text-sm break-keep text-muted-foreground">{problem}</p>
      </div>
    );
  }
  return (
    <Editor
      key={check?.id ?? "new"}
      check={check ?? null}
      taken={checks.data.map((c) => c.name)}
      title={title}
    />
  );
}

/** 검사 머리의 값(숫자도 입력 그대로) */
interface Head {
  name: string;
  role: HaCheckRole;
  action: HaCheckAction;
  grace: string;
  /** 고르지 않았으면 null — 새 검사는 위험 대응일 때 켠 채로 둔다(§8.3 6) */
  observe: boolean | null;
  enabled: boolean;
}

function headOf(check: HaCheck | null): Head {
  if (!check) {
    return {
      name: "",
      role: "node",
      action: "warn",
      grace: "",
      observe: null,
      enabled: true,
    };
  }
  const s = check.spec;
  return {
    name: check.name,
    role: s.role,
    action: s.on_fail ?? defaultAction(s.role),
    grace: String(s.grace_secs ?? DEFAULT_GRACE_SECS),
    observe: s.observe ?? false,
    enabled: s.enabled ?? true,
  };
}

function Editor({
  check,
  taken,
  title,
}: {
  check: HaCheck | null;
  taken: string[];
  title: string;
}) {
  const { t } = useTranslation();
  const side = useSideColumn("haCheck", { gap: 16, className: "hidden lg:flex" });
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const nodes = useList("node").data ?? [];
  const pools = sharedPools(useList("storage-pool").data ?? []);
  const ifaces = interfaceNames(nodes);
  const firstIface = ifaces[0];
  const [head, setHead] = useState<Head>(() => headOf(check));
  const [root, setRoot] = useState<HaBlock>(() =>
    haRoot(check?.spec.when, haLeafOf("link", { iface: firstIface })),
  );
  const [bad, setBad] = useState<string[]>([]);
  const [nameError, setNameError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  // 지금 평가: 서버 결과와 안전 검사(400) 결과, 카드에 붙일 노드
  const [result, setResult] = useState<PreviewResponse | null>(null);
  const [safety, setSafety] = useState<SafetyError | null>(null);
  const [picked, setPicked] = useState<string | null>(null);
  const change = (part: Partial<Head>) => setHead((h) => ({ ...h, ...part }));
  const observe = head.observe ?? (check === null && isDangerous(head.action));

  const kit = haKit(firstIface);

  const graceText = head.grace.trim();
  const grace = graceText === "" ? DEFAULT_GRACE_SECS : Number(graceText);
  const graceOk =
    graceText === "" ||
    (/^\d+$/.test(graceText) && grace >= MIN_GRACE_SECS && grace <= MAX_GRACE_SECS);
  const treeOk =
    leaves(root).length > 0 &&
    shapeProblems(root, HA_LIMITS).size === 0 &&
    leaves(root).every((b) => isGroup(b.cond) || leafProblem(b.cond) === undefined) &&
    bad.length === 0;
  const positive = hasPositive(root);
  const spec: Spec | null =
    treeOk && graceOk && positive
      ? {
          role: head.role,
          on_fail: head.action,
          grace_secs: grace,
          when: toWhen(root),
          ...(observe && { observe: true }),
          enabled: head.enabled,
        }
      : null;

  // 서버 오류가 가리키는 카드(모양 오류는 경로로, 안전 오류는 가지 글의 잎 이름으로)
  const server =
    safety?.kind === "path"
      ? { ids: blocksInMessage(root, safety.message, "when", true), message: safety.message }
      : null;
  const marked = useMemo(
    () => new Set(safety?.kind === "branch" ? blocksInBranch(root, safety.names) : []),
    [root, safety],
  );
  // 고른 노드의 잎 값(깊이 우선 차례 — 서버 `leaves`와 같은 차례)
  const shown = useMemo(() => {
    const node = result?.nodes.find((n) => n.node === picked);
    const list = leaves(root);
    if (!node || node.leaves.length !== list.length) {
      return null;
    }
    return new Map<string, Shown>(
      list.map((b, i) => [b.id, { truth: node.leaves[i]!.truth, text: node.leaves[i]!.text }]),
    );
  }, [result, picked, root]);

  function setTree(next: HaBlock) {
    setPicked(null);
    setRoot(next);
  }

  function setRole(role: HaCheckRole) {
    // 역할이 받지 않는 대응은 역할의 기본으로
    const action = allowedActions(role).includes(head.action) ? head.action : defaultAction(role);
    change({ role, action });
  }

  async function save() {
    setSaveError(null);
    if (check === null) {
      const n = head.name;
      const error = !validName(n)
        ? t("forms.name")
        : n.startsWith(AUTO_PREFIX)
          ? t("haChecks.errors.reserved")
          : taken.includes(n)
            ? t("haChecks.errors.exists")
            : null;
      setNameError(error);
      if (error) {
        document.getElementById("ha-editor-name")?.focus();
        return;
      }
    }
    if (!spec) {
      setSaveError(t("rules.ha.fixFirst"));
      return;
    }
    setSaving(true);
    try {
      if (check) {
        await call(
          api.PUT("/ha-checks/{key}", {
            params: { path: { key: check.id }, header: { "If-Match": check.revision } },
            body: { labels: check.labels, spec },
          }),
        );
        toast.success(t("haChecks.saved", { name: check.name }));
      } else {
        await call(api.POST("/ha-checks", { body: { name: head.name, spec } }));
        toast.success(t("haChecks.created", { name: head.name }));
      }
      await queryClient.invalidateQueries({ queryKey: CHECKS_KEY });
      void navigate("/ha-checks");
    } catch (e) {
      if (e instanceof ApiError && e.status === 400) {
        setSafety(safetyError(e.message));
      }
      setSaveError(errorMessage(t, e));
    } finally {
      setSaving(false);
    }
  }

  const graceError = !graceOk
    ? t("haChecks.errors.grace")
    : safety?.kind === "grace"
      ? t("rules.ha.safety.grace", { min: safety.min })
      : undefined;
  const actions = (
    <div className="flex flex-wrap items-center gap-2">
      <Button asChild variant="outline">
        <Link to="/ha-checks">{t("common.cancel")}</Link>
      </Button>
      <Button disabled={saving} onClick={() => void save()}>
        {check ? t("common.save") : t("common.create")}
      </Button>
    </div>
  );

  return (
    // 한국어 문구가 낱말 가운데서 꺾이지 않게(word-break는 물려받는다)
    <div className="flex min-w-0 flex-col gap-4 break-keep">
      <PageHeader id="ha-editor-title" title={title} actions={actions} />
      <datalist id={IFACES}>
        {ifaces.map((n) => (
          <option key={n} value={n} />
        ))}
      </datalist>
      <section
        aria-label={t("rules.ha.settings")}
        className="grid min-w-0 gap-3 rounded-lg border p-3 sm:grid-cols-2 xl:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_minmax(0,1fr)_8rem]"
      >
        {check === null && (
          <Field
            id="ha-editor-name"
            label={t("common.name")}
            error={nameError ?? undefined}
            help={t("help.haChecks.name")}
          >
            {(a11y) => (
              <Input
                id="ha-editor-name"
                autoComplete="off"
                value={head.name}
                onChange={(e) => change({ name: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        )}
        <Field
          id="ha-editor-role"
          label={t("haChecks.role")}
          help={t(`rules.ha.roleHint.${head.role}`)}
        >
          {(a11y) => (
            <NativeSelect
              id="ha-editor-role"
              className="w-full"
              value={head.role}
              onChange={(e) => setRole(e.target.value as HaCheckRole)}
              {...a11y}
            >
              {HA_ROLES.map((role) => (
                <NativeSelectOption
                  key={role}
                  value={role}
                  disabled={role !== head.role && !roleFits(root, role)}
                >
                  {t(`haChecks.roles.${role}`)}
                  {role !== head.role && !roleFits(root, role) ? ` — ${t("rules.ha.noPool")}` : ""}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        <Field
          id="ha-editor-action"
          label={t("haChecks.onFail")}
          help={t(`rules.ha.actionHint.${head.action}`)}
        >
          {(a11y) => (
            <NativeSelect
              id="ha-editor-action"
              className="w-full"
              value={head.action}
              onChange={(e) => change({ action: e.target.value as HaCheckAction })}
              {...a11y}
            >
              {allowedActions(head.role).map((a) => (
                <NativeSelectOption key={a} value={a}>
                  {t(`rules.ha.actions.${a}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        <Field id="ha-editor-grace" label={t("haChecks.graceLabel")} error={graceError}>
          {(a11y) => (
            <Input
              id="ha-editor-grace"
              inputMode="numeric"
              autoComplete="off"
              placeholder={String(DEFAULT_GRACE_SECS)}
              value={head.grace}
              onChange={(e) => change({ grace: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
        <div className="flex min-w-0 flex-col gap-2 sm:col-span-2 xl:col-span-4">
          <div className="flex flex-wrap items-center gap-x-6 gap-y-2">
            <span className="inline-flex items-center gap-2">
              <Switch
                id="ha-editor-observe"
                checked={observe}
                onCheckedChange={(on) => change({ observe: on })}
                aria-describedby="ha-editor-observe-hint"
              />
              <Label htmlFor="ha-editor-observe">{t("rules.ha.observe")}</Label>
            </span>
            <span className="inline-flex items-center gap-2">
              <Checkbox
                id="ha-editor-enabled"
                checked={head.enabled}
                onCheckedChange={(on) => change({ enabled: on === true })}
              />
              <Label htmlFor="ha-editor-enabled">{t("haChecks.enabledLabel")}</Label>
            </span>
          </div>
          <p id="ha-editor-observe-hint" className="text-xs break-keep text-muted-foreground">
            {observe
              ? t("rules.ha.observeOn")
              : isDangerous(head.action)
                ? t("rules.ha.observeOffDanger")
                : t("rules.ha.observeOff")}
          </p>
        </div>
      </section>
      {saveError && (
        <p role="alert" className="text-sm break-keep text-destructive">
          {saveError}
        </p>
      )}
      <div
        className="relative grid min-w-0 gap-4 [--side:26rem] lg:grid-cols-[minmax(0,1fr)_var(--side-w,var(--side))]"
        style={side.style}
      >
        <section aria-labelledby="ha-editor-tree" className="flex min-w-0 flex-col gap-2">
          <div className="flex flex-wrap items-baseline gap-2">
            <h2 id="ha-editor-tree" className="text-base font-medium">
              {t("rules.ha.conditions")}
            </h2>
            <span className="text-xs text-muted-foreground tabular-nums">
              {t("rules.ha.count", { leaves: leaves(root).length, depth: height(root) })}
            </span>
          </div>
          <p className="text-xs break-keep text-muted-foreground">{t("rules.ha.treeHint")}</p>
          {!positive && leaves(root).length > 0 && (
            <p className="text-xs break-keep text-destructive">{t("rules.ha.noPositive")}</p>
          )}
          <FieldsCtx.Provider value={{ role: head.role, pools, iface: firstIface }}>
            <TreeEditor
              root={root}
              onRoot={setTree}
              onBad={(key, isBad) =>
                setBad((b) =>
                  isBad ? [...b.filter((k) => k !== key), key] : b.filter((k) => k !== key),
                )
              }
              server={server}
              shown={shown}
              marked={marked}
              kit={kit}
            />
          </FieldsCtx.Provider>
        </section>
        {side.edge}
        <aside aria-label={t("rules.ha.side")} className="flex min-w-0 flex-col gap-3">
          <Sentence
            root={root}
            role={head.role}
            action={head.action}
            grace={grace}
            observe={observe}
          />
          <Safety spec={spec} action={head.action} safety={safety} ready={result !== null} />
          <Preview
            spec={spec}
            name={check?.name}
            picked={picked}
            onPick={setPicked}
            onResult={(r) => {
              setResult(r);
              if (r) {
                setSafety(null);
              }
            }}
            onSafety={setSafety}
          />
          <Cli
            name={check?.name ?? head.name}
            head={head}
            grace={grace}
            observe={observe}
            expression={spec ? result?.expression : undefined}
          />
        </aside>
      </div>
    </div>
  );
}

/** HA 잎의 트리 편집기 설정(새 잎은 노드가 알린 첫 인터페이스의 링크) */
function haKit(iface: string | undefined): TreeKit {
  return {
    limits: HA_LIMITS,
    newLeaf: () => leafBlockOf(haLeafOf("link", { iface })),
    kindName: (leaf) => i18n.t(`rules.ha.kinds.${leaf.kind}`),
    groupDuration: false,
    LeafFields: HaLeafFields,
    problemOf: (leaf) => leafProblem(leaf as HaLeaf),
  };
}

function leafBlockOf(leaf: HaLeaf): Block<AnyLeaf> {
  return { id: newId(), not: false, notFor: 0, forSecs: 0, host: false, cond: leaf };
}

/** 문장으로: "bond0 링크가 끊기고, … 30초 넘게 이어지면 그 노드의 HA VM을 다른 노드에서 다시 켭니다." */
function Sentence({
  root,
  role,
  action,
  grace,
  observe,
}: {
  root: HaBlock;
  role: HaCheckRole;
  action: HaCheckAction;
  grace: number;
  observe: boolean;
}) {
  const { t } = useTranslation();
  const lines = describeHa(root, t, { role, action, grace, observe });
  return (
    <section
      aria-labelledby="ha-sentence-title"
      className="flex min-w-0 flex-col gap-1 rounded-lg border bg-muted/20 p-2.5"
    >
      <h3 id="ha-sentence-title" className="text-sm font-medium">
        {t("rules.sentence")}
      </h3>
      <div className="flex flex-col text-sm break-keep">
        {lines.map((l, i) => (
          <p key={i} style={{ paddingLeft: `${l.depth}rem` }}>
            {l.text}
          </p>
        ))}
      </div>
    </section>
  );
}

/** 안전 검사(§8.3): 위험 대응이면 가지마다 직접 증거, grace 하한 — 서버(지금 평가·저장)의 400을 사람 말로 */
function Safety({
  spec,
  action,
  safety,
  ready,
}: {
  spec: Spec | null;
  action: HaCheckAction;
  safety: SafetyError | null;
  ready: boolean;
}) {
  const { t } = useTranslation();
  const danger = isDangerous(action);
  let tone: "ok" | "bad" | "wait" = "wait";
  let text: string;
  if (safety?.kind === "branch") {
    tone = "bad";
    text = t("rules.ha.safety.branch", {
      branch: safety.branch,
      action: t(`rules.ha.actions.${action}`),
    });
  } else if (safety?.kind === "grace") {
    tone = "bad";
    text = t("rules.ha.safety.grace", { min: safety.min });
  } else if (safety) {
    tone = "bad";
    text = t("rules.ha.safety.shape", { message: safety.message });
  } else if (!spec) {
    text = t("rules.ha.fixFirst");
  } else if (!ready) {
    text = t("rules.ha.safety.checking");
  } else {
    tone = "ok";
    text = danger ? t("rules.ha.safety.okDanger") : t("rules.ha.safety.ok");
  }
  return (
    <section
      aria-labelledby="ha-safety-title"
      className="flex min-w-0 flex-col gap-1 rounded-lg border p-2.5 data-[tone=bad]:border-destructive/60 data-[tone=bad]:bg-destructive/5"
      data-tone={tone}
    >
      <h3 id="ha-safety-title" className="flex items-center gap-1.5 text-sm font-medium">
        {tone === "bad" ? (
          <ShieldAlert className="size-4 text-destructive" aria-hidden />
        ) : (
          <ShieldCheck className="size-4 text-muted-foreground" aria-hidden />
        )}
        {t("rules.ha.safety.title")}
      </h3>
      <p
        className="text-sm break-keep data-[tone=bad]:text-destructive"
        data-tone={tone}
        role={tone === "bad" ? "alert" : undefined}
      >
        {text}
      </p>
      {danger && (
        <p className="text-xs break-keep text-muted-foreground">{t("rules.ha.safety.rules")}</p>
      )}
    </section>
  );
}

/** 서버 덧말(영어) 가운데 아는 것은 번역 */
function noteText(t: (k: string) => string, note: string): string {
  if (note.startsWith("nodes measure a condition only after the check is saved")) {
    return t("rules.ha.notes.guessed");
  }
  if (note.startsWith("power_off is read by the leader")) {
    return t("rules.ha.notes.powerOff");
  }
  return note;
}

/** 지금 평가: 고칠 때마다(800 ms 늦춰, 같은 몸이면 다시 묻지 않음) 노드마다 참·거짓·모름과 리더가 할 일 */
function Preview({
  spec,
  name,
  picked,
  onPick,
  onResult,
  onSafety,
}: {
  spec: Spec | null;
  name?: string;
  picked: string | null;
  onPick(node: string | null): void;
  onResult(r: PreviewResponse | null): void;
  onSafety(s: SafetyError | null): void;
}) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<PreviewResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const sent = useRef<string | null>(null);
  const body = spec ? JSON.stringify({ spec, ...(name && { name }) }) : null;

  useEffect(() => {
    if (!body || body === sent.current) {
      return;
    }
    let live = true;
    // 보냈으나 아직 답이 없음(정리 때 버린다)
    let waiting = false;
    const timer = setTimeout(() => {
      sent.current = body;
      waiting = true;
      setBusy(true);
      void (async () => {
        try {
          const {
            data,
            error: err,
            response,
          } = await api.POST("/ha-checks/-preview", {
            body: JSON.parse(body) as Schemas["HaCheckPreviewRequest"],
          });
          if (!live) {
            return;
          }
          if (!response.ok || !data) {
            const e = toApiError(response.status, err);
            setResult(null);
            onResult(null);
            if (response.status === 400) {
              setError(null);
              onSafety(safetyError(e.message));
            } else {
              setError(errorMessage(t, e));
            }
            return;
          }
          setError(null);
          setResult(data);
          onResult(data);
        } catch (e) {
          if (live) {
            setError(errorMessage(t, e instanceof TypeError ? new NetworkError(e) : e));
          }
        } finally {
          waiting = false;
          if (live) {
            setBusy(false);
          }
        }
      })();
    }, PREVIEW_DEBOUNCE_MS);
    return () => {
      live = false;
      clearTimeout(timer);
      // 답을 기다리던 묻기를 버리면 "평가 중"이 남지 않게, 같은 몸으로 돌아오면 다시 묻게(답을 받은 몸은 그대로 둔다)
      if (waiting) {
        sent.current = null;
        setBusy(false);
      }
    };
    // onResult·onSafety·t는 그리기마다 새로 만들어지나 body가 같으면 다시 물을 까닭이 없다.
  }, [body]); // eslint-disable-line react-hooks/exhaustive-deps

  const shownResult = spec ? result : null;
  return (
    <section
      aria-labelledby="ha-preview-title"
      className="flex min-w-0 flex-col gap-2 rounded-lg border p-2.5"
    >
      <h3 id="ha-preview-title" className="text-sm font-medium">
        {t("rules.preview.title")}
      </h3>
      <p className="text-xs break-keep text-muted-foreground">
        {!spec
          ? t("rules.ha.fixFirst")
          : busy
            ? t("rules.preview.busy")
            : t("rules.ha.previewHint")}
      </p>
      {error && <p className="text-xs break-words text-destructive">{error}</p>}
      {shownResult && (
        <>
          {shownResult.nodes.length === 0 ? (
            <p className="text-xs text-muted-foreground">{t("rules.ha.noNodes")}</p>
          ) : (
            <ul aria-label={t("rules.ha.byNode")} className="flex flex-col">
              {shownResult.nodes.map((n) => (
                <NodeRow
                  key={n.node}
                  node={n}
                  picked={picked === n.node}
                  onPick={() => onPick(picked === n.node ? null : n.node)}
                />
              ))}
            </ul>
          )}
          {shownResult.notes.length > 0 && (
            <ul className="flex flex-col gap-0.5 text-xs break-keep text-muted-foreground">
              {shownResult.notes.map((note, i) => (
                <li key={i}>{noteText(t, note)}</li>
              ))}
            </ul>
          )}
        </>
      )}
    </section>
  );
}

function NodeRow({ node, picked, onPick }: { node: PreviewNode; picked: boolean; onPick(): void }) {
  const { t } = useTranslation();
  const truth = t(`rules.preview.truth.${node.truth}`);
  return (
    <li className="py-0.5">
      <button
        type="button"
        aria-pressed={picked}
        aria-label={`${t("rules.preview.result", { name: node.node, truth })} — ${t("rules.preview.show", { name: node.node })}`}
        onClick={onPick}
        className="flex w-full min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 rounded-md px-1.5 py-1 text-left text-xs outline-none hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring/50 aria-pressed:bg-brand/10"
      >
        <StatusChip tone={truthTone(node.truth)}>{truth}</StatusChip>
        <span className="font-mono">{node.node}</span>
        <span className="text-muted-foreground">{t(`rules.ha.outcome.${node.outcome}`)}</span>
        {(node.branches ?? []).length > 0 && (
          <span className="basis-full font-mono break-words text-muted-foreground">
            {t("rules.ha.branches", { branches: (node.branches ?? []).join("; ") })}
          </span>
        )}
        <span className="basis-full font-mono break-words text-muted-foreground">
          {node.leaves.map((l) => l.text).join(" · ")}
        </span>
      </button>
    </li>
  );
}

/** CLI로 보기: 같은 검사를 만드는 `orbivisorctl` 한 줄(식은 서버 `expression`) */
function Cli({
  name,
  head,
  grace,
  observe,
  expression,
}: {
  name: string;
  head: Head;
  grace: number;
  observe: boolean;
  expression?: string;
}) {
  const { t } = useTranslation();
  const line = expression
    ? [
        "orbivisorctl ha-check create",
        name || "NAME",
        `--role ${head.role}`,
        `--on-fail ${head.action.replace("_", "-")}`,
        `--grace ${grace}`,
        ...(observe ? ["--observe"] : []),
        ...(head.enabled ? [] : ["--disabled"]),
        `--when '${expression}'`,
      ].join(" ")
    : null;
  return (
    <details className="group rounded-lg border p-2.5">
      <summary className="cursor-pointer text-sm font-medium">{t("rules.ha.cli")}</summary>
      {line ? (
        <div className="mt-2 flex items-start gap-2">
          <code className="min-w-0 flex-1 rounded-md bg-muted px-2 py-1.5 font-mono text-xs break-all">
            {line}
          </code>
          <CopyButton text={line} label={t("rules.ha.copyCli")} />
        </div>
      ) : (
        <p className="mt-2 text-xs text-muted-foreground">{t("rules.ha.cliWait")}</p>
      )}
    </details>
  );
}

// ---- 잎 카드의 칸 ----

/** 글 칸(입력 그대로 두고 바꿀 때마다 알린다 — 다시 그려도 쓰던 글이 남게) */
function TextInput({
  label,
  value,
  onValue,
  placeholder,
  list,
  wide,
}: {
  label: string;
  value: string;
  onValue(text: string): void;
  placeholder?: string;
  list?: string;
  wide?: boolean;
}) {
  const [text, setText] = useState(value);
  return (
    <Input
      aria-label={label}
      autoComplete="off"
      spellCheck={false}
      placeholder={placeholder}
      list={list}
      className={wide ? "h-7 w-52 text-sm" : "h-7 w-32 text-sm"}
      value={text}
      onChange={(e) => {
        setText(e.target.value);
        onValue(e.target.value);
      }}
    />
  );
}

/** HA 잎 카드의 칸: 종류 고르기(네트워크·스토리지·하드웨어·전원 — 역할에 맞지 않는 풀은 흐리게)와 종류마다 칸 */
function HaLeafFields({ block: anyBlock, name }: { block: Block<AnyLeaf>; name: string }) {
  const { t } = useTranslation();
  const { root, setRoot } = useTree();
  const { role, pools, iface: ifaceHint } = useContext(FieldsCtx);
  const block = anyBlock as HaBlock;
  const leaf = block.cond as HaLeaf;
  const set = (next: HaLeaf) =>
    setRoot(update(root as HaBlock, block.id, (b) => ({ ...b, cond: next })) as Block<AnyLeaf>);
  const key = (field: string) => `${block.id}.${leaf.kind}.${field}`;
  return (
    <>
      <NativeSelect
        size="sm"
        aria-label={`${name} ${t("rules.kind")}`}
        value={leaf.kind}
        onChange={(e) =>
          set(haLeafOf(e.target.value as HaLeafKind, { iface: ifaceHint, pool: pools[0] }))
        }
      >
        {HA_KIND_GROUPS.map((g) => {
          const off = g.kinds.every((k) => !kindAllowed(k, role));
          return (
            <optgroup
              key={g.key}
              label={
                off
                  ? `${t(`rules.ha.groups.${g.key}`)} — ${t("rules.ha.poolRole")}`
                  : t(`rules.ha.groups.${g.key}`)
              }
            >
              {g.kinds.map((k) => (
                <NativeSelectOption
                  key={k}
                  value={k}
                  disabled={k !== leaf.kind && !kindAllowed(k, role)}
                >
                  {t(`rules.ha.kinds.${k}`)}
                </NativeSelectOption>
              ))}
            </optgroup>
          );
        })}
      </NativeSelect>
      {leaf.kind === "link" && (
        <TextInput
          key={key("iface")}
          label={`${name} ${t("haChecks.iface")}`}
          placeholder="bond0"
          list={IFACES}
          value={leaf.iface}
          onValue={(iface) => set({ ...leaf, iface: iface.trim() })}
        />
      )}
      {leaf.kind === "ping" && (
        <>
          <TextInput
            key={key("addresses")}
            wide
            label={`${name} ${t("haChecks.addresses")}`}
            placeholder="10.0.0.1, 10.0.0.2"
            value={leaf.addresses.join(", ")}
            onValue={(text) =>
              set({ ...leaf, addresses: text.split(/[\s,]+/).filter((a) => a !== "") })
            }
          />
          <span className="inline-flex items-start gap-1.5">
            <span aria-hidden className="pt-1 text-sm whitespace-nowrap text-muted-foreground">
              {t("haChecks.need")}
            </span>
            <NumField
              key={key("need")}
              id={key("need")}
              label={`${name} ${t("haChecks.need")}`}
              value={leaf.need}
              check={(n) => Number.isInteger(n) && n >= 1 && n <= 8}
              onValue={(need) => set({ ...leaf, need })}
            />
          </span>
          <TextInput
            key={key("via")}
            label={`${name} ${t("haChecks.via")}`}
            placeholder={t("rules.ha.viaPlaceholder")}
            list={IFACES}
            value={leaf.via ?? ""}
            onValue={(text) => {
              const via = text.trim();
              const rest: HaLeaf = { ...leaf };
              delete (rest as { via?: string }).via;
              set(via === "" ? rest : { ...leaf, via });
            }}
          />
        </>
      )}
      {leaf.kind === "pool" && (
        <>
          <NativeSelect
            size="sm"
            aria-label={`${name} ${t("haChecks.pool")}`}
            value={leaf.name}
            onChange={(e) => set({ ...leaf, name: e.target.value })}
          >
            <NativeSelectOption value="">{t("haChecks.choosePool")}</NativeSelectOption>
            {(leaf.name && !pools.includes(leaf.name) ? [...pools, leaf.name] : pools).map((p) => (
              <NativeSelectOption key={p} value={p}>
                {p}
              </NativeSelectOption>
            ))}
          </NativeSelect>
          <CheckField
            id={key("degraded")}
            label={t("rules.ha.degraded")}
            title={t("rules.ha.degradedHint")}
            checked={leaf.degraded === true}
            onChecked={(on) => {
              const rest = { ...leaf };
              delete rest.degraded;
              set(on ? { ...rest, degraded: true } : rest);
            }}
          />
        </>
      )}
      {leaf.kind === "cluster_link" && (
        <span className="inline-flex items-start gap-1.5">
          <span aria-hidden className="pt-1 text-sm whitespace-nowrap text-muted-foreground">
            {t("rules.ha.linkNumber")}
          </span>
          <NumField
            key={key("n")}
            id={key("n")}
            label={`${name} ${t("rules.ha.linkNumber")}`}
            value={leaf.n}
            check={(n) => Number.isInteger(n) && n >= 1 && n <= 255}
            onValue={(n) => set({ ...leaf, n })}
          />
        </span>
      )}
      {leaf.kind === "hardware" && (
        <>
          <NativeSelect
            size="sm"
            aria-label={`${name} ${t("rules.ha.part")}`}
            value={leaf.component}
            onChange={(e) => set({ ...leaf, component: e.target.value as HaPart })}
          >
            {HA_PARTS.map((p) => (
              <NativeSelectOption key={p} value={p}>
                {t(`rules.ha.parts.${p}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
          <NativeSelect
            size="sm"
            aria-label={`${name} ${t("rules.level")}`}
            value={leaf.level ?? "critical"}
            onChange={(e) => set({ ...leaf, level: e.target.value as HaLevel })}
          >
            {HA_LEVELS.map((l) => (
              <NativeSelectOption key={l} value={l}>
                {t(`rules.levels.${l}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </>
      )}
      {leaf.kind === "power_off" && (
        <span className="pt-1 text-xs break-keep text-muted-foreground">
          {t("rules.ha.powerOffHint")}
        </span>
      )}
    </>
  );
}

/** 늦게 받는 쪽(경로 `lazy`)이 쓰는 이름 */
export default HaCheckEditorPage;
