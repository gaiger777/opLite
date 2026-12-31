import { useQuery, useQueryClient } from "@tanstack/react-query";
import { FileUp, ListPlus } from "lucide-react";
import { useDeferredValue, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import { Field } from "@/components/Field";
import { focusFirstInput, useFormSubmit } from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  applyPlan,
  type ApplySet,
  blocked,
  type Manifest,
  noop,
  planApply,
  refreshApplySets,
  replanNeeded,
  useApplySets,
} from "@/declarative/api";
import { manifestKind } from "@/declarative/compare";
import {
  appendText,
  declaredDocuments,
  docKey,
  filesText,
  MAX_FILE_BYTES,
  withoutOwner,
} from "@/declarative/documents";
import { LivePicker, useLiveDocuments } from "@/declarative/LivePicker";
import { PlanTable } from "@/declarative/PlanTable";
import { readYaml, YamlProblem } from "@/declarative/readYaml";
import { toYaml } from "@/declarative/toYaml";
import { YamlEditor } from "@/declarative/YamlEditor";
import { refreshHistory } from "@/history/api";
import { kindName } from "@/history/describe";
import { onlyManagedElsewhere } from "@/history/RestoreDialog";
import { errorMessage } from "@/i18n/errors";
import { validName } from "@/lib/validName";
import { trackTask } from "@/tasks/tasks";

type Step = "write" | "pick" | "review";

/** 창마다 다른 번호(계획 질의의 열쇠 — 앞 창에서 끝나지 않은 계획을 다음 창이 쓰지 않게) */
let opened = 0;

function Option({
  id,
  checked,
  onChange,
  label,
  hint,
}: {
  id: string;
  checked: boolean;
  onChange(on: boolean): void;
  label: string;
  hint: string;
}) {
  return (
    <div className="flex items-start gap-2 text-sm">
      <Checkbox
        id={id}
        className="mt-0.5"
        checked={checked}
        aria-describedby={`${id}-hint`}
        onCheckedChange={(v) => onChange(v === true)}
      />
      <div className="flex min-w-0 flex-col gap-0.5">
        <Label htmlFor={id}>{label}</Label>
        <p id={`${id}-hint`} className="text-xs text-muted-foreground">
          {hint}
        </p>
      </div>
    </div>
  );
}

/**
 * YAML을 화면에서 적용한다(사용자 2026-12-31 — 명령 대신 화면에서). ① 작성: 파일을 열거나, 현재 설정에서 골라 불러오거나, 직접
 * 쓴다. ② 변경 내용 확인: 서버가 계획만 세워(`dry_run`) 추가·변경·삭제를 보인다. ③ 적용: 그 계획을 그대로 적용한다(그사이 바뀌었으면
 * 다시 세운다). `set`을 주면 그 세트의 파일 값을 고치고, `restore`면 파일 값 그대로 ②에서 시작한다(파일 값으로 복원).
 */
export function ApplyYamlDialog({
  set,
  restore = false,
  onClose,
}: {
  set?: ApplySet;
  restore?: boolean;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  const files = useRef<HTMLInputElement>(null);
  const [session] = useState(() => ++opened);
  // 연 때의 파일 값(여는 동안 목록이 새로 와도 고치던 것의 기준이 바뀌지 않게)
  const [saved] = useState(() => (set ? declaredDocuments(set) : []));
  const [initial] = useState(() => (saved.length > 0 ? toYaml(saved) : ""));
  const [step, setStep] = useState<Step>(restore ? "review" : "write");
  const [name, setName] = useState(set?.name ?? "");
  const [text, setText] = useState(initial);
  const [secrets, setSecrets] = useState<Record<string, string>>({});
  const [tried, setTried] = useState(false);
  const [fileError, setFileError] = useState<string | null>(null);
  const [chosen, setChosen] = useState<ReadonlySet<string>>(new Set());
  // 보낼 문서(②에 들어올 때 정한다)와 그 차례(계획 질의의 열쇠 — 비밀이 든 문서를 열쇠에 넣지 않는다)
  const [documents, setDocuments] = useState<Manifest[]>(restore ? saved : []);
  const [round, setRound] = useState(0);
  const [prune, setPrune] = useState(false);
  const [pruneData, setPruneData] = useState(false);
  const [force, setForce] = useState(false);
  const live = useLiveDocuments(step === "pick");
  const sets = useApplySets();
  // 새 세트에 이미 있는 이름을 쓰면 그 세트에 적용한다(다른 세트를 새로 만들지 않는다).
  const target = set ?? sets.data?.find((s) => s.name === name);

  // 입력을 멈춘 뒤에 읽는다(긴 글에서도 글자가 밀리지 않게).
  const deferred = useDeferredValue(text);
  const read = useMemo(() => {
    try {
      return { ...readYaml(deferred, secrets), problem: undefined };
    } catch (err) {
      if (err instanceof YamlProblem) {
        return { documents: [], asks: [], problem: err };
      }
      throw err;
    }
  }, [deferred, secrets]);
  const taken = useMemo(() => new Set(read.documents.map(docKey)), [read]);
  const nameError = validName(name)
    ? undefined
    : `declarative.apply.${name ? "nameInvalid" : "required"}`;
  const problem = read.problem
    ? t(`declarative.apply.problem.${read.problem.code}`, read.problem.values)
    : read.documents.length === 0
      ? t("declarative.apply.problem.empty")
      : undefined;
  // 문법은 쓰는 동안 알리고, 빈 칸은 [다음]을 누른 뒤에 알린다.
  const shownProblem = read.problem ? problem : tried ? problem : undefined;

  // 세트에는 있는데 YAML에서 뺀 리소스
  const removed = (target?.status.objects ?? []).filter(
    (o) => !documents.some((d) => d.kind === manifestKind(o.kind) && d.metadata.name === o.name),
  );
  const plan = useQuery({
    queryKey: ["apply-plan", session, round, prune, pruneData, force],
    queryFn: () =>
      planApply({
        documents,
        apply_set: name,
        ...(prune && { prune: true }),
        ...(prune && pruneData && { prune_data: true }),
        ...(force && { force_conflicts: true }),
      }),
    enabled: step === "review",
    retry: false,
    gcTime: 0,
    staleTime: Infinity,
    refetchOnWindowFocus: false,
  });
  const view = step === "review" ? plan.data : undefined;

  async function open(list: readonly File[]) {
    if (list.reduce((sum, f) => sum + f.size, 0) > MAX_FILE_BYTES) {
      setFileError(t("declarative.apply.problem.tooLarge"));
      return;
    }
    try {
      const more = await filesText(list);
      setText((now) => appendText(now, more));
      setFileError(null);
    } catch (err) {
      setFileError(
        t("declarative.apply.fileFailed", {
          error: err instanceof Error ? err.message : String(err),
        }),
      );
    }
  }

  async function next(): Promise<boolean | void> {
    if (step === "pick") {
      const picked = (live.data ?? []).filter((d) => chosen.has(docKey(d))).map(withoutOwner);
      setText((now) => appendText(now, toYaml(picked)));
      setChosen(new Set());
      setStep("write");
      return false;
    }
    if (step === "write") {
      setTried(true);
      // 미뤄 둔 읽기가 아니라 지금 글을 읽는다.
      let now;
      try {
        now = readYaml(text, secrets);
      } catch (err) {
        if (err instanceof YamlProblem) {
          return false;
        }
        throw err;
      }
      if (nameError || now.documents.length === 0 || now.asks.some((a) => !secrets[a.id])) {
        return false;
      }
      setDocuments(now.documents);
      setRound((n) => n + 1);
      setPrune(false);
      setPruneData(false);
      setForce(false);
      setStep("review");
      return false;
    }
    if (!view) {
      return false;
    }
    let task;
    try {
      task = await applyPlan(view);
    } catch (err) {
      // 같은 계획으로 다시 보내면 늘 같은 오류다 — 새 계획을 세워 보이고 다시 확인하게 한다.
      if (!replanNeeded(err)) {
        throw err;
      }
      await plan.refetch();
      throw new Error(t("declarative.apply.stale"), { cause: err });
    }
    trackTask(task, t("tasks.op.apply", { target: name }));
    await Promise.all([refreshApplySets(queryClient), refreshHistory(queryClient)]);
    void navigate(`/apply-sets/${encodeURIComponent(name)}`);
  }

  const { busy, error, close, submit, guard, requestClose, discard } = useFormSubmit({
    onClose,
    onSubmit: next,
    dirty: text !== initial,
  });
  const title = restore
    ? t("declarative.apply.restoreTitle", { name })
    : set
      ? t("declarative.apply.editTitle", { name })
      : t("declarative.apply.title");
  const deletes = (view?.summary.delete ?? 0) > 0;
  const submitLabel =
    step === "pick"
      ? t("declarative.pick.add", { count: chosen.size })
      : step === "write"
        ? t("declarative.apply.next")
        : deletes
          ? t("declarative.apply.submitDelete")
          : t("declarative.apply.submit");
  const submitDisabled =
    step === "pick"
      ? chosen.size === 0
      : step === "review" && (!view || plan.isFetching || blocked(view));

  return (
    <Dialog open onOpenChange={(o) => !o && !busy && requestClose()}>
      <DialogContent
        size="xl"
        className="flex flex-col overflow-hidden"
        onOpenAutoFocus={focusFirstInput}
        onEscapeKeyDown={guard}
      >
        <form
          noValidate
          onSubmit={(e) => void submit(e)}
          className="flex min-h-0 flex-1 flex-col gap-4"
        >
          <DialogHeader>
            <DialogTitle className="break-all">{title}</DialogTitle>
            <DialogDescription>{t(`declarative.apply.hint.${step}`)}</DialogDescription>
          </DialogHeader>
          <ol className="flex flex-wrap gap-x-5 gap-y-1 text-xs text-muted-foreground">
            {(["write", "review"] as const).map((s, i) => {
              const on = s === (step === "pick" ? "write" : step);
              return (
                <li
                  key={s}
                  aria-current={on ? "step" : undefined}
                  className="flex items-center gap-1.5 aria-[current=step]:font-semibold aria-[current=step]:text-foreground"
                >
                  <span
                    className={
                      on
                        ? "flex size-5 items-center justify-center rounded-full bg-brand text-[11px] text-white"
                        : "flex size-5 items-center justify-center rounded-full border text-[11px]"
                    }
                  >
                    {i + 1}
                  </span>
                  {t(`declarative.apply.step.${s}`)}
                </li>
              );
            })}
          </ol>
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
          )}
          <div className="-mx-4 -my-1 min-h-0 flex-1 overflow-y-auto px-4 py-1">
            <fieldset disabled={busy} className="flex min-h-full min-w-0 flex-col gap-4">
              {step === "write" && (
                <>
                  {!set && (
                    <Field
                      id="set-name"
                      label={t("declarative.apply.name")}
                      help={
                        target
                          ? t("declarative.apply.nameTaken", { name })
                          : t("declarative.apply.nameHint")
                      }
                      error={tried ? nameError : undefined}
                    >
                      {(a11y) => (
                        <Input
                          id="set-name"
                          className="max-w-sm"
                          autoComplete="off"
                          value={name}
                          onChange={(e) => setName(e.target.value)}
                          {...a11y}
                        />
                      )}
                    </Field>
                  )}
                  <div className="flex flex-col gap-1.5">
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <Label htmlFor="set-yaml">{t("declarative.export.yaml")}</Label>
                      <span className="flex flex-wrap gap-2">
                        <Button
                          type="button"
                          size="sm"
                          variant="outline"
                          onClick={() => setStep("pick")}
                        >
                          <ListPlus />
                          {t("declarative.apply.fromLive")}
                        </Button>
                        <Button
                          type="button"
                          size="sm"
                          variant="outline"
                          onClick={() => files.current?.click()}
                        >
                          <FileUp />
                          {t("declarative.apply.openFiles")}
                        </Button>
                        <input
                          ref={files}
                          type="file"
                          multiple
                          hidden
                          accept=".yaml,.yml,.json"
                          aria-label={t("declarative.apply.openFiles")}
                          onChange={(e) => {
                            const list = [...(e.target.files ?? [])];
                            e.target.value = "";
                            if (list.length > 0) {
                              void open(list);
                            }
                          }}
                        />
                      </span>
                    </div>
                    <YamlEditor
                      id="set-yaml"
                      value={text}
                      errorLine={read.problem?.line}
                      onChange={(now) => {
                        setText(now);
                        setFileError(null);
                      }}
                      onFiles={(list) => void open(list)}
                      aria-describedby="set-yaml-status"
                      aria-invalid={shownProblem ? true : undefined}
                    />
                    <p id="set-yaml-status" role="status" className="text-xs">
                      {fileError || shownProblem ? (
                        <span className="text-destructive">
                          {fileError ??
                            (read.problem?.line
                              ? t("declarative.apply.atLine", {
                                  line: read.problem.line,
                                  problem: shownProblem,
                                })
                              : shownProblem)}
                        </span>
                      ) : (
                        <span className="text-muted-foreground">
                          {read.documents.length > 0
                            ? t("declarative.apply.count", { count: read.documents.length })
                            : t("declarative.apply.start")}
                        </span>
                      )}
                    </p>
                  </div>
                  {read.asks.length > 0 && (
                    <section
                      aria-labelledby="set-secrets"
                      className="flex flex-col gap-3 rounded-md border p-3"
                    >
                      <div>
                        <h3 id="set-secrets" className="text-sm font-medium">
                          {t("declarative.apply.secrets")}
                        </h3>
                        <p className="text-xs text-muted-foreground">
                          {t("declarative.apply.secretsHint")}
                        </p>
                      </div>
                      {read.asks.map((ask) => (
                        <Field
                          key={ask.id}
                          id={`secret-${ask.id}`}
                          label={`${kindName(ask.kind, t)} ${ask.name} · ${ask.path}`}
                          help={ask.from && t("declarative.apply.secretFrom", { from: ask.from })}
                          error={
                            tried && !secrets[ask.id] ? "declarative.apply.required" : undefined
                          }
                        >
                          {(a11y) => (
                            <Input
                              id={`secret-${ask.id}`}
                              type="password"
                              className="max-w-sm"
                              autoComplete="new-password"
                              value={secrets[ask.id] ?? ""}
                              onChange={(e) =>
                                setSecrets((now) => ({ ...now, [ask.id]: e.target.value }))
                              }
                              {...a11y}
                            />
                          )}
                        </Field>
                      ))}
                    </section>
                  )}
                </>
              )}
              {step === "pick" && <LivePicker chosen={chosen} onChange={setChosen} taken={taken} />}
              {step === "review" && (
                <>
                  {removed.length > 0 && (
                    <div className="flex flex-col gap-3 rounded-md border p-3">
                      <Option
                        id="apply-prune"
                        checked={prune}
                        onChange={(on) => {
                          setPrune(on);
                          setPruneData(false);
                        }}
                        label={t("declarative.apply.prune", { count: removed.length })}
                        hint={t("declarative.apply.pruneHint", {
                          names: removed
                            .slice(0, 5)
                            .map((o) => `${kindName(o.kind, t)} ${o.name}`)
                            .join(", "),
                          more: removed.length > 5 ? " …" : "",
                        })}
                      />
                      {prune && (
                        <Option
                          id="apply-prune-data"
                          checked={pruneData}
                          onChange={setPruneData}
                          label={t("declarative.apply.pruneData")}
                          hint={t("declarative.apply.pruneDataHint")}
                        />
                      )}
                    </div>
                  )}
                  {(force || (view && onlyManagedElsewhere(view))) && (
                    <div className="rounded-md border border-warning/50 bg-warning-soft p-3">
                      <Option
                        id="apply-force"
                        checked={force}
                        onChange={setForce}
                        label={t("declarative.apply.force")}
                        hint={t("declarative.apply.forceHint")}
                      />
                    </div>
                  )}
                  {plan.isError && (
                    <p role="alert" className="text-sm text-destructive">
                      {errorMessage(t, plan.error)}
                    </p>
                  )}
                  {!view && plan.isFetching && (
                    <p role="status" className="text-sm text-muted-foreground">
                      {t("declarative.apply.planning")}
                    </p>
                  )}
                  {view && (
                    <>
                      <PlanTable plan={view} />
                      {noop(view) && (
                        <p className="text-sm text-muted-foreground">
                          {t("declarative.apply.nothing")}
                        </p>
                      )}
                      {blocked(view) && (
                        <p role="alert" className="text-sm text-warning-fg">
                          {t("declarative.apply.blocked")}
                        </p>
                      )}
                    </>
                  )}
                </>
              )}
            </fieldset>
          </div>
          <DialogFooter>
            {step === "write" ? (
              <Button type="button" variant="outline" disabled={busy} onClick={close}>
                {t("common.cancel")}
              </Button>
            ) : (
              <Button
                type="button"
                variant="outline"
                disabled={busy}
                onClick={() => setStep("write")}
              >
                {t(step === "pick" ? "common.cancel" : "declarative.apply.back")}
              </Button>
            )}
            <Button
              type="submit"
              variant={deletes ? "destructive" : "default"}
              disabled={busy || submitDisabled}
            >
              {submitLabel}
            </Button>
          </DialogFooter>
        </form>
        {discard}
      </DialogContent>
    </Dialog>
  );
}
