import { useQueryClient } from "@tanstack/react-query";
import { type RefObject, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { Field } from "@/components/Field";
import { CreateSheet } from "@/components/CreateSheet";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useGpuPools } from "@/gpu/api";
import { NODE_GROUPS_KEY, type NodeGroup, type NodeGroupSpec } from "@/nodeGroups/api";

type ReserveKind = "none" | "gpu" | "labels";

interface Draft {
  name: string;
  description: string;
  nodes: string[];
  selector: string;
  autoGpu: boolean;
  pool: string;
  reserve: ReserveKind;
  labels: string;
  mode: "soft" | "hard";
  weight: string;
}

/** 아끼기 기본 벌점(설계 §8.2 — soft 80) */
export const DEFAULT_WEIGHT = 80;

/** 서버 `parse_tag`와 같은 꼴: `key=value`(양쪽 비지 않음) */
export function isTag(text: string): boolean {
  const [key, value, ...rest] = text.split("=");
  return rest.length === 0 && !!key?.trim() && !!value?.trim();
}

function draftOf(group: NodeGroup | null, gpuPreset: boolean): Draft {
  const spec = group?.spec;
  const reserve = spec?.reserve;
  return {
    name: group?.name ?? (gpuPreset ? "gpu-nodes" : ""),
    description: spec?.description ?? "",
    nodes: spec?.nodes ?? [],
    selector: spec?.selector ?? "",
    autoGpu: gpuPreset || !!spec?.auto_gpu,
    pool: spec?.auto_gpu?.pool ?? "",
    reserve: !reserve ? "none" : reserve.for === "gpu" ? "gpu" : "labels",
    labels: reserve && reserve.for !== "gpu" ? reserve.for.labels : "",
    mode: reserve?.mode ?? "soft",
    weight: String(reserve?.weight ?? DEFAULT_WEIGHT),
  };
}

/** 그룹이 될 spec. 화면에 없는 칸(`metadata`)은 그대로 둔다. */
export function specOf(draft: Draft, base: NodeGroupSpec | undefined): NodeGroupSpec {
  return {
    ...base,
    description: draft.description.trim() || undefined,
    nodes: draft.nodes.length ? draft.nodes : undefined,
    selector: draft.selector.trim() || undefined,
    auto_gpu: draft.autoGpu ? (draft.pool ? { pool: draft.pool } : {}) : undefined,
    reserve:
      draft.reserve === "none"
        ? undefined
        : {
            for: draft.reserve === "gpu" ? "gpu" : { labels: draft.labels.trim() },
            mode: draft.mode,
            // hard는 벌점을 쓰지 않는다(칸이 숨는다) — 서버 검사(1~100)를 지나는 값을 둔다
            weight:
              draft.mode === "soft"
                ? Number(draft.weight)
                : (base?.reserve?.weight ?? DEFAULT_WEIGHT),
          },
  };
}

/**
 * 노드 그룹 만들기·고치기(설계 §8.2): 손으로 고른 노드 ∪ 레이블 셀렉터 ∪ GPU 자동, 그리고 GPU 노드 아끼기. GPU 화면의
 * 풀 만들기 서랍의 "새 노드 그룹"은 `gpuPreset`(이름 `gpu-nodes`, GPU 자동 켬)으로 열고 `onCreated`로 만든 이름을 받는다.
 */
export function NodeGroupDialog({
  group,
  gpuPreset = false,
  returnFocus,
  onClose,
  onCreated,
}: {
  group: NodeGroup | null;
  gpuPreset?: boolean;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
  /** 새로 만든 그룹의 이름(고치기에는 부르지 않는다) */
  onCreated?(name: string): void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const queryClient = useQueryClient();
  const nodes = useList("node");
  const pools = useGpuPools();
  const [draft, setDraft] = useState(() => draftOf(group, gpuPreset));
  const [errors, setErrors] = useState<
    Partial<Record<"name" | "members" | "selector" | "labels" | "weight", string>>
  >({});
  const set = <K extends keyof Draft>(key: K, value: Draft[K]) =>
    setDraft((d) => ({ ...d, [key]: value }));
  const names = [...new Set([...(nodes.data ?? []).map((n) => n.name), ...draft.nodes])].sort(
    (a, b) => a.localeCompare(b),
  );

  function check(): boolean {
    const found: typeof errors = {};
    if (!group && !draft.name.trim()) {
      found.name = "nodeGroups.form.nameRequired";
    }
    if (draft.nodes.length === 0 && !draft.selector.trim() && !draft.autoGpu) {
      found.members = "nodeGroups.form.membersRequired";
    }
    if (draft.selector.trim() && !isTag(draft.selector.trim())) {
      found.selector = "nodeGroups.form.tagInvalid";
    }
    if (draft.reserve === "labels" && !isTag(draft.labels.trim())) {
      found.labels = "nodeGroups.form.tagInvalid";
    }
    const weight = Number(draft.weight);
    if (
      draft.reserve !== "none" &&
      draft.mode === "soft" &&
      !(Number.isInteger(weight) && weight >= 1 && weight <= 100)
    ) {
      found.weight = "nodeGroups.form.weightInvalid";
    }
    setErrors(found);
    return Object.keys(found).length === 0;
  }

  async function submit() {
    if (!check()) {
      return false;
    }
    const spec = specOf(draft, group?.spec);
    if (group) {
      await call(
        api.PUT("/node-groups/{key}", {
          params: { path: { key: group.id }, header: { "If-Match": group.revision } },
          body: { labels: group.labels, spec },
        }),
      );
    } else {
      await call(api.POST("/node-groups", { body: { name: draft.name.trim(), spec } }));
      onCreated?.(draft.name.trim());
    }
    await queryClient.invalidateQueries({ queryKey: NODE_GROUPS_KEY });
    toast.success(
      t(group ? "nodeGroups.saved" : "nodeGroups.created", {
        name: group?.name ?? draft.name.trim(),
      }),
    );
  }

  return (
    <CreateSheet
      size="lg"
      title={group ? t("nodeGroups.editTitle", { name: group.name }) : t("nodeGroups.createTitle")}
      description={t("nodeGroups.dialogHint")}
      submitLabel={group ? t("common.save") : t("common.create")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {!group && (
        <Field id={`${id}-name`} label={t("nodeGroups.form.name")} error={errors.name}>
          {(a11y) => (
            <Input
              id={`${id}-name`}
              value={draft.name}
              autoComplete="off"
              onChange={(e) => set("name", e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      )}
      <Field id={`${id}-description`} label={t("nodeGroups.form.description")}>
        {(a11y) => (
          <Input
            id={`${id}-description`}
            value={draft.description}
            onChange={(e) => set("description", e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <fieldset
        className="flex min-w-0 flex-col gap-2"
        aria-describedby={errors.members ? `${id}-members-error` : undefined}
      >
        <legend className="text-sm font-medium">{t("nodeGroups.form.members")}</legend>
        <p className="text-xs text-muted-foreground">{t("nodeGroups.form.membersHint")}</p>
        {errors.members && (
          <p id={`${id}-members-error`} className="text-sm text-destructive">
            {t(errors.members)}
          </p>
        )}
        <label className="flex items-start gap-2 text-sm">
          <Checkbox
            className="mt-0.5"
            checked={draft.autoGpu}
            onCheckedChange={(on) => set("autoGpu", on === true)}
          />
          <span className="flex min-w-0 flex-col">
            <span className="font-medium">{t("nodeGroups.form.autoGpu")}</span>
            <span className="text-xs text-muted-foreground">
              {t("nodeGroups.form.autoGpuHint")}
            </span>
          </span>
        </label>
        {draft.autoGpu && (
          <Field id={`${id}-pool`} label={t("nodeGroups.form.pool")}>
            {(a11y) => (
              <NativeSelect
                id={`${id}-pool`}
                value={draft.pool}
                onChange={(e) => set("pool", e.target.value)}
                {...a11y}
              >
                <NativeSelectOption value="">{t("nodeGroups.form.anyGpu")}</NativeSelectOption>
                {draft.pool && !pools.data?.some((p) => p.name === draft.pool) && (
                  <NativeSelectOption value={draft.pool}>{draft.pool}</NativeSelectOption>
                )}
                {(pools.data ?? []).map((p) => (
                  <NativeSelectOption key={p.id} value={p.name}>
                    {p.name}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
        )}
        <Field
          id={`${id}-selector`}
          label={t("nodeGroups.form.selector")}
          help={t("nodeGroups.form.selectorHint")}
          error={errors.selector}
        >
          {(a11y) => (
            <Input
              id={`${id}-selector`}
              value={draft.selector}
              placeholder="gpu=a100"
              autoComplete="off"
              onChange={(e) => set("selector", e.target.value)}
              {...a11y}
            />
          )}
        </Field>
        <span className="text-sm">{t("nodeGroups.form.nodes")}</span>
        {names.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("nodeGroups.form.noNodes")}</p>
        ) : (
          <ul
            aria-label={t("nodeGroups.form.nodes")}
            className="grid grid-cols-1 gap-1.5 sm:grid-cols-2"
          >
            {names.map((name) => (
              <li key={name}>
                <label className="flex items-center gap-2 text-sm">
                  <Checkbox
                    checked={draft.nodes.includes(name)}
                    onCheckedChange={(on) =>
                      set(
                        "nodes",
                        on === true
                          ? [...draft.nodes, name].sort()
                          : draft.nodes.filter((n) => n !== name),
                      )
                    }
                  />
                  {name}
                </label>
              </li>
            ))}
          </ul>
        )}
      </fieldset>
      <Field
        id={`${id}-reserve`}
        label={t("nodeGroups.form.reserve")}
        help={t("nodeGroups.form.reserveHint")}
      >
        {(a11y) => (
          <NativeSelect
            id={`${id}-reserve`}
            value={draft.reserve}
            onChange={(e) => set("reserve", e.target.value as ReserveKind)}
            {...a11y}
          >
            {(["none", "gpu", "labels"] as const).map((k) => (
              <NativeSelectOption key={k} value={k}>
                {t(`nodeGroups.reserveFor.${k}`)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {draft.reserve === "labels" && (
        <Field id={`${id}-labels`} label={t("nodeGroups.form.labels")} error={errors.labels}>
          {(a11y) => (
            <Input
              id={`${id}-labels`}
              value={draft.labels}
              placeholder="team=ml"
              autoComplete="off"
              onChange={(e) => set("labels", e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      )}
      {draft.reserve !== "none" && (
        <>
          <Field
            id={`${id}-mode`}
            label={t("nodeGroups.form.mode")}
            help={t(`nodeGroups.modeHint.${draft.mode}`)}
          >
            {(a11y) => (
              <NativeSelect
                id={`${id}-mode`}
                value={draft.mode}
                onChange={(e) => set("mode", e.target.value as Draft["mode"])}
                {...a11y}
              >
                {(["soft", "hard"] as const).map((m) => (
                  <NativeSelectOption key={m} value={m}>
                    {t(`nodeGroups.mode.${m}`)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
          {draft.mode === "soft" && (
            <Field
              id={`${id}-weight`}
              label={t("nodeGroups.form.weight")}
              help={t("nodeGroups.form.weightHint")}
              error={errors.weight}
            >
              {(a11y) => (
                <Input
                  id={`${id}-weight`}
                  type="number"
                  min={1}
                  max={100}
                  value={draft.weight}
                  onChange={(e) => set("weight", e.target.value)}
                  {...a11y}
                />
              )}
            </Field>
          )}
        </>
      )}
    </CreateSheet>
  );
}
