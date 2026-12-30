import {
  cephRoles,
  confirmWipe,
  DEFAULT_POLICY,
  defaultSize,
  deviceClasses,
  diskChoice,
  healthTone,
  isManagedPool,
  monWarning,
  nodeLoss,
  osdHosts,
  pgSummary,
  poolEstimate,
  topologyDomains,
  publicNetworkFor,
  recoveryProgress,
  sameNodePath,
  sizeWarning,
} from "@/ceph/ceph";
import type { OsdReport } from "@/api/types";
import { CEPH, CEPH_STATUS, DISKS, NET_NODE, NODE, pool } from "@/test/fixtures";

it("maps the Ceph health to a tone", () => {
  expect(healthTone("HEALTH_OK")).toBe("ok");
  expect(healthTone("HEALTH_WARN")).toBe("warn");
  expect(healthTone("HEALTH_ERR")).toBe("err");
  expect(healthTone("")).toBe("unknown");
});

it("groups OSDs by host in name and id order", () => {
  const hosts = osdHosts(CEPH_STATUS);
  expect(hosts.map((h) => [h.host, h.osds.map((o) => o.id), h.up])).toEqual([
    ["node-a", [0, 1], 1],
    ["node-b", [2, 3], 2],
  ]);
  expect(osdHosts({ ...CEPH_STATUS, osds: [] })).toEqual([]);
});

it("summarises placement group states, most first", () => {
  expect(pgSummary(CEPH_STATUS.pgs)).toEqual([
    { state: "active+clean", count: 120, percent: (120 * 100) / 129, clean: true },
    { state: "active+undersized", count: 9, percent: (9 * 100) / 129, clean: false },
  ]);
  expect(pgSummary({ total: 0, states: [] })).toEqual([]);
});

it("defaults the pool size to min(3, hosts) and warns about 1 and 2", () => {
  expect([0, 1, 2, 3, 7].map(defaultSize)).toEqual([1, 1, 2, 3, 3]);
  expect(sizeWarning(1)).toBe("ceph.pool.sizeOne");
  expect(sizeWarning(2)).toBe("ceph.pool.sizeTwo");
  expect(sizeWarning(3)).toBeNull();
});

it("warns about an even number of monitors", () => {
  expect([1, 2, 3, 4, 5].map(monWarning)).toEqual([
    null,
    "ceph.mon.even",
    null,
    "ceph.mon.even",
    null,
  ]);
});

it("says whether a disk can take an OSD", () => {
  expect(DISKS.map(diskChoice)).toEqual([
    { kind: "blocked", reason: "system disk (/ is on it)" },
    { kind: "available" },
    { kind: "wipe", reasons: ["gpt partition table", "ext4 filesystem"] },
  ]);
});

it("accepts the device path, its name or its by-id link to confirm a wipe", () => {
  const [, sdb] = DISKS;
  for (const ok of ["/dev/sdb", "sdb", " sdb ", "/dev/disk/by-id/wwn-0x5000c500a1b2c3d4"]) {
    expect(confirmWipe(sdb!, ok)).toBe(true);
  }
  for (const bad of ["", "/dev/sdc", "sd", "dev/sdb", "wwn-0x5000c500a1b2c3d4"]) {
    expect(confirmWipe(sdb!, bad)).toBe(false);
  }
});

it("fills the public network from the interface holding the node's address", () => {
  // NET_NODE의 주소 10.0.0.1은 vmbr0의 10.0.0.1/24에 있다.
  expect(publicNetworkFor(NET_NODE)).toBe("10.0.0.0/24");
  expect(
    publicNetworkFor({ ...NET_NODE, spec: { ...NET_NODE.spec, address: "10.0.0.1:8443" } }),
  ).toBe("10.0.0.0/24");
  // 인터페이스가 없거나, 주소가 이름이거나 IPv6면 채우지 않는다(서버가 정한다).
  expect(publicNetworkFor(NODE)).toBe("");
  expect(
    publicNetworkFor({ ...NET_NODE, spec: { ...NET_NODE.spec, address: "node-a:8443" } }),
  ).toBe("");
  expect(
    publicNetworkFor({ ...NET_NODE, spec: { ...NET_NODE.spec, address: "[fd00::1]:8443" } }),
  ).toBe("");
  const wide = {
    ...NET_NODE,
    spec: { ...NET_NODE.spec, address: "172.16.5.9:8443" },
    status: {
      ...NET_NODE.status,
      interfaces: [{ name: "eth0", kind: "ethernet", state: "up", addresses: ["172.16.5.9/12"] }],
    },
  } as typeof NET_NODE;
  expect(publicNetworkFor(wide)).toBe("172.16.0.0/12");
});

it("lists the Ceph daemons of a node", () => {
  expect(cephRoles(CEPH, "n1")).toEqual(["mon", "mgr", "osd"]);
  expect(cephRoles(CEPH, "n3")).toEqual(["mon"]);
  expect(cephRoles({ ...CEPH, mds: ["n3"] }, "n3")).toEqual(["mon", "mds"]);
  expect(cephRoles(CEPH, "n9")).toEqual([]);
  expect(cephRoles(null, "n1")).toEqual([]);
});

it("knows the storage pools of the managed Ceph by their configuration", () => {
  const managed = pool("vms", {
    backend: { kind: "rbd", pool: "vmpool", user: "orbivisor", conf: "/etc/opl/ceph/ceph.conf" },
  });
  const outside = pool("ext", { backend: { kind: "rbd", pool: "rbd" } });
  // 이름 바꾸기 앞에 저장된 풀(옛 /etc/opl)도, 새 이름의 풀도 관리 풀이다.
  expect(isManagedPool(managed, CEPH)).toBe(true);
  const renamed = pool("vms2", {
    backend: {
      kind: "rbd",
      pool: "vmpool",
      user: "orbivisor",
      conf: "/etc/orbivisor/ceph/ceph.conf",
    },
  });
  expect(isManagedPool(renamed, CEPH)).toBe(true);
  expect(sameNodePath("/etc/opl-ceph/x", "/etc/orbivisor-ceph/x")).toBe(false);
  expect(isManagedPool(outside, CEPH)).toBe(false);
  const files = pool("files", {
    backend: { kind: "cephfs", fs: "files", conf: "/etc/orbivisor/ceph/ceph.conf" },
  });
  expect(isManagedPool(files, CEPH)).toBe(true);
  expect(isManagedPool(managed, null)).toBe(false);
  expect(isManagedPool(pool("local"), CEPH)).toBe(false);
});

// 계획 130-4: 풀 작성기의 셈 — 정책에 맞는 up·in OSD의 자리 수, 쓸 수 있는 용량, 견디는 노드 장애 수
it("estimates the usable space and the node failures a pool survives", () => {
  const osd = (id: number, host: string, cls: string, up = true): OsdReport => ({
    ...CEPH_STATUS.osds[0]!,
    id,
    host,
    class: cls,
    up,
    in: true,
    total_bytes: 100,
  });
  const osds = [
    osd(0, "a", "hdd"),
    osd(1, "a", "ssd"),
    osd(2, "b", "ssd"),
    osd(3, "c", "ssd"),
    osd(4, "d", "hdd", false),
  ];
  expect(deviceClasses(osds)).toEqual(["hdd", "ssd"]);
  expect(poolEstimate(osds, 3, DEFAULT_POLICY)).toEqual({
    places: 3,
    needed: 3,
    rawBytes: 400,
    usableBytes: 400 / 3,
    serving: 1,
    durable: 2,
  });
  const ec = poolEstimate(osds, 3, { ...DEFAULT_POLICY, ec: { k: 2, m: 1 }, deviceClass: "ssd" });
  expect(ec).toMatchObject({ places: 3, needed: 3, rawBytes: 300, usableBytes: 200 });
  expect([ec.serving, ec.durable]).toEqual([0, 1]);
  // 장애 영역 osd는 OSD 수를 세고 노드 장애를 견딘다고 하지 않는다.
  expect(poolEstimate(osds, 2, { ...DEFAULT_POLICY, domain: "osd" })).toMatchObject({
    places: 4,
    serving: 0,
    durable: 0,
  });
  // 계획 131-2: 랙은 랙 아래 OSD의 랙 수(랙 밖 호스트는 세지 않는다)
  const racked = osds.map((o) => (o.host === "c" ? o : { ...o, crush: { rack: `r-${o.host}` } }));
  expect(topologyDomains(osds)).toEqual([]);
  expect(topologyDomains(racked)).toEqual(["rack"]);
  expect(poolEstimate(racked, 2, { ...DEFAULT_POLICY, domain: "rack" })).toMatchObject({
    places: 2,
    serving: 1,
    durable: 1,
  });
});

it("shows recovery progress and time left at the current speed", () => {
  const none = {
    degraded_objects: 0,
    degraded_total: 600,
    misplaced_objects: 0,
    misplaced_total: 600,
    unfound_objects: 0,
    recovering_bytes_per_sec: 0,
    recovering_objects_per_sec: 0,
  };
  expect(recoveryProgress(none)).toBeNull();
  expect(recoveryProgress(undefined)).toBeNull();
  expect(
    recoveryProgress({
      ...none,
      degraded_objects: 30,
      misplaced_objects: 6,
      recovering_bytes_per_sec: 1048576,
      recovering_objects_per_sec: 4,
    }),
  ).toEqual({ degraded: 5, misplaced: 1, unfound: 0, bytesPerSec: 1048576, etaSec: 9 });
  expect(recoveryProgress({ ...none, degraded_objects: 1 })?.etaSec).toBeNull();
});

it("says what losing the biggest node would do", () => {
  // node-a·node-b에 up·in OSD가 20 GiB씩, 3 GiB 사용, 풀은 size 2
  expect(nodeLoss(CEPH_STATUS)).toEqual({
    host: "node-a",
    usedAfter: 3221225472 / 21474836480,
    noRoom: [".mgr", "vmpool"],
  });
  const one = { ...CEPH_STATUS, osds: CEPH_STATUS.osds.filter((o) => o.host === "node-a") };
  expect(nodeLoss(one)).toBeNull();
  const third = { ...CEPH_STATUS.osds[0]!, id: 9, host: "node-c" };
  const full = {
    ...CEPH_STATUS,
    osds: [...CEPH_STATUS.osds, third],
    usage: { ...CEPH_STATUS.usage, used_bytes: 40 * 2 ** 30 },
  };
  expect(nodeLoss(full)).toMatchObject({ noRoom: [], usedAfter: 1 });
});
