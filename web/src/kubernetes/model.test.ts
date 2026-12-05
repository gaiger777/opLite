import type { Vm, Volume } from "@/api/types";
import { deleteCommand, groupClusters, isPv, roleOf } from "@/kubernetes/model";
import { lbView, vm, volume } from "@/test/fixtures";

const CL = "k8s.orbivisor.io/cluster";

function node(
  name: string,
  cluster: string,
  role: string,
  phase: Vm["status"]["phase"],
  folder?: string,
) {
  const base = vm(name, phase);
  return {
    ...base,
    labels: {
      [CL]: cluster,
      "k8s.orbivisor.io/role": role,
      "k8s.orbivisor.io/machine": `default/${name}`,
    },
    spec: { ...base.spec, ...(folder !== undefined && { folder }) },
  } satisfies Vm;
}

function pv(name: string, cluster: string, gib: number): Volume {
  const base = volume(name, "ceph");
  return {
    ...base,
    labels: {
      [CL]: cluster,
      "csi.orbivisor.io/pv": name,
      "csi.orbivisor.io/pvc": `apps/${name}-claim`,
    },
    spec: { ...base.spec, size_bytes: gib * 1024 ** 3 },
  };
}

it("groups VMs, PVs and service LBs by the cluster label with roles and PV sums", () => {
  const vms = [
    node("prod-cp-1", "prod", "control-plane", "running", "f-k8s"),
    node("prod-cp-2", "prod", "control-plane", "running", "f-k8s"),
    node("prod-md-a", "prod", "worker", "stopped", "f-k8s"),
    node("prod-md-b", "prod", "worker", "running", "f-other"),
    node("dev-cp-1", "dev", "control-plane", "failed"),
    vm("plain", "running"),
  ];
  // 노드 VM의 루트(복제 디스크)도 클러스터 레이블을 달지만 PV가 아니다
  const root = { ...volume("prod-cp-1-root", "ceph"), labels: { [CL]: "prod" } };
  const volumes = [pv("pvc-1", "prod", 10), pv("pvc-2", "prod", 5), root, volume("other", "local")];
  const lbs = [
    lbView("k8s-prod-default-web", { network: "t1", listeners: [] }, { labels: { [CL]: "prod" } }),
    lbView("k8s-prod-apiserver", { network: "t1", listeners: [] }, { labels: { [CL]: "prod" } }),
    lbView("plain-lb", { network: "t1", listeners: [] }),
  ];
  const clusters = groupClusters(vms, volumes, lbs);
  expect(clusters.map((c) => c.name)).toEqual(["dev", "prod"]);
  const [dev, prod] = clusters;
  expect(prod).toMatchObject({
    controlPlanes: 2,
    workers: 2,
    running: 3,
    pvBytes: 15 * 1024 ** 3,
    folder: "f-k8s",
    namespace: "default",
  });
  expect(prod!.vms.map((v) => v.name)).toEqual([
    "prod-cp-1",
    "prod-cp-2",
    "prod-md-a",
    "prod-md-b",
  ]);
  expect(prod!.pvs.map((v) => v.name)).toEqual(["pvc-1", "pvc-2"]);
  expect(prod!.lbs.map((l) => l.name)).toEqual(["k8s-prod-apiserver", "k8s-prod-default-web"]);
  expect(dev).toMatchObject({
    controlPlanes: 1,
    workers: 0,
    running: 0,
    pvs: [],
    lbs: [],
    folder: null,
  });
  expect(isPv(root)).toBe(false);
});

it("keeps a cluster whose VMs are gone so leftover PVs and LBs show", () => {
  const [gone] = groupClusters([], [pv("pvc-9", "old", 1)], []);
  expect(gone).toMatchObject({ name: "old", controlPlanes: 0, workers: 0, folder: undefined });
  expect(gone!.pvs).toHaveLength(1);
  expect(gone!.namespace).toBeUndefined();
});

it("reads roles and builds the delete command with the Machine namespace", () => {
  expect(roleOf(node("a", "x", "worker", "running"))).toBe("worker");
  expect(roleOf(node("a", "x", "etcd", "running"))).toBe("other");
  expect(deleteCommand({ name: "prod", namespace: "capi" })).toBe(
    "kubectl delete cluster prod -n capi",
  );
  expect(deleteCommand({ name: "prod" })).toBe("kubectl delete cluster prod");
});
