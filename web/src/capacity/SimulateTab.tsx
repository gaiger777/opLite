import { ArrowDown, ArrowUp, Play, Plus, Terminal, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import type { Node } from "@/api/types";
import { type SimStepResult, type SimulateResponse, simulate } from "@/capacity/api";
import {
  MAX_STEPS,
  newStep,
  STEP_KINDS,
  type StepForm,
  type StepKind,
  stepBody,
  stepError,
  stepsError,
  stepsYaml,
} from "@/capacity/model";
import {
  drainBlockedReason,
  FailureResult,
  HiddenVms,
  ReadinessBand,
  SimError,
} from "@/capacity/parts";
import { InlineField } from "@/components/InlineField";
import { CopyButton } from "@/components/CopyButton";
import { useRows } from "@/components/Pager";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatBytes, formatCapacity } from "@/lib/format";

/** 단계에서 고를 수 있는 노드(위트니스 빼고, 이름 순) */
function hostNames(nodes: readonly Node[] | undefined): string[] {
  return (nodes ?? [])
    .filter((n) => !n.spec.witness)
    .map((n) => n.name)
    .sort((a, b) => a.localeCompare(b));
}

/** 단계 안의 작은 칸 하나 — 이름은 칸 안(계획 85 규칙 "한 줄·이름은 칸 안") */
function Cell({ id, label, children }: { id: string; label: string; children: React.ReactNode }) {
  return (
    <InlineField id={id} label={label}>
      {children}
    </InlineField>
  );
}

function NodeSelect({
  id,
  value,
  names,
  onChange,
}: {
  id: string;
  value: string;
  names: string[];
  onChange(v: string): void;
}) {
  const { t } = useTranslation();
  return (
    <NativeSelect id={id} value={value} onChange={(e) => onChange(e.target.value)}>
      {!value && <NativeSelectOption value="">{t("capacityPlan.sim.pickNode")}</NativeSelectOption>}
      {names.map((n) => (
        <NativeSelectOption key={n} value={n}>
          {n}
        </NativeSelectOption>
      ))}
    </NativeSelect>
  );
}

/** 단계 하나의 입력 칸 */
function StepFields({
  step,
  uid,
  onChange,
}: {
  step: StepForm;
  /** 단계의 고정 번호(순서를 바꿔도 이름표 id가 따라간다) */
  uid: number;
  onChange(s: StepForm): void;
}) {
  const { t } = useTranslation();
  const names = hostNames(useList("node").data);
  const pools = useList("storage-pool").data ?? [];
  const groups = useList("ha-group").data ?? [];
  const id = (f: string) => `sim-${uid}-${f}`;
  switch (step.kind) {
    case "fail":
      return (
        <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
          {/* 이름은 줄 안 앞에(계획 85 — 이름표를 칸 위에 두지 않는다) */}
          <fieldset className="flex min-w-0 flex-wrap items-center gap-x-4 gap-y-2">
            <legend className="float-left mr-1 text-xs text-muted-foreground">
              {t("capacityPlan.sim.failNodes")}
            </legend>
            <div className="contents">
              {names.map((n) => (
                <label key={n} className="flex items-center gap-2 text-sm">
                  <Checkbox
                    checked={step.nodes.includes(n)}
                    disabled={step.tag.trim() !== ""}
                    onCheckedChange={(on) =>
                      onChange({
                        ...step,
                        nodes: on ? [...step.nodes, n].sort() : step.nodes.filter((x) => x !== n),
                      })
                    }
                  />
                  {n}
                </label>
              ))}
            </div>
          </fieldset>
          <Cell id={id("tag")} label={t("capacityPlan.sim.failTag")}>
            <Input
              id={id("tag")}
              value={step.tag}
              placeholder="zone=rack-a"
              className="w-40"
              onChange={(e) => onChange({ ...step, tag: e.target.value })}
            />
          </Cell>
        </div>
      );
    case "add_vms":
      return (
        <div className="flex flex-wrap items-center gap-2">
          <Cell id={id("count")} label={t("capacityPlan.sim.count")}>
            <Input
              id={id("count")}
              inputMode="numeric"
              className="w-16"
              value={step.count}
              onChange={(e) => onChange({ ...step, count: e.target.value })}
            />
          </Cell>
          <Cell id={id("vcpus")} label={t("capacityPlan.sim.vcpus")}>
            <Input
              id={id("vcpus")}
              inputMode="numeric"
              className="w-16"
              value={step.vcpus}
              onChange={(e) => onChange({ ...step, vcpus: e.target.value })}
            />
          </Cell>
          <Cell id={id("mem")} label={t("capacityPlan.sim.memory")}>
            <Input
              id={id("mem")}
              inputMode="decimal"
              className="w-16"
              value={step.memoryGib}
              onChange={(e) => onChange({ ...step, memoryGib: e.target.value })}
            />
          </Cell>
          <Cell id={id("ha")} label={t("capacityPlan.sim.ha")}>
            <NativeSelect
              id={id("ha")}
              value={step.ha}
              onChange={(e) => onChange({ ...step, ha: e.target.value })}
            >
              <NativeSelectOption value="">{t("capacityPlan.sim.haOff")}</NativeSelectOption>
              <NativeSelectOption value="*">{t("capacityPlan.sim.haOn")}</NativeSelectOption>
              {groups.map((g) => (
                <NativeSelectOption key={g.id} value={g.name}>
                  {t("capacityPlan.sim.haGroup", { group: g.name })}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Cell>
          <Cell id={id("pool")} label={t("capacityPlan.sim.pool")}>
            <NativeSelect
              id={id("pool")}
              value={step.pool}
              onChange={(e) => onChange({ ...step, pool: e.target.value })}
            >
              <NativeSelectOption value="">{t("capacityPlan.sim.noDisk")}</NativeSelectOption>
              {pools.map((p) => (
                <NativeSelectOption key={p.id} value={p.name}>
                  {p.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Cell>
          <Cell id={id("disk")} label={t("capacityPlan.sim.disk")}>
            <Input
              id={id("disk")}
              inputMode="decimal"
              className="w-16"
              value={step.diskGib}
              disabled={!step.pool}
              onChange={(e) => onChange({ ...step, diskGib: e.target.value })}
            />
          </Cell>
        </div>
      );
    case "add_nodes":
      return (
        <div className="flex flex-wrap items-center gap-2">
          <Cell id={id("like")} label={t("capacityPlan.sim.like")}>
            <NodeSelect
              id={id("like")}
              value={step.like}
              names={names}
              onChange={(like) => onChange({ ...step, like })}
            />
          </Cell>
          <Cell id={id("count")} label={t("capacityPlan.sim.nodeCount")}>
            <Input
              id={id("count")}
              inputMode="numeric"
              className="w-16"
              value={step.count}
              onChange={(e) => onChange({ ...step, count: e.target.value })}
            />
          </Cell>
        </div>
      );
    case "drain":
      return (
        <div className="flex flex-wrap items-center gap-2">
          <Cell id={id("node")} label={t("capacityPlan.sim.drainNode")}>
            <NodeSelect
              id={id("node")}
              value={step.node}
              names={names}
              onChange={(node) => onChange({ ...step, node })}
            />
          </Cell>
        </div>
      );
  }
}

/** 단계 하나의 결과(자세히 — 표·목록) */
export function StepResult({ result }: { result: SimStepResult }) {
  const { t } = useTranslation();
  const moved = useRows("sim-moved", "drain" in result ? result.drain.moved : []);
  if ("fail" in result) {
    return <FailureResult failure={result.fail} />;
  }
  if ("add_nodes" in result) {
    const r = result.add_nodes;
    return (
      <div className="flex flex-col gap-1 text-sm">
        <p>
          {t("capacityPlan.result.addedNodes", {
            nodes: r.nodes.join(", "),
            cpus: r.cpus,
            memory: formatCapacity(r.memory_mib),
          })}
        </p>
        <p className="text-muted-foreground">
          {r.shared_pools.length > 0
            ? t("capacityPlan.result.sharedPools", { pools: r.shared_pools.join(", ") })
            : t("capacityPlan.result.noSharedPools")}
        </p>
      </div>
    );
  }
  if ("add_vms" in result) {
    const r = result.add_vms;
    const refused = r.refused ?? [];
    const byNode = new Map<string, number>();
    for (const p of r.placed) byNode.set(p.node_name, (byNode.get(p.node_name) ?? 0) + 1);
    return (
      <div className="flex flex-col gap-2 text-sm">
        <p>
          {t("capacityPlan.result.placed", { count: r.placed.length })}
          {byNode.size > 0 &&
            ` — ${[...byNode].map(([node, n]) => t("capacityPlan.result.onNode", { node, count: n })).join(", ")}`}
        </p>
        {refused.length > 0 && (
          <div className="flex flex-col gap-1">
            <p className="font-medium text-danger-fg">
              {t("capacityPlan.result.refused", { count: refused.length })}
            </p>
            <ul className="list-disc pl-5 text-xs">
              {refused.slice(0, 20).map((x) => (
                <li key={x.vm_name}>
                  <span className="font-medium">{x.vm_name}</span>
                  {" — "}
                  {x.reason === "ha_capacity" ? t("capacityPlan.result.haCapacity") : x.reason}
                </li>
              ))}
              {refused.length > 20 && (
                <li>{t("capacityPlan.result.more", { count: refused.length - 20 })}</li>
              )}
            </ul>
          </div>
        )}
        {(r.pools ?? []).map((p) => (
          <p key={p.pool} className={p.overflows ? "text-warning-fg" : "text-muted-foreground"}>
            {t(p.overflows ? "capacityPlan.result.poolOver" : "capacityPlan.result.pool", {
              pool: p.pool,
              provisioned: formatBytes(p.provisioned_bytes),
              total: p.total_bytes != null ? formatBytes(p.total_bytes) : "—",
            })}
          </p>
        ))}
      </div>
    );
  }
  const r = result.drain;
  const blocked = r.blocked ?? [];
  return (
    <div className="flex flex-col gap-2 text-sm">
      {r.moved.length > 0 ? (
        <Table aria-label={t("capacityPlan.result.drainTitle", { node: r.node })}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("capacityPlan.result.vm")}</TableHead>
              <TableHead>{t("capacityPlan.result.to")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {moved.rows.map((m) => (
              <TableRow key={m.vm}>
                <TableCell className="font-medium">{m.vm_name}</TableCell>
                <TableCell>{m.to_name}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      ) : (
        !r.hidden_vms && (
          <p className="text-muted-foreground">{t("capacityPlan.result.nothingToMove")}</p>
        )
      )}
      {moved.pager}
      <HiddenVms count={r.hidden_vms} className="text-muted-foreground" />
      {blocked.length > 0 && (
        <div className="flex flex-col gap-1">
          <p className="font-medium text-danger-fg">
            {t("capacityPlan.result.blocked", { count: blocked.length })}
          </p>
          <ul className="list-disc pl-5 text-xs">
            {blocked.map((x) => (
              <li key={x.vm_name}>
                <span className="font-medium">{x.vm_name}</span> — {drainBlockedReason(t, x)}
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

/** 단계 제목: "1. 노드 장애 — svc02" */
function stepTitle(
  t: (k: string, v?: Record<string, unknown>) => string,
  step: StepForm,
  i: number,
) {
  const what =
    step.kind === "fail"
      ? step.tag.trim() || step.nodes.join(", ")
      : step.kind === "add_vms"
        ? t("capacityPlan.sim.vmsSummary", { count: Number(step.count) || 0 })
        : step.kind === "add_nodes"
          ? step.like
          : step.node;
  return `${i + 1}. ${t(`capacityPlan.sim.kind.${step.kind}`)}${what ? ` — ${what}` : ""}`;
}

/** 편집 중인 단계: 고정 번호(`uid` — React key·초점)와 입력 */
interface Step {
  uid: number;
  form: StepForm;
}

/** 위·아래·빼기 뒤 초점: 그 단계의 단추, 또는 단계를 다 뺐으면 더하기 단추 */
interface Focus {
  uid: number;
  act: "up" | "down" | "remove" | "add";
}

/**
 * 여러 단계 편집기(계획 81 설계 §4 — 계획 116부터 시뮬레이션 탭의 "고급"): 단계 목록 편집(더하기 단추 넷 — 노드 장애·VM 더하기·노드 더하기·노드 비우기, 위·아래·빼기,
 * 끌어 놓기 없음 — DR 그룹 편집과 같은 방식), "돌려 보기", 단계마다 결과(옮겨 갈 곳·못 켜는 VM·넘침·남는 여유)와 끝의 N+1
 * 판정, "CLI로 보기"(같은 단계의 `orbivisorctl simulate -f` 파일). 읽기 전용 — 클러스터를 바꾸지 않는다.
 */
export function StepsEditor() {
  const { t } = useTranslation();
  const names = hostNames(useList("node").data);
  const [steps, setSteps] = useState<Step[]>([]);
  const nextUid = useRef(1);
  const listRef = useRef<HTMLOListElement>(null);
  const addRef = useRef<HTMLDivElement>(null);
  /** 위·아래·빼기 뒤 초점을 둘 곳(그린 뒤에 옮긴다) */
  const focus = useRef<Focus | null>(null);
  const [shown, setShown] = useState<string | null>(null);
  const [cli, setCli] = useState(false);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ ran: StepForm[]; res: SimulateResponse } | null>(null);
  const [error, setError] = useState<unknown>(null);

  const add = (kind: StepKind) => {
    setSteps([...steps, { uid: nextUid.current++, form: newStep(kind, names[0] ?? "") }]);
    setShown(null);
  };
  const update = (i: number, form: StepForm) =>
    setSteps(steps.map((x, j) => (j === i ? { ...x, form } : x)));
  const move = (i: number, d: -1 | 1) => {
    const next = [...steps];
    [next[i], next[i + d]] = [next[i + d]!, next[i]!];
    setSteps(next);
    // 옮긴 단계의 같은 단추에 — 끝에 닿아 그 단추가 꺼지면 반대 단추에
    const to = i + d;
    const edge = d === -1 ? to === 0 : to === next.length - 1;
    focus.current = {
      uid: steps[i]!.uid,
      act: edge ? (d === -1 ? "down" : "up") : d === -1 ? "up" : "down",
    };
  };
  const remove = (i: number) => {
    const next = steps.filter((_, j) => j !== i);
    setSteps(next);
    // 뒤 단계의 빼기 단추, 없으면 앞 단계의, 다 뺐으면 더하기 단추에
    const near = next[i] ?? next[i - 1];
    focus.current = near ? { uid: near.uid, act: "remove" } : { uid: 0, act: "add" };
  };
  // 그린 뒤마다: 옮길 초점이 있으면 옮긴다
  useEffect(() => {
    const want = focus.current;
    if (!want) return;
    focus.current = null;
    const target =
      want.act === "add"
        ? addRef.current?.querySelector<HTMLButtonElement>("button:not(:disabled)")
        : listRef.current?.querySelector<HTMLButtonElement>(
            `[data-uid="${want.uid}"] [data-act="${want.act}"]`,
          );
    target?.focus();
  });
  const forms = steps.map((s) => s.form);
  const firstError =
    forms.map((s, i) => [i, stepError(s)] as const).find(([, e]) => e) ?? undefined;
  const listError = stepsError(forms);
  const valid = !firstError && !listError;

  async function run() {
    if (!valid) {
      setShown(firstError ? firstError[1]! : listError!);
      return;
    }
    setShown(null);
    setBusy(true);
    setError(null);
    try {
      const res = await simulate(forms.map(stepBody));
      setResult({ ran: forms, res });
    } catch (err) {
      setError(err);
      setResult(null);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="flex flex-col gap-5">
      <p className="text-sm text-muted-foreground">{t("capacityPlan.sim.intro")}</p>
      <h2 id="sim-steps" className="font-medium">
        {t("capacityPlan.sim.stepsLabel")}
      </h2>
      <ol ref={listRef} className="flex flex-col gap-3" aria-labelledby="sim-steps">
        {steps.map(({ uid, form: step }, i) => {
          const err = stepError(step);
          return (
            <li
              key={uid}
              className="flex flex-col gap-3 rounded-lg border px-4 py-3"
              data-step={step.kind}
              data-uid={uid}
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <h3 className="min-w-0 text-sm font-medium break-words">{stepTitle(t, step, i)}</h3>
                <div className="flex items-center gap-1">
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    disabled={i === 0}
                    data-act="up"
                    aria-label={t("capacityPlan.sim.up", { n: i + 1 })}
                    onClick={() => move(i, -1)}
                  >
                    <ArrowUp />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    disabled={i === steps.length - 1}
                    data-act="down"
                    aria-label={t("capacityPlan.sim.down", { n: i + 1 })}
                    onClick={() => move(i, 1)}
                  >
                    <ArrowDown />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    data-act="remove"
                    aria-label={t("capacityPlan.sim.remove", { n: i + 1 })}
                    onClick={() => remove(i)}
                  >
                    <X />
                  </Button>
                </div>
              </div>
              <StepFields step={step} uid={uid} onChange={(s) => update(i, s)} />
              {shown && err && (
                <p role="alert" className="text-sm text-destructive">
                  {t(err)}
                </p>
              )}
            </li>
          );
        })}
      </ol>
      {steps.length === 0 && (
        <p className="text-sm text-muted-foreground">{t("capacityPlan.sim.empty")}</p>
      )}
      <div ref={addRef} className="flex flex-wrap gap-2">
        {STEP_KINDS.map((kind) => (
          <Button
            key={kind}
            variant="outline"
            size="sm"
            disabled={steps.length >= MAX_STEPS}
            onClick={() => add(kind)}
          >
            <Plus aria-hidden />
            {t(`capacityPlan.sim.kind.${kind}`)}
          </Button>
        ))}
      </div>
      {shown && listError && (
        <p role="alert" className="text-sm text-destructive">
          {t(listError)}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <Button disabled={busy || steps.length === 0} onClick={() => void run()}>
          <Play aria-hidden />
          {busy ? t("capacityPlan.sim.running") : t("capacityPlan.sim.run")}
        </Button>
        <Button
          variant="outline"
          disabled={steps.length === 0}
          aria-pressed={cli}
          onClick={() => setCli(!cli)}
        >
          <Terminal aria-hidden />
          {t("capacityPlan.sim.cli")}
        </Button>
      </div>
      {cli && steps.length > 0 && valid && (
        <div className="flex items-start gap-2">
          <pre className="min-w-0 flex-1 overflow-x-auto rounded-md bg-muted px-3 py-2 text-xs">
            {stepsYaml(forms.map(stepBody))}
          </pre>
          <CopyButton text={stepsYaml(forms.map(stepBody))} label={t("capacityPlan.sim.copyCli")} />
        </div>
      )}
      {cli && steps.length > 0 && !valid && (
        <p className="text-sm text-muted-foreground">{t("capacityPlan.sim.cliInvalid")}</p>
      )}
      {/* 결과가 나오면 화면 읽기 도구에 알린다(늘 있는 알림 칸이라야 바뀜을 읽는다) */}
      <p role="status" className="sr-only">
        {busy
          ? t("capacityPlan.sim.running")
          : result
            ? t("capacityPlan.sim.done", { count: result.res.steps.length })
            : ""}
      </p>
      {error != null && <SimError error={error} onRetry={() => void run()} />}
      {result && (
        <section aria-labelledby="sim-result" aria-busy={busy} className="flex flex-col gap-4">
          <h2 id="sim-result" className="font-medium">
            {t("capacityPlan.sim.resultTitle")}
          </h2>
          {result.res.steps.map((r, i) => (
            <details key={i} open className="group rounded-lg border px-4 py-3">
              <summary className="cursor-pointer text-sm font-medium">
                {stepTitle(t, result.ran[i]!, i)}
              </summary>
              <div className="pt-3">
                <StepResult result={r} />
              </div>
            </details>
          ))}
          {result.res.readiness && (
            <div className="flex flex-col gap-2">
              <h3 className="text-sm font-medium">{t("capacityPlan.sim.readinessAfter")}</h3>
              <ReadinessBand readiness={result.res.readiness} />
            </div>
          )}
          {(result.res.warnings ?? []).length > 0 || !result.res.scored ? (
            <ul className="flex list-disc flex-col gap-1 pl-5 text-xs text-muted-foreground">
              {!result.res.scored && <li>{t("capacityPlan.sim.unscored")}</li>}
              {(result.res.warnings ?? []).map((w) => (
                <li key={w}>{w}</li>
              ))}
            </ul>
          ) : null}
          <p className="text-xs text-muted-foreground">{t("capacityPlan.sim.limits")}</p>
        </section>
      )}
    </div>
  );
}
