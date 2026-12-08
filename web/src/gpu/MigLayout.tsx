import { useTranslation } from "react-i18next";

import { migBlocks } from "@/gpu/model";

/**
 * MIG 배치 그림(설계 §10.5): GPU 하나의 계산 조각 7칸 위에 인스턴스 블록. 노드가 알린 인스턴스(`placement` 시작 칸)나 풀의
 * 배치(앞에서부터)를 그린다. 그림은 읽어 주기에 글 하나로 요약한다.
 */
export function MigLayout({
  layout,
  label,
}: {
  layout: readonly (string | { profile: string; placement: number })[];
  /** 무엇의 배치인지(읽어 주기) */
  label: string;
}) {
  const { t } = useTranslation();
  const { blocks, slots } = migBlocks(layout);
  const summary = t("gpu.mig.summary", {
    label,
    profiles: blocks.map((b) => b.profile).join(", ") || t("gpu.mig.none"),
    used: blocks.reduce((n, b) => n + b.size, 0),
    slots,
  });
  return (
    <div
      role="img"
      aria-label={summary}
      data-slot="mig-layout"
      className="grid h-10 w-full max-w-md gap-1"
      style={{ gridTemplateColumns: `repeat(${slots}, minmax(0, 1fr))` }}
    >
      {Array.from({ length: slots }, (_, i) =>
        blocks.some((b) => i >= b.start && i < b.start + b.size) ? null : (
          <div
            key={`free-${i}`}
            aria-hidden
            className="rounded-sm border border-dashed bg-muted/40"
            style={{ gridColumn: `${i + 1} / span 1`, gridRow: 1 }}
          />
        ),
      )}
      {blocks.map((b, i) => (
        <div
          key={`${b.start}-${i}`}
          aria-hidden
          title={b.profile}
          className="flex min-w-0 items-center justify-center overflow-hidden rounded-sm bg-brand/15 px-1 text-[11px] font-medium text-brand-fg ring-1 ring-brand/40 ring-inset"
          style={{ gridColumn: `${b.start + 1} / span ${b.size}`, gridRow: 1 }}
        >
          <span className="truncate">{b.profile}</span>
        </div>
      ))}
    </div>
  );
}
