import { useQueryClient } from "@tanstack/react-query";
import { type RefObject, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { WEEK_STYLE, WeekGrid } from "@/backups/create/WeekGrid";
import { browserOffset, offsetName, parseLabels } from "@/backups/jobs";
import { CreateSheet } from "@/components/CreateSheet";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { Section } from "@/components/Section";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { MultiPick } from "@/composer/Choices";
import {
  checkForm,
  cycleDays,
  formOf,
  LEVELS,
  newForm,
  PROOFS_KEY,
  type ProofForm as Values,
  type ProofLevel,
  type RecoveryProof,
  specOf,
} from "@/recoveryProofs/proofs";

/**
 * 정기 복구 테스트의 추가·수정 서랍(계획 202): 무엇을(VM) · 언제(이 브라우저의 시간대) · 어디서(디스크 풀) · 어디까지 확인할지. 한 번에
 * 테스트할 수로 모든 VM을 기한 안에 확인할 수 없으면 저장하기 전에 알린다.
 */
export function ProofForm({
  proof,
  taken,
  returnFocus,
  onClose,
}: {
  /** 고칠 일정. 없으면 추가 */
  proof?: RecoveryProof;
  /** 다른 일정의 이름 */
  taken: readonly string[];
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const pools = useList("storage-pool");
  const vms = useList("vm");
  const [offset] = useState(browserOffset);
  const only = pools.data?.length === 1 ? pools.data[0]!.name : "";
  const [draft, setV] = useState<Values>(() => (proof ? formOf(proof, offset) : newForm("")));
  const v = { ...draft, pool: draft.pool || only };
  const set = (patch: Partial<Values>) => setV({ ...v, ...patch });
  const [errors, setErrors] = useState<Record<string, string>>({});
  const text = (key: string) => errors[key] && t(errors[key]);

  async function submit() {
    const found = checkForm(v, proof ? null : taken);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    const spec = specOf(v, offset, proof?.spec);
    if (proof) {
      await call(
        api.PUT("/recovery-proofs/{key}", {
          params: { path: { key: proof.id }, header: { "If-Match": proof.revision } },
          body: { spec, labels: proof.labels },
        }),
      );
    } else {
      await call(api.POST("/recovery-proofs", { body: { name: v.name, spec } }));
    }
    await queryClient.invalidateQueries({ queryKey: PROOFS_KEY });
  }

  const real = (vms.data ?? []).filter((vm) => !vm.spec.template);
  const labels = Object.entries(parseLabels(v.labels) ?? {});
  const count =
    v.target === "names"
      ? v.names.length
      : v.target === "all"
        ? real.length
        : labels.length === 0
          ? 0
          : real.filter((vm) => labels.every(([k, x]) => vm.labels?.[k] === x)).length;
  const cycle = cycleDays(count, Number(v.perRun) || 1, v.days.length);
  const late = cycle > Number(v.maxAgeDays);
  const number = (key: "perRun" | "maxAgeDays" | "timeoutMin" | "targetMin") => (
    <Field
      id={`proof-${key}`}
      label={t(`recoveryProofs.form.${key}`)}
      error={text(key)}
      help={t(`recoveryProofs.form.${key}Help`)}
    >
      {(a11y) => (
        <Input
          id={`proof-${key}`}
          inputMode="numeric"
          value={v[key]}
          onChange={(e) => set({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );

  return (
    <CreateSheet
      title={proof ? t("recoveryProofs.form.edit", { name: proof.name }) : t("recoveryProofs.add")}
      description={t("recoveryProofs.form.description")}
      submitLabel={t(proof ? "common.save" : "recoveryProofs.form.submit")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {!proof && (
        <Field id="proof-name" label={t("common.name")} error={text("name")}>
          {(a11y) => (
            <Input
              id="proof-name"
              autoComplete="off"
              placeholder="weekly-recovery"
              value={v.name}
              onChange={(e) => set({ name: e.target.value })}
              {...a11y}
            />
          )}
        </Field>
      )}
      <Section level={3} title={t("recoveryProofs.form.what")}>
        <Field id="proof-target" label={t("recoveryProofs.form.target")} error={text("vms")}>
          {(a11y) => (
            <NativeSelect
              id="proof-target"
              className="w-full"
              value={v.target}
              onChange={(e) => set({ target: e.target.value as Values["target"] })}
              {...a11y}
            >
              {(["all", "names", "labels"] as const).map((x) => (
                <NativeSelectOption key={x} value={x}>
                  {t(`recoveryProofs.form.targets.${x}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        {v.target === "names" && (
          <MultiPick
            label={t("recoveryProofs.vms")}
            focus={false}
            items={[...new Set([...real.map((vm) => vm.name), ...v.names])]
              .sort()
              .map((name) => ({ id: name, label: name }))}
            value={v.names}
            onChange={(names) => set({ names })}
          />
        )}
        {v.target === "labels" && (
          <Field
            id="proof-labels"
            label={t("recoveryProofs.form.labels")}
            help={t("recoveryProofs.form.labelsHelp")}
          >
            {(a11y) => (
              <Input
                id="proof-labels"
                autoComplete="off"
                placeholder="tier=prod"
                value={v.labels}
                onChange={(e) => set({ labels: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        )}
      </Section>
      <Section
        level={3}
        title={t("recoveryProofs.form.when", { zone: offsetName(offset) })}
        description={t("recoveryProofs.form.whenHint")}
      >
        <style>{WEEK_STYLE}</style>
        <WeekGrid
          id="proof-when"
          label={t("recoveryProofs.form.when", { zone: offsetName(offset) })}
          at={v.at}
          days={v.days}
          busy={[]}
          onChange={set}
        />
        <div className="grid gap-4 sm:grid-cols-2">
          {number("perRun")}
          {number("maxAgeDays")}
        </div>
        {vms.isSuccess && count > 0 && (
          <p
            role="status"
            data-late={late || undefined}
            className={late ? "text-sm text-warning-fg" : "text-sm text-muted-foreground"}
          >
            {t(late ? "recoveryProofs.form.cycleLate" : "recoveryProofs.form.cycle", {
              vms: count,
              days: cycle,
              limit: v.maxAgeDays,
            })}
          </p>
        )}
      </Section>
      <Section level={3} title={t("recoveryProofs.form.how")}>
        {!pools.isSuccess && <ListPending error={pools.error} />}
        <Field
          id="proof-pool"
          label={t("backups.diskPool")}
          error={text("pool")}
          help={t("recoveryProofs.form.poolHelp")}
        >
          {(a11y) => (
            <NativeSelect
              id="proof-pool"
              className="w-full"
              value={v.pool}
              onChange={(e) => set({ pool: e.target.value })}
              {...a11y}
            >
              <NativeSelectOption value="">{t("backups.choosePool")}</NativeSelectOption>
              {[...new Set([...(pools.data ?? []).map((p) => p.name), v.pool])]
                .filter(Boolean)
                .map((name) => (
                  <NativeSelectOption key={name} value={name}>
                    {name}
                  </NativeSelectOption>
                ))}
            </NativeSelect>
          )}
        </Field>
        <Field
          id="proof-level"
          label={t("recoveryProofs.form.level")}
          help={t(`recoveryProofs.form.levelHelp.${v.level}`)}
        >
          {(a11y) => (
            <NativeSelect
              id="proof-level"
              className="w-full"
              value={v.level}
              onChange={(e) => set({ level: e.target.value as ProofLevel })}
              {...a11y}
            >
              {LEVELS.map((level) => (
                <NativeSelectOption key={level} value={level}>
                  {t(`recoveryProofs.form.levels.${level}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
        <div className="grid gap-4 sm:grid-cols-2">
          {number("timeoutMin")}
          {number("targetMin")}
        </div>
      </Section>
    </CreateSheet>
  );
}
