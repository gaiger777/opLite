// 노드 배율(계획 86-4 — 설계 §7.3): 한 노드만 클러스터 값 대신 쓸 CPU·메모리 배율. 노드 상세·노드 목록의 ⋯에서 연다(늦게
// 읽는 조각 — 문구는 설정 화면의 것을 함께 받는다). `PATCH /settings`에 `overcommit.nodes.{id}`만 보낸다(빈 칸 = `null` = 클러스터 값).
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { useList, useSettings } from "@/api/live";
import type { Node, SettingsPatch } from "@/api/types";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { formatCapacity } from "@/lib/format";
import {
  CPU_PCT,
  MEMORY_PCT,
  memoryRisk,
  type OvercommitSettings,
  parseRatio,
  type PctRange,
  ratioText,
  useOvercommitPreview,
} from "@/overcommit/model";
import { RatioInput } from "@/settings/OvercommitSection";
import { overWhat, previewState } from "@/settings/OvercommitPreview";
import { patchSettings, withSettingsError } from "@/settings/save";

/** 빈 칸 = 클러스터 값(null), 틀린 값 = undefined */
function fieldPct(text: string, range: PctRange): number | null | undefined {
  if (text.trim() === "") return null;
  return parseRatio(text, range) ?? undefined;
}

/**
 * 노드 하나의 덮어쓰기 바꾸기: `overcommit.nodes.{id}`만, 두 칸 모두(빈 칸은 `null` — 서버가 그 칸을 지우고, 둘 다 `null`이면
 * 항목을 지운다). 메모리가 지금 확인한 최대를 넘으면 `acknowledge_memory_risk`.
 */
export function nodeOvercommitPatch(
  oc: OvercommitSettings,
  nodeId: string,
  cpu: number | null,
  memory: number | null,
  known?: readonly string[],
): SettingsPatch {
  const nodes = { ...oc.nodes };
  if (cpu === null && memory === null) {
    delete nodes[nodeId];
  } else {
    nodes[nodeId] = {
      ...(cpu !== null && { cpu_pct: cpu }),
      ...(memory !== null && { memory_pct: memory }),
    };
  }
  const ack = memoryRisk(oc.memory_pct, nodes, oc.memory_ack, known).needsAck;
  return {
    overcommit: { nodes: { [nodeId]: { cpu_pct: cpu, memory_pct: memory } } },
    ...(ack && { acknowledge_memory_risk: true }),
  };
}

export function NodeOvercommitDialog({
  node,
  returnFocus,
  onClose,
}: {
  node: Node;
  returnFocus?: React.RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const known = useList("node").data?.map((n) => n.id);
  const oc = settings.data?.spec.overcommit;
  const saved = oc?.nodes?.[node.id];
  const [cpu, setCpu] = useState(saved?.cpu_pct != null ? ratioText(saved.cpu_pct) : "");
  const [memory, setMemory] = useState(
    saved?.memory_pct != null ? ratioText(saved.memory_pct) : "",
  );
  const [ack, setAck] = useState(false);
  const [errors, setErrors] = useState<Partial<Record<"cpu" | "memory" | "ack", string>>>({});
  const cpuPct = fieldPct(cpu, CPU_PCT);
  const memoryPct = fieldPct(memory, MEMORY_PCT);
  const valid = cpuPct !== undefined && memoryPct !== undefined;
  const unchanged =
    valid && cpuPct === (saved?.cpu_pct ?? null) && memoryPct === (saved?.memory_pct ?? null);
  const patch = oc && valid ? nodeOvercommitPatch(oc, node.id, cpuPct, memoryPct, known) : null;
  const needsAck = !!patch?.acknowledge_memory_risk;
  const preview = useOvercommitPreview(
    oc && valid && !unchanged
      ? {
          nodes: {
            [node.id]: {
              ...(cpuPct !== null && { cpu_pct: cpuPct }),
              ...(memoryPct !== null && { memory_pct: memoryPct }),
            },
          },
        }
      : null,
  );
  const mine = preview.data?.nodes.find((n) => n.id === node.id);
  const clusterCpu = ratioText(oc?.cpu_pct ?? CPU_PCT.default);
  const clusterMemory = ratioText(oc?.memory_pct ?? MEMORY_PCT.default);

  async function submit() {
    const found = {
      ...(cpuPct === undefined && { cpu: "settingsUi.overcommit.errors.cpu" }),
      ...(memoryPct === undefined && { memory: "settingsUi.overcommit.errors.memory" }),
      ...(needsAck && !ack && { ack: "settingsUi.overcommit.errors.ack" }),
    };
    setErrors(found);
    if (Object.keys(found).length > 0 || !patch || !settings.data) {
      return false;
    }
    await withSettingsError(t, () => patchSettings(queryClient, settings.data!.revision, patch));
    toast.success(t("settingsUi.overcommit.dialog.saved", { node: node.name }));
  }

  const state = previewState(t, preview);
  return (
    <FormDialog
      title={t("settingsUi.overcommit.dialog.title", { node: node.name })}
      description={t("settingsUi.overcommit.dialog.description", {
        cpu: clusterCpu,
        memory: clusterMemory,
      })}
      submitLabel={t("common.save")}
      submitDisabled={!oc || unchanged}
      dirty={!unchanged}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field
        id="node-oc-cpu"
        label={t("settingsUi.overcommit.cpu")}
        error={errors.cpu}
        help={t("settingsUi.overcommit.cpuShort")}
      >
        {(a11y) => (
          <RatioInput
            id="node-oc-cpu"
            range={CPU_PCT}
            value={cpu}
            placeholder={t("settingsUi.overcommit.dialog.placeholder", { ratio: clusterCpu })}
            onChange={setCpu}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="node-oc-memory"
        label={t("settingsUi.overcommit.memory")}
        error={errors.memory}
        help={t("settingsUi.overcommit.memoryShort")}
      >
        {(a11y) => (
          <RatioInput
            id="node-oc-memory"
            range={MEMORY_PCT}
            value={memory}
            placeholder={t("settingsUi.overcommit.dialog.placeholder", { ratio: clusterMemory })}
            onChange={(next) => {
              // 메모리 배율이 바뀌면 앞서 한 위험 확인을 다시 받는다(리뷰 M4).
              if (next !== memory) setAck(false);
              setMemory(next);
            }}
            {...a11y}
          />
        )}
      </Field>
      <div>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={cpu === "" && memory === ""}
          onClick={() => {
            setCpu("");
            setMemory("");
            setAck(false);
            setErrors({});
          }}
        >
          {t("settingsUi.overcommit.dialog.reset")}
        </Button>
      </div>
      {needsAck && (
        <div
          data-overcommit-risk
          className="flex flex-col gap-2 rounded-md bg-warning-soft px-3 py-2.5 text-[12.5px] text-warning-fg"
        >
          <p>{t("settingsUi.overcommit.riskText")}</p>
          <div className="flex items-center gap-2">
            <Checkbox
              id="node-oc-ack"
              checked={ack}
              aria-invalid={errors.ack ? true : undefined}
              aria-describedby={errors.ack ? "node-oc-ack-error" : undefined}
              onCheckedChange={(on) => setAck(on === true)}
            />
            <Label htmlFor="node-oc-ack" className="text-[12.5px] font-medium">
              {t("settingsUi.overcommit.ackLabel", {
                ratio: ratioText(memoryPct ?? 0),
              })}
            </Label>
          </div>
          {errors.ack && (
            <p id="node-oc-ack-error" role="alert" className="text-xs text-destructive">
              {t(errors.ack)}
            </p>
          )}
        </div>
      )}
      {valid && !unchanged && (
        <div data-overcommit-preview aria-live="polite" className="flex flex-col gap-1 text-[13px]">
          {mine ? (
            <>
              <p className="tabular-nums">
                {t("settingsUi.overcommit.dialog.preview", {
                  vb: mine.before?.vcpus_allocatable ?? t("settingsUi.overcommit.preview.none"),
                  va: mine.after.vcpus_allocatable,
                  mb: mine.before
                    ? formatCapacity(mine.before.memory_allocatable_mib)
                    : t("settingsUi.overcommit.preview.none"),
                  ma: formatCapacity(mine.after.memory_allocatable_mib),
                })}
              </p>
              {(mine.after.over_cpu || mine.after.over_memory) && (
                <p data-preview-over className="font-medium text-warning-fg">
                  {t("settingsUi.overcommit.dialog.nowOver", { what: overWhat(t, mine.after) })}
                </p>
              )}
            </>
          ) : (
            state && <p className="text-muted-foreground">{state}</p>
          )}
        </div>
      )}
    </FormDialog>
  );
}
