// 스토리지 종류 그림(계획 116 — 설계 §3): 노드 둘과 디스크가 놓이는 곳. 공유 종류(NFS·Ceph RBD·CephFS·공유 LVM)는 아래 한 상자에 두 노드가
// 이어지고, 노드 로컬 종류(LVM-thin·ZFS·디렉터리)는 노드마다 제 상자가 있다. 네트워크 쉽게 보기와 같은 조각(`components/diagram`).
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";

import { Box, Line, Text } from "@/components/diagram";
import { Zoomable } from "@/components/Zoomable";
import type { PoolKind } from "@/storage/create/pool";
import { SHARED_KINDS } from "@/storage/pools";

/** 디스크가 놓이는 곳: 모두 함께 쓰는지, 그 이름, 그림의 설명 */
function placement(t: TFunction, kind: PoolKind, shared: boolean | undefined) {
  const together = SHARED_KINDS.includes(kind) || (kind === "dir" && shared === true);
  const store = t(`poolKinds.store.${kind}`);
  const alt = t(together ? "poolKinds.alt.shared" : "poolKinds.alt.local", { store });
  return { together, store, alt };
}

export function KindDiagram({
  kind,
  shared,
  className,
}: {
  kind: PoolKind;
  /** 디렉터리 풀을 공유 마운트로 쓰는지 */
  shared?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  const { together, store, alt } = placement(t, kind, shared);
  return (
    <svg
      data-kind-diagram={kind}
      viewBox="0 0 260 132"
      role="img"
      aria-label={alt}
      className={className ?? "h-auto w-full max-w-[260px]"}
      fontFamily="inherit"
    >
      <title>{alt}</title>
      <Box x={10} y={6} w={104} h={36} label={t("poolKinds.node", { n: 1 })} />
      <Box x={146} y={6} w={104} h={36} label={t("poolKinds.node", { n: 2 })} />
      {together ? (
        <>
          <Line x1={62} y1={42} x2={110} y2={74} tone="brand" width={1.75} />
          <Line x1={198} y1={42} x2={150} y2={74} tone="brand" width={1.75} />
          <Box x={50} y={74} w={160} h={34} tone="brand" label={store} />
          <Text x={130} y={124} size={10} tone="brand">
            {t("poolKinds.caption.shared")}
          </Text>
        </>
      ) : (
        <>
          <Line x1={62} y1={42} x2={62} y2={74} tone="warn" width={1.75} />
          <Line x1={198} y1={42} x2={198} y2={74} tone="warn" width={1.75} />
          <Box x={14} y={74} w={96} h={34} tone="warn" label={store} />
          <Box x={150} y={74} w={96} h={34} tone="warn" label={store} />
          <Text x={130} y={124} size={10} tone="warn">
            {t("poolKinds.caption.local")}
          </Text>
        </>
      )}
    </svg>
  );
}

/** 종류 그림과 확대 보기 */
export function KindPicture({
  kind,
  shared,
  className,
}: {
  kind: PoolKind;
  shared?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  return (
    <Zoomable
      title={t(`pools.kinds.${kind}`)}
      description={placement(t, kind, shared).alt}
      className={className}
      large={<KindDiagram kind={kind} shared={shared} className="h-auto w-full max-w-[420px]" />}
    >
      <KindDiagram kind={kind} shared={shared} className="h-auto w-full" />
    </Zoomable>
  );
}
