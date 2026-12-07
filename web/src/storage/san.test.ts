import { NODE, pool, poolState, vm, volume } from "@/test/fixtures";
import { poolFormats } from "@/storage/pools";
import {
  chapBody,
  chapErrors,
  clusterHas,
  EMPTY_CHAP,
  extraPortalError,
  hasSharedLvmQcow2,
  ISCSI_CHAP,
  LVM_SHARED_QCOW2,
  lockHostClashes,
  rawSharedLvmDisk,
} from "@/storage/san";

const withFeatures = (features: string[], id = "n1") => ({
  ...NODE,
  id,
  status: { ...NODE.status, features },
});
const san = pool("san", { backend: { kind: "lvm-shared", vg: "san" } });

it("knows a feature only when every node has it", () => {
  expect(clusterHas([withFeatures([ISCSI_CHAP])], ISCSI_CHAP)).toBe(true);
  expect(clusterHas([withFeatures([ISCSI_CHAP]), withFeatures([], "n2")], ISCSI_CHAP)).toBe(false);
  expect(clusterHas([NODE], ISCSI_CHAP)).toBe(false);
  expect(clusterHas([], ISCSI_CHAP)).toBe(false);
  expect(clusterHas(null, ISCSI_CHAP)).toBe(false);
});

it("checks CHAP like the server and sends mutual only when chosen", () => {
  const good = { ...EMPTY_CHAP, user: "node", secret: "s3cret-s3cret" };
  expect(chapErrors(good)).toEqual({});
  expect(chapErrors({ ...good, user: "" })).toEqual({ user: "san.errors.user" });
  expect(chapErrors({ ...good, user: "a b" })).toEqual({ user: "san.errors.user" });
  expect(chapErrors({ ...good, secret: "short" })).toEqual({ secret: "san.errors.secret" });
  expect(chapErrors({ ...good, secret: "x".repeat(256) })).toEqual({ secret: "san.errors.secret" });
  expect(chapErrors({ ...good, secret: "twelve chars" })).toEqual({ secret: "san.errors.secret" });
  // 상호 비밀은 단방향 비밀과 달라야 한다
  const mutual = { ...good, mutual: true, mutualUser: "san", mutualSecret: "s3cret-s3cret" };
  expect(chapErrors(mutual)).toEqual({ mutualSecret: "san.errors.sameSecret" });
  expect(chapErrors({ ...mutual, mutualUser: "" })).toEqual({
    mutualUser: "san.errors.user",
    mutualSecret: "san.errors.sameSecret",
  });
  // 상호를 고르지 않았으면 상호 칸은 보지 않고 보내지 않는다
  expect(chapBody({ ...good, mutualUser: "x" })).toEqual({ user: "node", secret: "s3cret-s3cret" });
  expect(chapBody({ ...mutual, mutualSecret: "other-secret!" })).toEqual({
    user: "node",
    secret: "s3cret-s3cret",
    mutual: { user: "san", secret: "other-secret!" },
  });
});

it("checks extra portals like the server", () => {
  expect(extraPortalError("10.0.2.9:3260", [], "10.0.0.5:3260")).toBeUndefined();
  expect(extraPortalError("bad portal", [], "x")).toBe("pools.errors.portal");
  expect(extraPortalError("10.0.0.5:3260", [], "10.0.0.5:3260")).toBe("san.errors.portalPrimary");
  expect(extraPortalError("b:1", ["b:1"], "a")).toBe("san.errors.portalTaken");
  const seven = Array.from({ length: 7 }, (_, i) => `p${i}:3260`);
  expect(extraPortalError("p7:3260", seven, "a")).toBe("san.errors.portalMax");
});

it("finds nodes sharing a host_id on the same volume group", () => {
  const vg = (uuid: string, host_id?: number) => ({
    ...poolState("san"),
    shared_vg: { uuid, lock_type: "sanlock", ...(host_id !== undefined && { host_id }) },
  });
  expect(
    lockHostClashes([
      { name: "a", state: vg("U1", 1) },
      { name: "b", state: vg("U1", 2) },
      { name: "c", state: vg("U1", 1) },
      // 다른 VG의 같은 host_id·모르는 host_id·알린 것 없음은 겹침이 아니다
      { name: "d", state: vg("U2", 2) },
      { name: "e", state: vg("U1") },
      { name: "f", state: undefined },
    ]),
  ).toEqual([{ hostId: 1, nodes: ["a", "c"] }]);
});

it("offers qcow2 on shared LVM only when every node knows it", () => {
  expect(poolFormats(san)).toEqual(["raw"]);
  expect(poolFormats(san, true)).toEqual(["qcow2", "raw"]);
  // 다른 풀은 그대로
  expect(poolFormats(pool("local"), true)).toEqual(["qcow2", "raw"]);
  expect(
    poolFormats(pool("fast", { backend: { kind: "lvm-thin", vg: "vg0", thinpool: "tp" } }), true),
  ).toEqual(["raw"]);
  expect(LVM_SHARED_QCOW2).toBe("lvm-shared-qcow2");
});

it("finds shared LVM qcow2 and raw disks of a VM", () => {
  const raw = {
    ...volume("db", "san"),
    spec: { ...volume("db", "san").spec, format: "raw" as const },
  };
  const q = volume("web", "san");
  const local = volume("logs", "local");
  const withDisks = (...names: string[]) => {
    const v = vm("x", "running");
    return {
      ...v,
      spec: { ...v.spec, disks: names.map((n) => ({ volume: n, bus: "virtio-blk" as const })) },
    };
  };
  const pools = [san, pool("local")];
  const volumes = [raw, q, local];
  expect(hasSharedLvmQcow2(withDisks("logs", "web"), volumes, pools)).toBe(true);
  expect(hasSharedLvmQcow2(withDisks("logs", "db"), volumes, pools)).toBe(false);
  expect(rawSharedLvmDisk(withDisks("web", "db"), volumes, pools)).toBe("db");
  expect(rawSharedLvmDisk(withDisks("web", "logs"), volumes, pools)).toBeUndefined();
});
