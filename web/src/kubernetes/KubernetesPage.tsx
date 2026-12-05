import { ShipWheel } from "lucide-react";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { useOpener } from "@/components/RowActions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { useFolderPaths } from "@/folders/useFolderPaths";
import { ClusterDrawer } from "@/kubernetes/ClusterDrawer";
import { groupClusters, type K8sCluster } from "@/kubernetes/model";
import { useLoadBalancers } from "@/lb/lb";
import { useDrawerParam, useDrawerTarget } from "@/lib/drawerParam";
import { formatBytes } from "@/lib/format";

/** 서랍 주소 키(`/kubernetes?cluster=<이름>` — 상세 칩이 여는 곳) */
export const CLUSTER_PARAM = "cluster";
/** 모든 노드가 알아야 공급자가 쓸 수 있는 기능(계획 88-4) */
const FEATURE = "k8s-integration";

/**
 * 쿠버네티스(`/kubernetes`, 계획 88-10 — 설계 §12, 틀 T1): 레이블 `k8s.orbivisor.io/cluster`로 묶은 k8s 클러스터 표(제어부·작업
 * 노드 수, 켜짐, PV 수·합 크기, 서비스 LB 수, 폴더)와 줄 → 넓은 서랍(T2 — VM·PV·LB 표, 지우기 안내). 서버 새 끝점 없이 이미 받은
 * 목록으로 묶는다. 읽기 전용. 쿠버네티스 연동을 모르는 노드가 있으면(옛 서버·섞인 판) 그 안내.
 */
export function KubernetesPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const vms = useList("vm");
  const volumes = useList("volume");
  const nodes = useList("node");
  const lbs = useLoadBalancers(true, false);
  const folderPath = useFolderPaths();
  const state = useTableState("kubernetes");
  const clusters = useMemo(
    () => groupClusters(vms.data ?? [], volumes.data ?? [], lbs.data ?? []),
    [vms.data, volumes.data, lbs.data],
  );
  // 노드를 읽을 수 있고 다 읽었을 때만 판단한다(폴더 사용자는 알 수 없음)
  const old =
    nodes.data !== undefined &&
    nodes.data.some((n) => !(n.status.features ?? []).includes(FEATURE));
  // 세 목록을 다 읽어야 클러스터가 다 보인다(PV·LB만 남은 클러스터). 다시 읽는 동안에는 옛 목록 그대로다.
  const loaded =
    vms.isSuccess &&
    (volumes.isSuccess || volumes.isError || !perms.reads("volume")) &&
    (lbs.data !== undefined || lbs.error !== null);
  const drawer = useDrawerParam(CLUSTER_PARAM);
  const opener = useOpener();
  // 목록을 다 읽기 전에는 "없음"으로 닫지 않는다
  const opened = useDrawerTarget(drawer, loaded ? clusters : undefined, {
    back: opener.back,
    opener: opener.ref,
    fallback: "kubernetes-title",
    missing: (name) => t("kubernetes.notFound", { name }),
  });

  const columns: Column<K8sCluster>[] = [
    {
      id: "name",
      header: t("kubernetes.columns.cluster"),
      value: (c) => c.name,
      className: "font-medium",
      cell: (c) => (
        <button
          type="button"
          title={c.name}
          aria-label={t("kubernetes.open", { name: c.name })}
          className="max-w-48 truncate rounded-sm underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
          onClick={(e) => opener.from(e.currentTarget, () => drawer.open(c.name))}
        >
          {c.name}
        </button>
      ),
    },
    {
      id: "controlPlane",
      header: t("kubernetes.columns.controlPlane"),
      numeric: true,
      value: (c) => c.controlPlanes,
      cell: (c) => c.controlPlanes,
    },
    {
      id: "workers",
      header: t("kubernetes.columns.workers"),
      numeric: true,
      value: (c) => c.workers,
      cell: (c) => c.workers,
    },
    {
      id: "running",
      header: t("kubernetes.columns.running"),
      numeric: true,
      value: (c) => c.running,
      cell: (c) => t("kubernetes.runningOf", { running: c.running, total: c.vms.length }),
    },
    {
      id: "pvs",
      header: t("kubernetes.columns.pvs"),
      numeric: true,
      value: (c) => c.pvBytes,
      cell: (c) =>
        c.pvs.length > 0
          ? t("kubernetes.pvSummary", { count: c.pvs.length, size: formatBytes(c.pvBytes) })
          : t("kubernetes.pvNone"),
    },
    {
      id: "lbs",
      header: t("kubernetes.columns.lbs"),
      numeric: true,
      priority: 2,
      value: (c) => c.lbs.length,
      cell: (c) => c.lbs.length,
    },
    {
      id: "folder",
      header: t("kubernetes.columns.folder"),
      priority: 2,
      cell: (c) => (c.folder === undefined ? "—" : c.folder === null ? "/" : folderPath(c.folder)),
    },
  ];

  const empty =
    loaded && clusters.length === 0 ? (
      <EmptyState
        icon={ShipWheel}
        title={old ? t("kubernetes.empty.oldTitle") : t("kubernetes.empty.title")}
        description={old ? t("kubernetes.empty.old") : t("kubernetes.empty.description")}
        help="kubernetes.page"
      />
    ) : undefined;

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="kubernetes-title"
        nav="/kubernetes"
        help="kubernetes"
        intro={t("kubernetes.intro")}
      />
      {old && clusters.length > 0 && (
        <p role="status" className="text-sm text-warning-fg">
          {t("kubernetes.oldServer")}
        </p>
      )}
      <DataTable
        id="kubernetes"
        labelledBy="kubernetes-title"
        rows={clusters}
        columns={columns}
        rowId={(c) => c.name}
        rowName={(c) => c.name}
        query={{ isPending: !loaded && !vms.isError, isError: vms.isError, error: vms.error }}
        empty={t("kubernetes.empty.title")}
        emptyState={empty}
        state={state}
        search={(c) => c.name}
        keys
      />
      {opened && <ClusterDrawer cluster={opened} onClose={drawer.close} />}
    </div>
  );
}
