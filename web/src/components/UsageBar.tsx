import { cn } from "cn";
import { useTranslation } from "react-i18next";

import { UsageMeter } from "@/components/UsageMeter";

/**
 * 목록 칸·상세 개요의 사용량 한 줄(계획 85 진단 C11): 막대 + 숫자. 홈 자원 카드와 같은 `UsageMeter`를 그리므로 색·수준 글
 * (주의 80 %·위험 95 %)·읽어 주기가 같다. `kind="use"`는 지금 쓰는 양(색 막대 + 백분율, 아래 절대값 글), `"alloc"`은
 * 할당(고정 — 중립 회색 막대, 옆에 절대값 글)이다. 폭은 `className`(기본 11rem)으로 정한다.
 */
export function UsageBar({
  label,
  kind = "use",
  value,
  total,
  text,
  className,
}: {
  /** 무엇의 사용량인지(읽어 주기 이름 — "메모리", "svc01 풀 local") */
  label: string;
  kind?: "use" | "alloc";
  value: number;
  /** 100 %가 되는 값. 0 이하면 "—" */
  total: number;
  /** 절대값 글("6.0 / 38.6 GiB") */
  text?: string;
  className?: string;
}) {
  const { t } = useTranslation();
  return (
    <div data-slot="usage-bar" data-kind={kind} className={cn("w-44 max-w-full", className)}>
      <UsageMeter
        label={label}
        hideLabel
        hideName
        size={kind === "use" ? "sm" : "inline"}
        rows={[{ name: t(kind === "use" ? "meter.used" : "meter.allocated"), value, total, text }]}
      />
    </div>
  );
}
