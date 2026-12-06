import { useQuery, useQueryClient } from "@tanstack/react-query";
import { lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { emptyDraft, newVm, toSpec } from "@/dr/model";
import { errorMessage } from "@/i18n/errors";
import { formatMib } from "@/lib/format";
import type { FlowProps } from "@/migrate/flow";
import { StepForm } from "@/migrate/WizardSteps";
import { remoteVms, useRemotes } from "@/remotes/remotes";
import { validName } from "@/vms/form";
import { fleetReady } from "@/vms/migrate";

// 같은 id로 옮기기(계획 90-9)는 VM 옮기기 대화상자의 "다른 클러스터" 쪽을 그대로 연다.
const VmMigrateDialog = lazy(() =>
  import("@/vms/VmMigrateDialog").then((m) => ({ default: m.VmMigrateDialog })),
);

/** 다른 Orbivisor 원본의 단계(원본 표 `orbivisor`: 원본 · 연결 · VM 고르기 · 대상 맞추기 · 확인) */
type Step = "connect" | "vms" | "target" | "confirm";
const STEPS: readonly Step[] = ["connect", "vms", "target", "confirm"];

/**
 * 옮기는 방법(설계 §7.6): 라이브·꺼서(같은 id — 이 클러스터의 VM을 그 원격으로, 옮기기 대화상자) · DR 계획(여러 VM·차례·IP
 * 바꾸기 — 원격의 VM을 이쪽으로, 아래 단계). 같은 id로 옮기기는 이 클러스터의 `fleet-migrate`와 `vm.fleet_move`가 있을 때만 보인다.
 */
type How = "live" | "cold" | "dr";
const HOWS: readonly How[] = ["live", "cold", "dr"];

/**
 * 다른 Orbivisor 클러스터 원본(계획 76 원격·복제·DR 재사용): ① 연결한 원격 고르기 ② 그 원격의 VM 고르기(프록시로 읽음)
 * ③ 이쪽에 둘 풀·계획 이름 ④ 확인하면 그 VM들로 복구 계획(`POST /dr-plans`)을 만들고 계획 화면을 연다. 원격 복제(백업 사본)와
 * 이쪽에서 켜는 전환(계획된 이전 — 승격)은 그 화면의 단추다. 서버에 새 API는 없다.
 */
export function RemoteFlow({ onBack, onStep }: FlowProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const remotes = useRemotes();
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const localVms = useList("vm");
  const fleet = usePermissions().anywhere("vm.fleet_move") && fleetReady(nodes.data);
  const [how, setHow] = useState<How>("dr");
  const same = fleet && how !== "dr";
  const [moving, setMoving] = useState<string | null>(null);
  const [step, setStep] = useState<Step>("connect");
  const [remote, setRemote] = useState("");
  const [selected, setSelected] = useState<string[]>([]);
  const [name, setName] = useState("");
  const [pool, setPool] = useState("");
  const [errors, setErrors] = useState<Record<string, string>>({});
  const index = STEPS.indexOf(step);
  useEffect(() => onStep(index + 1), [index, onStep]);
  const vms = useQuery({
    queryKey: ["remote-vms", remote],
    queryFn: ({ signal }) => remoteVms(remote, signal),
    enabled: remote !== "" && step !== "connect" && !same,
  });

  async function submit() {
    const found: Record<string, string> = {};
    if (step === "connect" && !remote) {
      found.remote = "migrations.remote.errors.remote";
    }
    if (step === "vms" && selected.length === 0) {
      found.vms = same ? "migrations.remote.errors.vm" : "migrations.remote.errors.vms";
    }
    if (step === "target") {
      if (!validName(name)) {
        found.name = "forms.name";
      }
      if (!pool) {
        found.pool = "migrations.remote.errors.pool";
      }
    }
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    if (step === "vms" && same) {
      // 같은 id로 옮기기: 고른 VM의 옮기기 대화상자(다른 클러스터 쪽)를 연다
      setMoving(selected[0]!);
      return false;
    }
    if (step === "connect" && name === "") {
      setName(`${remote}-move`.slice(0, 63));
    }
    if (step !== "confirm") {
      setStep(STEPS[index + 1]!);
      return false;
    }
    const draft = emptyDraft();
    draft.name = name;
    draft.source = remote;
    draft.pool = pool;
    draft.groups[0]!.vms = selected.map(newVm);
    const plan = await call(
      api.POST("/dr-plans", {
        params: { query: { migrated_from: "orbivisor" } },
        body: { name, spec: toSpec(draft) },
      }),
    );
    await queryClient.invalidateQueries({ queryKey: ["dr-plans"] });
    toast.success(t("migrations.remote.created", { name: plan.name }));
    void navigate(`/dr-plans/${encodeURIComponent(plan.name)}`);
  }

  function back() {
    setErrors({});
    if (index === 0) {
      onBack();
    } else {
      setStep(STEPS[index - 1]!);
    }
  }

  const toggle = (vm: string, on: boolean) =>
    setSelected((s) => (on ? [...s, vm] : s.filter((x) => x !== vm)));
  // 같은 id로 옮길 이 클러스터의 VM: 라이브는 실행 중인 것만, 템플릿은 빼고
  const sendable = (localVms.data ?? [])
    .filter((v) => v.spec.template !== true)
    .filter((v) => how !== "live" || v.status.phase === "running")
    .sort((a, b) => a.name.localeCompare(b.name));
  const movingVm = localVms.data?.find((v) => v.name === moving);

  return (
    <StepForm
      title={t(`migrations.remote.${step}.title`)}
      description={t(`migrations.remote.${step}.description`)}
      submitLabel={
        same && step === "vms"
          ? t("migrations.remote.how.open")
          : step === "confirm"
            ? t("migrations.remote.create")
            : t("migrations.wizard.nextTo", {
                step: t(
                  `migrations.step.${step === "connect" ? "vms" : step === "vms" ? "target" : "confirm"}`,
                ),
              })
      }
      onBack={back}
      onClose={() => {}}
      onSubmit={submit}
    >
      {step === "connect" && fleet && (
        <fieldset className="flex flex-col gap-2">
          <legend className="mb-1 text-sm font-medium">{t("migrations.remote.how.label")}</legend>
          <div className="grid gap-2 md:grid-cols-3">
            {HOWS.map((h) => (
              <label
                key={h}
                className="flex items-start gap-3 rounded-lg border bg-card p-3 text-sm has-[:checked]:border-brand"
              >
                <input
                  type="radio"
                  name="migrate-how"
                  className="mt-1"
                  checked={how === h}
                  onChange={() => {
                    setHow(h);
                    setSelected([]);
                  }}
                />
                <span className="flex min-w-0 flex-col">
                  <span className="font-medium">{t(`migrations.remote.how.${h}`)}</span>
                  <span className="text-xs text-muted-foreground">
                    {t(`migrations.remote.how.${h}Hint`)}
                  </span>
                </span>
              </label>
            ))}
          </div>
        </fieldset>
      )}
      {step === "connect" &&
        (remotes.isSuccess && remotes.data.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            {t("migrations.remote.none")}{" "}
            <Link to="/fleet/connections" className="underline underline-offset-4">
              {t("nav.remotes")}
            </Link>
          </p>
        ) : (
          <fieldset
            className="flex flex-col gap-2"
            aria-describedby={errors.remote ? "remote-error" : undefined}
          >
            <legend className="mb-1 text-sm font-medium">{t("migrations.remote.pick")}</legend>
            {(remotes.data ?? []).map((r) => (
              <label
                key={r.id}
                className="flex items-start gap-3 rounded-lg border bg-card p-3 text-sm has-[:checked]:border-brand"
              >
                <input
                  type="radio"
                  name="migrate-remote"
                  className="mt-1"
                  checked={remote === r.name}
                  onChange={() => {
                    setRemote(r.name);
                    setSelected([]);
                  }}
                />
                <span className="flex min-w-0 flex-col">
                  <span className="font-medium">{r.name}</span>
                  <span className="truncate text-xs text-muted-foreground">{r.url}</span>
                  {r.status.error && (
                    <span className="text-xs break-words text-destructive">{r.status.error}</span>
                  )}
                </span>
              </label>
            ))}
            {errors.remote && (
              <p id="remote-error" role="alert" className="text-xs text-destructive">
                {t(errors.remote)}
              </p>
            )}
          </fieldset>
        ))}
      {step === "vms" && same && (
        <fieldset className="flex flex-col gap-2">
          <legend className="mb-1 text-sm font-medium">
            {t("migrations.remote.how.pick", { remote })}
          </legend>
          <p className="text-sm text-muted-foreground">
            {t("migrations.remote.how.direction", { remote })}{" "}
            <Link to="/fleet/moves" className="underline underline-offset-4">
              {t("migrations.remote.how.moves")}
            </Link>
          </p>
          {!localVms.data ? (
            <p role="status" className="text-sm text-muted-foreground">
              {t("migrations.remote.loading")}
            </p>
          ) : sendable.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("migrations.remote.how.noVms")}</p>
          ) : (
            <ul className="flex flex-col divide-y rounded-lg border bg-card">
              {sendable.map((vm) => (
                <li key={vm.id}>
                  <label className="flex items-center gap-3 px-3 py-2 text-sm">
                    <input
                      type="radio"
                      name="migrate-send"
                      checked={selected[0] === vm.name}
                      onChange={() => setSelected([vm.name])}
                    />
                    <span className="min-w-0 flex-1 truncate font-medium">{vm.name}</span>
                    <span className="text-xs text-muted-foreground">
                      {t(`vms.phase.${vm.status.phase}`, { defaultValue: vm.status.phase })}
                    </span>
                  </label>
                </li>
              ))}
            </ul>
          )}
          {errors.vms && (
            <p role="alert" className="text-xs text-destructive">
              {t(errors.vms)}
            </p>
          )}
          {movingVm && (
            <Suspense fallback={null}>
              <VmMigrateDialog
                vm={movingVm}
                initialWhere="remote"
                initialRemote={remote}
                initialMode={how === "live" ? "live" : "cold"}
                onClose={() => setMoving(null)}
              />
            </Suspense>
          )}
        </fieldset>
      )}
      {step === "vms" && !same && (
        <fieldset className="flex flex-col gap-2">
          <legend className="mb-1 text-sm font-medium">
            {t("migrations.remote.vmsOf", { remote })}
          </legend>
          {vms.isError ? (
            <p role="alert" className="text-sm text-destructive">
              {errorMessage(t, vms.error)}
            </p>
          ) : !vms.data ? (
            <p role="status" className="text-sm text-muted-foreground">
              {t("migrations.remote.loading")}
            </p>
          ) : vms.data.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("migrations.remote.noVms")}</p>
          ) : (
            <ul className="flex flex-col divide-y rounded-lg border bg-card">
              {[...vms.data]
                .sort((a, b) => a.name.localeCompare(b.name))
                .map((vm) => (
                  <li key={vm.id}>
                    <label className="flex items-center gap-3 px-3 py-2 text-sm">
                      <input
                        type="checkbox"
                        checked={selected.includes(vm.name)}
                        onChange={(e) => toggle(vm.name, e.target.checked)}
                      />
                      <span className="min-w-0 flex-1 truncate font-medium">{vm.name}</span>
                      <span className="text-xs text-muted-foreground tabular-nums">
                        {(vm.spec.cpu.sockets ?? 1) * vm.spec.cpu.cores} vCPU ·{" "}
                        {formatMib(vm.spec.memory_mib)}
                      </span>
                    </label>
                  </li>
                ))}
            </ul>
          )}
          {errors.vms && (
            <p role="alert" className="text-xs text-destructive">
              {t(errors.vms)}
            </p>
          )}
        </fieldset>
      )}
      {step === "target" && (
        <div className="grid gap-4 sm:grid-cols-2">
          <Field
            id="remote-plan-name"
            label={t("migrations.remote.planName")}
            error={errors.name}
            help={t("migrations.remote.planNameHint")}
          >
            {(a11y) => (
              <Input
                id="remote-plan-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                {...a11y}
              />
            )}
          </Field>
          <Field
            id="remote-pool"
            label={t("migrations.remote.pool")}
            error={errors.pool}
            help={t("migrations.remote.poolHint")}
          >
            {(a11y) => (
              <NativeSelect
                id="remote-pool"
                className="w-full"
                value={pool}
                onChange={(e) => setPool(e.target.value)}
                {...a11y}
              >
                <NativeSelectOption value="">{t("migrations.remote.pickPool")}</NativeSelectOption>
                {(pools.data ?? []).map((p) => (
                  <NativeSelectOption key={p.id} value={p.name}>
                    {p.name}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
        </div>
      )}
      {step === "confirm" && (
        <>
          <dl className="grid grid-cols-[max-content_1fr] gap-x-6 gap-y-1.5 text-sm">
            <dt className="text-muted-foreground">{t("migrations.remote.from")}</dt>
            <dd>{remote}</dd>
            <dt className="text-muted-foreground">{t("migrations.remote.vmsLabel")}</dt>
            <dd className="break-words">{selected.join(", ")}</dd>
            <dt className="text-muted-foreground">{t("migrations.remote.pool")}</dt>
            <dd>{pool}</dd>
            <dt className="text-muted-foreground">{t("migrations.remote.planName")}</dt>
            <dd>{name}</dd>
          </dl>
          <p className="text-sm text-muted-foreground">{t("migrations.remote.after")}</p>
        </>
      )}
    </StepForm>
  );
}
