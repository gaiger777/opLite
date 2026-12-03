// 오버커밋 제안의 미리 보기 글(계획 86-4 — `POST /overcommit/preview`의 답): 설정 저장 막대와 노드 배율 대화상자가 쓴다.
import type { TFunction } from "i18next";
import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";

import { errorMessage } from "@/i18n/errors";
import { formatCapacity } from "@/lib/format";
import type { NodeLimits, OvercommitPreview } from "@/overcommit/model";

/** 넘친 자원 글: "vCPU 40 / 32 · 메모리 70 GiB / 64 GiB" */
export function overWhat(t: TFunction, l: NodeLimits): string {
  return [
    l.over_cpu &&
      t("settingsUi.overcommit.preview.overCpu", {
        used: l.vcpus_committed,
        limit: l.vcpus_allocatable,
      }),
    l.over_memory &&
      t("settingsUi.overcommit.preview.overMemory", {
        used: formatCapacity(l.memory_committed_mib),
        limit: formatCapacity(l.memory_allocatable_mib),
      }),
  ]
    .filter(Boolean)
    .join(" · ");
}

/** 미리 보기를 묻는 중·실패 글. 답이 있으면 null */
export function previewState(
  t: TFunction,
  q: { waiting: boolean; error: unknown; data?: unknown },
): string | null {
  if (q.error && !q.waiting) {
    return t("settingsUi.overcommit.preview.failed", { message: errorMessage(t, q.error) });
  }
  if (q.waiting || q.data === undefined) {
    return t("settingsUi.overcommit.preview.loading");
  }
  return null;
}

/**
 * 클러스터 전체 미리 보기(저장 막대 안 — 어두운 바탕이라 색 대신 굵기·세모로 알린다): 할당 가능 vCPU·메모리 전 → 후, 바로
 * 초과가 되는 노드, 더는 켤 수 없는 꺼진 VM(+ 볼 수 없는 수), HA N+1 전 → 후.
 */
export function ClusterPreview({
  preview,
  waiting,
  error,
}: {
  preview: OvercommitPreview | undefined;
  waiting: boolean;
  error: unknown;
}) {
  const { t } = useTranslation();
  const state = previewState(t, { waiting, error, data: preview });
  if (!preview) {
    return state && <p aria-live="polite">{state}</p>;
  }
  const p = preview;
  const none = t("settingsUi.overcommit.preview.none");
  const before = p.totals_before;
  const after = p.totals_after;
  const over = p.nodes.filter((n) => p.over.includes(n.node));
  const level = (l: string) => t(`settingsUi.overcommit.preview.level.${l}`);
  return (
    <div data-overcommit-preview aria-live="polite" className="flex flex-col gap-0.5 tabular-nums">
      <p className={waiting ? "opacity-70" : undefined}>
        {[
          t("settingsUi.overcommit.preview.vcpus", {
            before: before ? before.vcpus_allocatable : none,
            after: after.vcpus_allocatable,
          }),
          t("settingsUi.overcommit.preview.memory", {
            before: before ? formatCapacity(before.memory_allocatable_mib) : none,
            after: formatCapacity(after.memory_allocatable_mib),
          }),
          p.ha_before &&
            p.ha_after &&
            (p.ha_before === p.ha_after
              ? t("settingsUi.overcommit.preview.haSame", { level: level(p.ha_after) })
              : t("settingsUi.overcommit.preview.ha", {
                  before: level(p.ha_before),
                  after: level(p.ha_after),
                })),
          over.length === 0 && t("settingsUi.overcommit.preview.noOver"),
        ]
          .filter(Boolean)
          .join(" · ")}
      </p>
      {over.length > 0 && (
        <p data-preview-over className="flex items-start gap-1 font-medium">
          <TriangleAlert aria-hidden className="mt-0.5 size-3.5 shrink-0" />
          {t("settingsUi.overcommit.preview.over", {
            nodes: over
              .map((n) =>
                t("settingsUi.overcommit.preview.overNode", {
                  node: n.node,
                  what: overWhat(t, n.after),
                }),
              )
              .join(", "),
          })}
        </p>
      )}
      {(p.blocked_vms.length > 0 || (p.hidden_vms ?? 0) > 0) && (
        <p data-preview-blocked>
          {[
            p.blocked_vms.length > 0 &&
              t("settingsUi.overcommit.preview.blocked", {
                vms: p.blocked_vms.map((v) => v.name).join(", "),
              }),
            (p.hidden_vms ?? 0) > 0 &&
              t("settingsUi.overcommit.preview.hidden", { count: p.hidden_vms }),
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
      )}
      {state && waiting && <p className="sr-only">{state}</p>}
    </div>
  );
}
