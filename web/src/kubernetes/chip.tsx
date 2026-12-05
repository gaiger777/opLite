// 쿠버네티스가 관리하는 객체의 표시(계획 88-10 — 설계 §6·§12): VM·볼륨·LB 상세의 칩과 지우기 확인의 경고. 첫 화면 묶음에
// 드는 부분이라 레이블 읽기와 칩·경고 한 줄만 둔다(`/kubernetes` 화면은 늦게 받는 조각).
import { ShipWheel } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

/** CAPI·CSI·CCM이 붙이는 클러스터 레이블(설계 §6) — 웹 보기·메뉴 문·칩이 이것으로 묶는다 */
export const CLUSTER_LABEL = "k8s.orbivisor.io/cluster";

type Labels = Record<string, string> | null | undefined;

/** 그 객체를 관리하는 k8s 클러스터 이름(레이블이 없거나 비면 없음) */
export function k8sCluster(labels: Labels): string | undefined {
  return labels?.[CLUSTER_LABEL] || undefined;
}

/**
 * 상세 머리 칩 "쿠버네티스가 관리 — <클러스터>"(계획 73 Terraform 칩 자리). 누르면 그 클러스터 서랍을 연다. `compact`(목록 칸 —
 * 상세가 없는 볼륨)는 바퀴 아이콘과 클러스터 이름만 보이고 이름(읽어 주기)은 같은 글이다.
 */
export function KubernetesChip({ labels, compact }: { labels: Labels; compact?: boolean }) {
  const { t } = useTranslation();
  const cluster = k8sCluster(labels);
  if (!cluster) {
    return null;
  }
  const text = t("k8s.chip", { cluster });
  return (
    <Link
      to={`/kubernetes?cluster=${encodeURIComponent(cluster)}`}
      title={t("k8s.hint")}
      aria-label={compact ? text : undefined}
      className={`inline-flex min-w-0 items-center gap-1 rounded-md bg-info-soft px-2 py-0.5 text-xs font-medium text-info-fg underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring ${compact ? "max-w-36" : "max-w-full"}`}
    >
      {compact && <ShipWheel aria-hidden className="size-3.5 shrink-0" />}
      <span className="truncate">{compact ? cluster : text}</span>
    </Link>
  );
}

/** 지우기 확인의 경고(쿠버네티스가 관리하는 객체일 때만) */
export function KubernetesDeleteWarning({
  labels,
  what,
}: {
  labels: Labels;
  what: "vm" | "volume" | "lb";
}) {
  const { t } = useTranslation();
  const cluster = k8sCluster(labels);
  if (!cluster) {
    return null;
  }
  return (
    <p role="note" className="text-sm break-keep text-warning-fg">
      {t(`k8s.deleteWarning.${what}`, { cluster })}
    </p>
  );
}
