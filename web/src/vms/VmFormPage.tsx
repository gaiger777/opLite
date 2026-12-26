import { cn } from "cn";
import { ChevronUp } from "lucide-react";
import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Link,
  useBlocker,
  useLocation,
  useNavigate,
  useParams,
  useSearchParams,
} from "react-router";

import { useList } from "@/api/live";
import { useApi } from "@/api/client";
import type { Vm } from "@/api/types";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ListPending } from "@/components/ListPending";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { HOTPLUG_ERROR_CODES, serverErrorMessage } from "@/i18n/errors";
import { errorCounts, formSteps } from "@/vms/form/steps";
import { isConflict, trackHotplug } from "@/vms/form/submit";
import { ChangeList, RunningNotes, useVmEdit } from "@/vms/form/useVmEdit";
import type { CarriedEdit } from "@/vms/detail/HardwareSheet";
import { useVmByName } from "@/vms/VmDetailPage";

// VM 만들기는 계획 77-5부터 그림 한 화면(`vmBuilder/BuilderPage`)이다. 이 폼은 고치기만 한다.
export function VmEditPage() {
  const { t } = useTranslation();
  const { name = "" } = useParams();
  const vms = useList("vm");
  const vm = useVmByName(name);
  if (vm === undefined) {
    return <ListPending error={vms.error} />;
  }
  if (vm === null) {
    return <h1 className="text-xl font-semibold">{t("vms.notFound", { name })}</h1>;
  }
  return <VmForm key={vm.id} vm={vm} />;
}

/**
 * 섹션 안의 첫 틀린 입력. `aria-invalid`를 단 입력이 먼저이고, 없으면 `Field`의 오류 문장(`{id}-error`)이
 * 가리키는 입력이다.
 */
function firstInvalid(section: HTMLElement): HTMLElement | null {
  const invalid = section.querySelector<HTMLElement>("[aria-invalid=true]");
  if (invalid) {
    return invalid;
  }
  const error = section.querySelector<HTMLElement>("[id$='-error']");
  return error ? document.getElementById(error.id.slice(0, -"-error".length)) : null;
}

/**
 * VM 고치기(계획 85-2): 구획 탭(누르면 그 구획만 보인다, 주소 `?section=`) + 아래 붙은 저장 막대("바뀐 것 n개"를 펼치면 무엇이
 * 곧바로·재시작 뒤 적용되는지). 저장 단추는 늘 보인다. 바꾼 채 떠나려 하면 묻는다.
 */
function VmForm({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const client = useApi();
  // 하드웨어 탭의 서랍에서 "편집 화면에서 이어서 고치기"로 왔으면 그 서랍의 값을 이어 받는다(이 VM의 것일 때만).
  const carried = useLocation().state as CarriedEdit | null;
  const form = useVmEdit(vm, carried?.vm === vm.id ? () => carried.values : undefined);
  const [params, setParams] = useSearchParams();
  const steps = formSteps(vm);
  const step = steps.find((s) => s === params.get("section")) ?? "general";
  const show = (next: string) =>
    setParams(
      (p) => {
        p.set("section", next);
        return p;
      },
      { replace: true },
    );
  const [failure, setFailure] = useState<{ message: string; conflict: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const [open, setOpen] = useState(false);
  const listId = useId();
  const panel = useRef<HTMLDivElement>(null);
  // 저장이 입력 오류로 막혔을 때 포커스를 줄 구획. 그 구획이 그려진 뒤(탭이 바뀐 뒤) 첫 틀린 입력으로 간다.
  const focusIn = useRef<string | null>(null);
  useEffect(() => {
    if (focusIn.current === step && panel.current) {
      focusIn.current = null;
      firstInvalid(panel.current)?.focus();
    }
  });
  // 화면을 떠나면 저장 뒤 VM 화면으로 가지 않는다.
  const abort = useRef<AbortController | null>(null);
  useEffect(() => () => abort.current?.abort(), []);
  const count = form.changes.length;
  const dirty = count > 0;
  // 바꾼 채 다른 화면으로 가면 묻는다(구획 탭은 같은 화면). 저장 중·로그인으로 보내기는 막지 않는다. 탭 닫기는 브라우저가 묻는다.
  const blocker = useBlocker(
    ({ currentLocation, nextLocation }) =>
      dirty &&
      !busy &&
      !nextLocation.pathname.startsWith("/login") &&
      currentLocation.pathname !== nextLocation.pathname,
  );
  useEffect(() => {
    if (!dirty) return;
    const warn = (e: BeforeUnloadEvent) => e.preventDefault();
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [dirty]);

  function reload() {
    form.reload();
    setFailure(null);
  }

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const found = form.check();
    if (Object.keys(found).length > 0) {
      // 오류가 있는 첫 구획을 열고 그 안의 첫 틀린 입력에 포커스를 준다(긴 폼·좁은 화면·화면 읽기 프로그램).
      const first = steps.find((s) => errorCounts(found)[s]) ?? "general";
      focusIn.current = first;
      if (first !== step) {
        show(first);
      } else if (panel.current) {
        // 오류는 `check()`가 이미 그렸다
        focusIn.current = null;
        firstInvalid(panel.current)?.focus();
      }
      return;
    }
    setBusy(true);
    setFailure(null);
    const controller = new AbortController();
    abort.current = controller;
    const { signal } = controller;
    try {
      const task = await form.send();
      // 실행 중인 VM의 하드웨어를 바꾸는 Task를 알림으로 지켜본다.
      if (task) {
        void trackHotplug(task, t("tasks.op.vm-hotplug", { target: vm.name }), client);
      }
      if (!signal.aborted) {
        void navigate(`/vms/${encodeURIComponent(vm.name)}`);
      }
    } catch (err) {
      if (signal.aborted) {
        return;
      }
      // 하드웨어를 바꾸지 못한 까닭(어느 장치를 왜)은 서버의 설명이 말한다.
      setFailure({
        message: serverErrorMessage(t, err, HOTPLUG_ERROR_CODES),
        conflict: isConflict(err),
      });
    } finally {
      if (!signal.aborted) {
        setBusy(false);
      }
    }
  }

  const counts = errorCounts(form.errors);
  return (
    <form onSubmit={submit} className="flex w-full max-w-5xl flex-col gap-4" noValidate>
      <h1 className="flex min-h-(--control-h) items-center text-[22px] leading-tight font-[650] tracking-[-0.015em]">
        {t("vmForm.editTitle", { name: vm.name })}
      </h1>
      <RunningNotes mode={form.mode} container={vm.spec.container != null} />
      <Tabs value={step} onValueChange={show}>
        <TabsList variant="line" aria-label={t("vmForm.steps")} className="border-b pb-1">
          {steps.map((s) => {
            const errors = counts[s] ?? 0;
            const changed = form.changes.some((c) => c.step === s);
            return (
              <TabsTrigger
                key={s}
                value={s}
                className={cn("flex-none px-2.5", errors > 0 && "text-danger-fg!")}
              >
                {t(`vmForm.step.${s}`)}
                {errors > 0 && ` ${t("vmForm.stepErrors", { count: errors })}`}
                {errors === 0 && changed && (
                  <>
                    <span className="sr-only">, {t("vmForm.changedHere")}</span>
                    <span
                      aria-hidden
                      title={t("vmForm.changedHere")}
                      className="size-1.5 rounded-full bg-primary"
                    />
                  </>
                )}
              </TabsTrigger>
            );
          })}
        </TabsList>
        <TabsContent value={step} ref={panel} className="pt-2">
          {/* 보내는 동안에는 고치지 못하게 한다. */}
          <fieldset disabled={busy} className="flex min-w-0 flex-col gap-4">
            {form.section(step)}
          </fieldset>
        </TabsContent>
      </Tabs>
      <div
        role="region"
        aria-label={t("vmForm.saveBar")}
        data-save-bar
        className="sticky bottom-20 z-20 flex flex-col gap-2 rounded-xl border bg-popover px-4 py-2.5 text-[13px] shadow-md md:bottom-3"
      >
        {open && dirty && (
          <ChangeList
            changes={form.changes}
            className="max-h-[max(8rem,30svh)] overflow-y-auto border-b pb-2 max-md:max-h-[25svh]"
          />
        )}
        {failure && (
          <p role="alert" className="text-sm text-destructive">
            {failure.message}
          </p>
        )}
        {/* 그 사이 설정이 다른 곳에서 바뀌었다(저장 전에도 안다 — watch) */}
        {(form.stale || failure?.conflict) && (
          <div role="status" className="flex flex-wrap items-center gap-3 text-warning-fg">
            <span>{t("vmForm.stale")}</span>
            <Button type="button" variant="outline" size="sm" onClick={reload}>
              {t("vmForm.reload")}
            </Button>
          </div>
        )}
        {form.dropped > 0 && (
          <p role="status" className="text-warning-fg">
            {t("vmForm.dropped", { count: form.dropped })}
          </p>
        )}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
          {dirty ? (
            <button
              type="button"
              id={listId}
              aria-expanded={open}
              onClick={() => setOpen((v) => !v)}
              className="flex items-center gap-1 rounded font-medium outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
            >
              <span aria-live="polite" className="tabular-nums">
                {t("vmForm.changed", { count })}
              </span>
              <ChevronUp aria-hidden className={cn("size-4", open && "rotate-180")} />
            </button>
          ) : (
            <span className="text-muted-foreground">{t("vmForm.unchanged")}</span>
          )}
          <div className="ml-auto flex shrink-0 items-center gap-2">
            <Button variant="ghost" size="sm" asChild>
              <Link to={`/vms/${encodeURIComponent(vm.name)}`}>{t("common.cancel")}</Link>
            </Button>
            <Button type="submit" size="sm" disabled={busy}>
              {t("common.save")}
            </Button>
          </div>
        </div>
      </div>
      <ConfirmDialog
        open={blocker.state === "blocked"}
        onOpenChange={(o) => {
          if (!o && blocker.state === "blocked") blocker.reset();
        }}
        title={t("vmForm.leaveTitle", { count })}
        description={t("vmForm.leaveDescription")}
        confirmLabel={t("forms.discard")}
        onConfirm={async () => blocker.proceed?.()}
      />
    </form>
  );
}
