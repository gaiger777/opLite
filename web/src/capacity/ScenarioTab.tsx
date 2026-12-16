import { Play, RotateCcw } from "lucide-react";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { type SimulateResponse, simulate } from "@/capacity/api";
import { type StepForm, type StepKind, stepBody, stepError } from "@/capacity/model";
import { ReadinessBand, SimError } from "@/capacity/parts";
import {
  busiest,
  type ClusterFacts,
  clusterFacts,
  readinessSentence,
  resultSentences,
  SCENARIOS,
  scenarioDefaults,
  tweaks,
} from "@/capacity/scenarios";
import { StepResult, StepsEditor } from "@/capacity/SimulateTab";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { cn } from "@/lib/utils";

/**
 * 시뮬레이션 탭(계획 81 — 계획 116에서 다시 짬: "설정하는 법이 어렵다"): 쉬운 질문 카드 넷을 지금 클러스터 값으로 채워 한 번 눌러
 * 돌려 보고, 그 상황에 필요한 칸만 번호 붙인 짧은 폼(칸마다 설명·예)으로 고치고, 결과를 문장으로 읽고 "바꿔 보기"로 다시 돌린다.
 * 여러 단계를 이어 붙이는 편집기는 "고급"에 접어 둔다. 읽기 전용 — 클러스터를 바꾸지 않는다.
 */
export function SimulateTab() {
  const { t } = useTranslation();
  const nodes = useList("node");
  const vms = useList("vm");
  const facts = useMemo(
    () => clusterFacts(nodes.data ?? [], vms.data ?? []),
    [nodes.data, vms.data],
  );
  const [form, setForm] = useState<StepForm | null>(null);
  const [tried, setTried] = useState(false);
  const [busy, setBusy] = useState(false);
  const [ran, setRan] = useState<{ form: StepForm; res: SimulateResponse } | null>(null);
  const [error, setError] = useState<unknown>(null);

  async function run(next: StepForm) {
    setForm(next);
    setTried(true);
    if (stepError(next)) return;
    setBusy(true);
    setError(null);
    try {
      setRan({ form: next, res: await simulate([stepBody(next)]) });
    } catch (err) {
      setError(err);
      setRan(null);
    } finally {
      setBusy(false);
    }
  }
  const pick = (kind: StepKind) => {
    setRan(null);
    setTried(false);
    void run(scenarioDefaults(kind, facts));
  };
  const err = form && tried ? stepError(form) : undefined;

  return (
    <div className="flex flex-col gap-5">
      <p className="text-sm text-muted-foreground">{t("capacityPlan.scn.intro")}</p>
      {!form && (
        <ol data-sim-guide className="flex list-decimal flex-col gap-1 pl-5 text-sm">
          <li>{t("capacityPlan.scn.guide.pick")}</li>
          <li>{t("capacityPlan.scn.guide.read")}</li>
          <li>{t("capacityPlan.scn.guide.change")}</li>
        </ol>
      )}
      <ul
        aria-label={t("capacityPlan.scn.cards")}
        className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4"
      >
        {SCENARIOS.map((kind) => (
          <li key={kind}>
            <button
              type="button"
              data-scenario={kind}
              aria-pressed={form?.kind === kind}
              disabled={facts.hosts.length === 0 || busy}
              onClick={() => pick(kind)}
              className={cn(
                "flex h-full w-full flex-col gap-1 rounded-lg border bg-card px-4 py-3 text-left transition-colors hover:border-brand focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none disabled:opacity-50",
                form?.kind === kind && "border-brand ring-1 ring-brand",
              )}
            >
              <span className="font-medium">{t(`capacityPlan.scn.${kind}.title`)}</span>
              <span className="text-xs text-muted-foreground">
                {t(`capacityPlan.scn.${kind}.preset`, presetValues(kind, facts))}
              </span>
            </button>
          </li>
        ))}
      </ul>
      {form && (
        <ScenarioForm
          form={form}
          facts={facts}
          busy={busy}
          error={err}
          onChange={setForm}
          onRun={() => void run(form)}
        />
      )}
      {/* 결과가 나오면 화면 읽기 도구에 알린다 */}
      <p role="status" className="sr-only">
        {busy ? t("capacityPlan.sim.running") : ran ? t("capacityPlan.scn.done") : ""}
      </p>
      {error != null && form && <SimError error={error} onRetry={() => void run(form)} />}
      {ran && (
        <section
          aria-labelledby="scn-result"
          aria-busy={busy}
          data-scenario-result
          className="flex flex-col gap-3 rounded-lg border px-4 py-3"
        >
          <h2 id="scn-result" className="font-medium">
            {t("capacityPlan.scn.resultTitle")}
          </h2>
          <ul className="flex flex-col gap-1 text-sm">
            {ran.res.steps.flatMap((r) =>
              resultSentences(t, r, ran.form, vms.data ?? []).map((line) => (
                <li key={line}>{line}</li>
              )),
            )}
            {readinessSentence(t, ran.res.readiness) && (
              <li className="text-muted-foreground">{readinessSentence(t, ran.res.readiness)}</li>
            )}
          </ul>
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-xs text-muted-foreground">
              {t("capacityPlan.scn.tweakLabel")}
            </span>
            {tweaks(ran.form, facts).map((tw) => (
              <Button
                key={tw.id}
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => void run(tw.form)}
              >
                <RotateCcw aria-hidden />
                {t(tw.key, tw.values)}
              </Button>
            ))}
          </div>
          <details className="text-sm">
            <summary className="cursor-pointer text-muted-foreground">
              {t("capacityPlan.scn.details")}
            </summary>
            <div className="flex flex-col gap-3 pt-3">
              {ran.res.steps.map((r, i) => (
                <StepResult key={i} result={r} />
              ))}
              {ran.res.readiness && <ReadinessBand readiness={ran.res.readiness} />}
              <p className="text-xs text-muted-foreground">{t("capacityPlan.sim.limits")}</p>
            </div>
          </details>
        </section>
      )}
      <details className="rounded-lg border px-4 py-3" data-sim-advanced>
        <summary className="cursor-pointer text-sm font-medium">
          {t("capacityPlan.scn.advanced")}
        </summary>
        <div className="pt-4">
          <StepsEditor />
        </div>
      </details>
    </div>
  );
}

/** 카드의 채운 값 설명에 넣을 값 */
function presetValues(kind: StepKind, f: ClusterFacts): Record<string, string | number> {
  const node = busiest(f);
  const vms = f.hosts[0]?.vms ?? 0;
  switch (kind) {
    case "fail":
    case "drain":
      return { node, count: vms };
    case "add_vms":
      return { count: 5, vcpus: f.vcpus, memory: f.memoryGib };
    case "add_nodes":
      return { node };
  }
}

/** 번호 붙인 칸 하나: 번호 · 질문 · 입력 · 설명(예) */
function Ask({
  n,
  id,
  label,
  hint,
  children,
}: {
  n: number;
  id: string;
  label: string;
  hint: string;
  children: React.ReactNode;
}) {
  return (
    <li className="flex gap-3">
      <span
        aria-hidden
        className="flex size-6 shrink-0 items-center justify-center rounded-full bg-muted text-xs font-medium"
      >
        {n}
      </span>
      <div className="flex min-w-0 flex-col gap-1">
        <label htmlFor={id} className="text-sm font-medium">
          {label}
        </label>
        {children}
        <p id={`${id}-hint`} className="text-xs text-muted-foreground">
          {hint}
        </p>
      </div>
    </li>
  );
}

/** 상황에 필요한 칸만 — 번호 붙인 짧은 폼 */
function ScenarioForm({
  form,
  facts,
  busy,
  error,
  onChange,
  onRun,
}: {
  form: StepForm;
  facts: ClusterFacts;
  busy: boolean;
  error: string | undefined;
  onChange(f: StepForm): void;
  onRun(): void;
}) {
  const { t } = useTranslation();
  const names = facts.hosts.map((h) => h.name);
  const nodeSelect = (id: string, value: string, set: (v: string) => void) => (
    <NativeSelect
      id={id}
      aria-describedby={`${id}-hint`}
      value={value}
      onChange={(e) => set(e.target.value)}
    >
      {!value && <NativeSelectOption value="">{t("capacityPlan.sim.pickNode")}</NativeSelectOption>}
      {facts.hosts.map((h) => (
        <NativeSelectOption key={h.name} value={h.name}>
          {t("capacityPlan.scn.nodeOption", { node: h.name, count: h.vms })}
        </NativeSelectOption>
      ))}
    </NativeSelect>
  );
  const number = (id: string, value: string, set: (v: string) => void, mode = "numeric") => (
    <Input
      id={id}
      inputMode={mode as "numeric" | "decimal"}
      className="w-24"
      aria-describedby={`${id}-hint`}
      value={value}
      onChange={(e) => set(e.target.value)}
    />
  );
  let asks: React.ReactNode;
  switch (form.kind) {
    case "fail":
      asks = (
        <Ask
          n={1}
          id="scn-node"
          label={t("capacityPlan.scn.fail.q1")}
          hint={t("capacityPlan.scn.fail.h1")}
        >
          {nodeSelect("scn-node", form.nodes[0] ?? "", (v) =>
            onChange({ ...form, nodes: v ? [v] : [], tag: "" }),
          )}
        </Ask>
      );
      break;
    case "add_vms":
      asks = (
        <>
          <Ask
            n={1}
            id="scn-count"
            label={t("capacityPlan.scn.add_vms.q1")}
            hint={t("capacityPlan.scn.add_vms.h1")}
          >
            {number("scn-count", form.count, (count) => onChange({ ...form, count }))}
          </Ask>
          <Ask
            n={2}
            id="scn-vcpus"
            label={t("capacityPlan.scn.add_vms.q2")}
            hint={t("capacityPlan.scn.add_vms.h2", { vcpus: facts.vcpus })}
          >
            {number("scn-vcpus", form.vcpus, (vcpus) => onChange({ ...form, vcpus }))}
          </Ask>
          <Ask
            n={3}
            id="scn-mem"
            label={t("capacityPlan.scn.add_vms.q3")}
            hint={t("capacityPlan.scn.add_vms.h3", { memory: facts.memoryGib })}
          >
            {number(
              "scn-mem",
              form.memoryGib,
              (memoryGib) => onChange({ ...form, memoryGib }),
              "decimal",
            )}
          </Ask>
          <li className="flex gap-3">
            <span
              aria-hidden
              className="flex size-6 shrink-0 items-center justify-center rounded-full bg-muted text-xs font-medium"
            >
              4
            </span>
            <div className="flex flex-col gap-1">
              <label className="flex items-center gap-2 text-sm font-medium">
                <Checkbox
                  checked={form.ha !== ""}
                  aria-describedby="scn-ha-hint"
                  onCheckedChange={(on) => onChange({ ...form, ha: on === true ? "*" : "" })}
                />
                {t("capacityPlan.scn.add_vms.q4")}
              </label>
              <p id="scn-ha-hint" className="text-xs text-muted-foreground">
                {t("capacityPlan.scn.add_vms.h4")}
              </p>
            </div>
          </li>
        </>
      );
      break;
    case "add_nodes":
      asks = (
        <>
          <Ask
            n={1}
            id="scn-like"
            label={t("capacityPlan.scn.add_nodes.q1")}
            hint={t("capacityPlan.scn.add_nodes.h1")}
          >
            {nodeSelect("scn-like", form.like, (like) => onChange({ ...form, like }))}
          </Ask>
          <Ask
            n={2}
            id="scn-nodes"
            label={t("capacityPlan.scn.add_nodes.q2")}
            hint={t("capacityPlan.scn.add_nodes.h2")}
          >
            {number("scn-nodes", form.count, (count) => onChange({ ...form, count }))}
          </Ask>
        </>
      );
      break;
    case "drain":
      asks = (
        <Ask
          n={1}
          id="scn-drain"
          label={t("capacityPlan.scn.drain.q1")}
          hint={t("capacityPlan.scn.drain.h1")}
        >
          {nodeSelect("scn-drain", form.node, (node) => onChange({ ...form, node }))}
        </Ask>
      );
      break;
  }
  return (
    <form
      aria-label={t(`capacityPlan.scn.${form.kind}.title`)}
      data-scenario-form={form.kind}
      className="flex flex-col gap-4 rounded-lg border bg-muted/30 px-4 py-3"
      onSubmit={(e) => {
        e.preventDefault();
        onRun();
      }}
    >
      <ol className="flex flex-col gap-3">{asks}</ol>
      {names.length === 0 && (
        <p className="text-sm text-muted-foreground">{t("capacityPlan.scn.noNodes")}</p>
      )}
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {t(error)}
        </p>
      )}
      <div>
        <Button type="submit" disabled={busy}>
          <Play aria-hidden />
          {busy ? t("capacityPlan.sim.running") : t("capacityPlan.scn.runAgain")}
        </Button>
      </div>
    </form>
  );
}
