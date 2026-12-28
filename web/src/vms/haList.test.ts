import { isoVolume, NODE, pool, vm, volume } from "@/test/fixtures";
import { haBlock, haCaution, haProtection, haToggleReady } from "@/vms/haList";
import { replicationWarning } from "@/vms/replication";

const FENCED = {
  ...NODE,
  status: {
    ...NODE.status,
    ha: { fencing: "watchdog" as const, recover_after_secs: 65 },
    features: ["ha-live-enable"],
  },
};

it("reads HA protection: off, pending until the node confirms, protected", () => {
  const app = vm("app", "running");
  expect(haProtection(app)).toBe("off");
  const on = { ...app, spec: { ...app.spec, ha: true } };
  expect(haProtection(on)).toBe("protected");
  expect(
    haProtection({
      ...on,
      status: { ...on.status, ha: { relocations: [], protect_pending: "t" } },
    }),
  ).toBe("pending");
});

it("says why HA can't be turned on", () => {
  const app = vm("app", "running", { spec: { ...vm("app", "running").spec, node: "n1" } });
  expect(haBlock(app, [FENCED])).toBeNull();
  // 노드를 모르면 노드는 보지 않는다(서버가 본다).
  expect(haBlock(app, undefined)).toBeNull();
  expect(haBlock(app, [NODE])).toEqual({ key: "vmForm.haNodeOff", values: { node: "node-a" } });
  expect(haBlock({ ...app, spec: { ...app.spec, template: true } }, [FENCED])).toEqual({
    key: "vms.haList.template",
  });
  // 노드 로컬 풀의 ISO는 서버가 400으로 거절한다.
  const withIso = { ...app, spec: { ...app.spec, cdroms: [{ iso: "alpine" }] } };
  const local = pool("local");
  const nfs = pool("shared", { shared: true });
  expect(haBlock(withIso, [FENCED], [isoVolume("alpine", "local")], [local])).toEqual({
    key: "vms.haList.localIso",
    values: { iso: "alpine", pool: "local" },
  });
  expect(haBlock(withIso, [FENCED], [isoVolume("alpine", "shared")], [nfs])).toBeNull();
});

it("warns about a node-local disk without replication", () => {
  const app = vm("app", "running");
  const withDisk = {
    ...app,
    spec: { ...app.spec, disks: [{ volume: "root", bus: "virtio-blk" as const }] },
  };
  const local = pool("local");
  expect(haCaution(withDisk, [volume("root", "local")], [local])).toEqual({
    key: "vmForm.haNoReplica",
    values: { volume: "root", pool: "local" },
  });
  expect(
    haCaution(withDisk, [volume("root", "shared")], [pool("shared", { shared: true })]),
  ).toBeNull();
  expect(haCaution(withDisk, undefined, [local])).toBeNull();
  // 이중화한 VM은 보조 노드에 디스크 사본이 있다.
  const pair = { ...withDisk, spec: { ...withDisk.spec, ha: true, ft: {} } };
  expect(haCaution(pair, [volume("root", "local")], [local])).toBeNull();
  expect(replicationWarning(pair, [volume("root", "local")], [local])).toBeNull();
});

it("toggles HA from the list only when every node knows ha-live-enable", () => {
  expect(haToggleReady([FENCED], true)).toBe(true);
  expect(haToggleReady([FENCED, NODE], true)).toBe(false);
  expect(haToggleReady(undefined, true)).toBe(false);
  // 노드를 읽을 수 없으면 서버에 맡긴다.
  expect(haToggleReady(undefined, false)).toBe(true);
});
