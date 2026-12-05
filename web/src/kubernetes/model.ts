// 쿠버네티스 보기(계획 88-10 — 설계 §6·§12)의 묶기: 서버에 새 끝점 없이 VM·볼륨·LB의 레이블로 k8s 클러스터를 세운다.
import type { Vm, Volume } from "@/api/types";
import { CLUSTER_LABEL, k8sCluster } from "@/kubernetes/chip";
import type { LoadBalancer } from "@/lb/lb";

/** CAPI가 VM에 붙이는 역할·Machine(`<ns>/<이름>`) */
export const ROLE_LABEL = "k8s.orbivisor.io/role";
export const MACHINE_LABEL = "k8s.orbivisor.io/machine";
/** CSI가 PV 볼륨에 붙이는 PV 이름·PVC(`<ns>/<이름>`) */
export const PV_LABEL = "csi.orbivisor.io/pv";
export const PVC_LABEL = "csi.orbivisor.io/pvc";
/** CCM이 LB에 붙이는 서비스(`<ns>/<이름>`) */
export const SERVICE_LABEL = "k8s.orbivisor.io/service";

export type Role = "control-plane" | "worker" | "other";

export function roleOf(vm: Vm): Role {
  const role = vm.labels?.[ROLE_LABEL];
  return role === "control-plane" || role === "worker" ? role : "other";
}

/** CSI가 만든 PV 볼륨인지(같은 클러스터 레이블을 단 복제 디스크 — 노드 VM의 루트 — 는 PV가 아니다) */
export function isPv(volume: Volume): boolean {
  return volume.labels?.[PV_LABEL] !== undefined;
}

export interface K8sCluster {
  /** 레이블 값 — 서랍 주소(`?cluster=`)의 이름 */
  name: string;
  vms: Vm[];
  controlPlanes: number;
  workers: number;
  running: number;
  pvs: Volume[];
  /** PV 크기 합(바이트) */
  pvBytes: number;
  lbs: LoadBalancer[];
  /** VM이 가장 많이 든 폴더(`null`은 맨 위, VM이 없으면 `undefined`) */
  folder: string | null | undefined;
  /** Machine 레이블에서 읽은 CAPI 네임스페이스(지우기 안내 `-n`) */
  namespace?: string;
}

function byName<T extends { name: string }>(a: T, b: T) {
  return a.name.localeCompare(b.name);
}

/**
 * 레이블 `k8s.orbivisor.io/cluster`로 묶은 k8s 클러스터들(이름 차례). VM이 없이 PV·LB만 남은 클러스터(클러스터를 지운 뒤 남은
 * 것)도 줄이 된다 — 무엇이 남았는지 보이게.
 */
export function groupClusters(
  vms: readonly Vm[],
  volumes: readonly Volume[],
  lbs: readonly LoadBalancer[],
): K8sCluster[] {
  const clusters = new Map<string, K8sCluster>();
  const of = (name: string) => {
    let cluster = clusters.get(name);
    if (!cluster) {
      cluster = {
        name,
        vms: [],
        controlPlanes: 0,
        workers: 0,
        running: 0,
        pvs: [],
        pvBytes: 0,
        lbs: [],
        folder: undefined,
      };
      clusters.set(name, cluster);
    }
    return cluster;
  };
  for (const vm of vms) {
    const name = k8sCluster(vm.labels);
    if (!name) {
      continue;
    }
    const cluster = of(name);
    cluster.vms.push(vm);
    const role = roleOf(vm);
    if (role === "control-plane") {
      cluster.controlPlanes += 1;
    } else if (role === "worker") {
      cluster.workers += 1;
    }
    if (vm.status.phase === "running") {
      cluster.running += 1;
    }
    const machine = vm.labels?.[MACHINE_LABEL];
    if (cluster.namespace === undefined && machine?.includes("/")) {
      cluster.namespace = machine.slice(0, machine.indexOf("/"));
    }
  }
  for (const volume of volumes) {
    const name = k8sCluster(volume.labels);
    if (name && isPv(volume)) {
      const cluster = of(name);
      cluster.pvs.push(volume);
      cluster.pvBytes += volume.spec.size_bytes;
    }
  }
  for (const lb of lbs) {
    const name = k8sCluster(lb.labels);
    if (name) {
      of(name).lbs.push(lb);
    }
  }
  for (const cluster of clusters.values()) {
    cluster.vms.sort(byName);
    cluster.pvs.sort(byName);
    cluster.lbs.sort(byName);
    cluster.folder = mostCommonFolder(cluster.vms);
  }
  return [...clusters.values()].sort(byName);
}

function mostCommonFolder(vms: readonly Vm[]): string | null | undefined {
  const counts = new Map<string | null, number>();
  let best: string | null | undefined;
  let most = 0;
  for (const vm of vms) {
    const folder = vm.spec.folder ?? null;
    const n = (counts.get(folder) ?? 0) + 1;
    counts.set(folder, n);
    if (n > most) {
      most = n;
      best = folder;
    }
  }
  return best;
}

/** 지우기 안내의 명령(관리 클러스터에서) */
export function deleteCommand(cluster: Pick<K8sCluster, "name" | "namespace">): string {
  return cluster.namespace
    ? `kubectl delete cluster ${cluster.name} -n ${cluster.namespace}`
    : `kubectl delete cluster ${cluster.name}`;
}

export { CLUSTER_LABEL };
