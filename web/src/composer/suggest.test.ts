import type { Network, Node } from "@/api/types";
import {
  fromUrl,
  nameFrom,
  nextFreeCidr,
  nextFreeIp,
  nextFreeVni,
  quietTime,
  roomiestNode,
  roomiestPool,
  toName,
  uniqueName,
} from "@/composer/suggest";
import { NODE, pool, poolState, sdnNetwork } from "@/test/fixtures";

const GIB = 1024 ** 3;

function node(
  id: string,
  name: string,
  pools: Record<string, number>,
  extra: Partial<Node["status"]> = {},
): Node {
  return {
    ...NODE,
    id,
    name,
    status: {
      ...NODE.status,
      ...extra,
      pools: Object.fromEntries(
        Object.entries(pools).map(([p, free]) => [
          p,
          poolState(p, { available_bytes: free * GIB }),
        ]),
      ),
    },
  };
}

describe("roomiestPool", () => {
  const nodes = [node("n1", "node-a", { a: 10, b: 50 }), node("n2", "node-b", { a: 80 })];

  it("picks the pool with the most free space a node reported", () => {
    const got = roomiestPool([pool("a"), pool("b")], nodes);
    expect(got?.value.name).toBe("a");
    expect(got?.why).toBe("roomiestPool");
    expect(got?.vars?.free).toBe(80 * GIB);
  });

  it("counts only the given node and the pools usable there", () => {
    expect(roomiestPool([pool("a"), pool("b")], nodes, { node: "n1" })?.value.name).toBe("b");
    expect(roomiestPool([pool("a", { nodes: ["n2"] }), pool("b")], nodes, { node: "n1" })).toEqual({
      value: expect.objectContaining({ name: "b" }),
      why: "onlyOne",
    });
  });

  it("puts shared pools first on a tie", () => {
    const tie = [node("n1", "node-a", { local: 20, nfs: 20 })];
    const shared = pool("nfs", { backend: { kind: "nfs", server: "f", export: "/x" } });
    expect(roomiestPool([pool("local"), shared], tie)?.value.name).toBe("nfs");
  });

  it("leaves backup pools for backups unless nothing else is there", () => {
    // 백업 풀 bk가 가장 넓어도 디스크 자리는 a
    const roomy = [node("n1", "node-a", { a: 10, bk: 90 })];
    const bk = pool("bk", { backups: true });
    expect(roomiestPool([pool("a"), bk], roomy)).toEqual({
      value: expect.objectContaining({ name: "a" }),
      why: "roomiestPool",
      vars: { free: 10 * GIB },
    });
    // 백업 풀만 있으면(백업 흐름 — `backupPools`) 그중 가장 넓은 것
    expect(roomiestPool([bk, pool("bk2", { backups: true })], roomy)?.value.name).toBe("bk");
  });

  it("takes the only usable pool and gives up when none is", () => {
    const backups = (p: ReturnType<typeof pool>) => p.spec.backups === true;
    expect(
      roomiestPool([pool("a"), pool("bk", { backups: true })], nodes, { ok: backups })?.why,
    ).toBe("onlyOne");
    expect(roomiestPool([pool("a")], nodes, { ok: () => false })).toBeNull();
    expect(roomiestPool([], nodes)).toBeNull();
  });
});

describe("roomiestNode", () => {
  const a = node("n1", "node-a", {});
  const b = node("n2", "node-b", {}, { memory_mib: 32768 });
  const off = node("n3", "node-c", {}, { online: false, memory_mib: 65536 });

  it("picks the online node with the most free memory", () => {
    expect(roomiestNode([a, b, off])?.value.name).toBe("node-b");
    expect(roomiestNode([a, b], { "node-a": 30000, "node-b": 1000 })?.value.name).toBe("node-a");
  });

  it("skips nodes in maintenance and says when only one is left", () => {
    const busy = { ...b, spec: { ...b.spec, maintenance: true } };
    expect(roomiestNode([a, busy, off])).toEqual({ value: a, why: "onlyOne" });
    expect(roomiestNode([off])).toBeNull();
  });
});

describe("nextFreeCidr", () => {
  it("starts in 10.10.0.0/16 with gateway .1 and a DHCP pool on an empty cluster", () => {
    expect(nextFreeCidr([])).toEqual({
      value: {
        cidr: "10.10.0.0/24",
        gateway: "10.10.0.1",
        pool: { start: "10.10.0.100", end: "10.10.0.199" },
      },
      why: "nextFreeCidr",
      vars: { block: "10.10.0.0/16" },
    });
  });

  it("stays in the private block in use and skips overlapping subnets", () => {
    const nets = [
      sdnNetwork("a", [{ cidr: "192.168.0.0/24" }]),
      // 더 큰 서브넷이 다음 둘을 덮는다
      sdnNetwork("b", [{ cidr: "192.168.2.0/23" }]),
      sdnNetwork("c", [{ cidr: "192.168.1.128/25" }]),
    ];
    expect(nextFreeCidr(nets)?.value.cidr).toBe("192.168.4.0/24");
  });

  it("skips IPv6 subnets", () => {
    const nets = [sdnNetwork("v6", [{ cidr: "fd00::/64" }, { cidr: "10.10.0.0/24" }])];
    expect(nextFreeCidr(nets)?.value.cidr).toBe("10.10.1.0/24");
  });

  it("returns null when the block is full", () => {
    const nets = [sdnNetwork("all", [{ cidr: "10.20.0.0/16" }])];
    expect(nextFreeCidr(nets, { within: "10.20.0.0/16" })).toBeNull();
    // 다른 접두사: 게이트웨이는 있고 DHCP 풀은 없다
    expect(nextFreeCidr([], { prefix: 28, within: "10.30.0.0/24" })?.value).toEqual({
      cidr: "10.30.0.0/28",
      gateway: "10.30.0.1",
    });
  });
});

it("gives the next VNI after the largest, from 100", () => {
  const vx = (name: string, vni: number) =>
    ({ name, spec: { vxlan: { vni } } }) as unknown as Network;
  expect(nextFreeVni([])).toBe(100);
  expect(nextFreeVni([vx("a", 5)])).toBe(100);
  expect(nextFreeVni([vx("a", 120), vx("b", 101), sdnNetwork("s")])).toBe(121);
});

describe("nextFreeIp", () => {
  const range = { start: "203.0.113.10", end: "203.0.113.12" };

  it("gives the first unused address up to the end of the range", () => {
    expect(nextFreeIp([range], [])).toBe("203.0.113.10");
    expect(nextFreeIp([range], ["203.0.113.10", "203.0.113.11"])).toBe("203.0.113.12");
  });

  it("moves to the next range, skips IPv6 and returns null when all are used", () => {
    const next = { start: "203.0.113.20", end: "203.0.113.20" };
    const used = ["203.0.113.10", "203.0.113.11", "203.0.113.12"];
    expect(nextFreeIp([{ start: "fd00::1", end: "fd00::9" }, range, next], used)).toBe(
      "203.0.113.20",
    );
    expect(nextFreeIp([range], used)).toBeNull();
  });
});

describe("names", () => {
  it("fits the server's name rule", () => {
    expect(toName("My Web_Server!")).toBe("my-web-server");
    expect(toName("--")).toBe("");
    expect(toName("x".repeat(80))).toHaveLength(63);
  });

  it("adds -2, -3 to a taken name and keeps 63 characters", () => {
    expect(uniqueName("web", [])).toBe("web");
    expect(uniqueName("web", ["web", "web-2"])).toBe("web-3");
    expect(uniqueName("", [])).toBe("new");
    const long = "a".repeat(63);
    expect(uniqueName(long, [long])).toBe(`${"a".repeat(61)}-2`);
  });

  it("names each kind its own way", () => {
    expect(nameFrom("clone", { taken: ["web-clone"], source: "web" })).toBe("web-clone-2");
    expect(nameFrom("snapshot", { taken: [], now: new Date(2026, 11, 6, 9, 5) })).toBe(
      "20261206-0905",
    );
    expect(nameFrom("volume", { taken: ["data-1", "data-3"] })).toBe("data-2");
    expect(nameFrom("network", { taken: [] })).toBe("net-1");
    expect(nameFrom("backup-job", { taken: [], target: "Web VMs" })).toBe("daily-web-vms");
    expect(nameFrom("router", { taken: ["router"] })).toBe("router-2");
  });
});

describe("quietTime", () => {
  it("starts at 01:00 and keeps 30 minutes from other schedules", () => {
    expect(quietTime([])).toEqual({ value: "01:00", why: "quietNight" });
    expect(quietTime(["01:00", "01:20"]).value).toBe("02:00");
    // 자정을 넘는 거리도 센다
    expect(quietTime(["00:45"]).value).toBe("01:30");
  });

  it("goes past the night when it is full", () => {
    const night = Array.from(
      { length: 12 },
      (_, i) => `0${Math.floor((60 + i * 30) / 60)}:${i % 2 ? "30" : "00"}`,
    );
    expect(quietTime(night)).toEqual({ value: "07:00", why: "quietDay" });
    const all = Array.from(
      { length: 48 },
      (_, i) => `${String(Math.floor(i / 2)).padStart(2, "0")}:${i % 2 ? "30" : "00"}`,
    );
    expect(quietTime(all)).toEqual({ value: "01:00", why: "quietBusy" });
  });
});

it.each([
  [
    "https://cloud-images.ubuntu.com/noble/current/noble-server-cloudimg-arm64.img",
    { os: "ubuntu", version: "24.04", arch: "aarch64", format: "qcow2" },
  ],
  [
    "https://cloud-images.ubuntu.com/releases/22.04/release/ubuntu-22.04-server-cloudimg-amd64.img",
    { os: "ubuntu", version: "22.04", arch: "x86_64", format: "qcow2" },
  ],
  [
    "https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-generic-amd64.qcow2",
    { os: "debian", version: "12", arch: "x86_64", format: "qcow2" },
  ],
  [
    "https://dl.rockylinux.org/pub/rocky/9/images/x86_64/Rocky-9-GenericCloud-Base.latest.x86_64.qcow2",
    { os: "rocky", version: "9", arch: "x86_64", format: "qcow2" },
  ],
  [
    "https://repo.almalinux.org/almalinux/9/cloud/aarch64/images/AlmaLinux-9-GenericCloud-latest.aarch64.qcow2",
    { os: "almalinux", version: "9", arch: "aarch64", format: "qcow2" },
  ],
  [
    "https://download.fedoraproject.org/pub/fedora/linux/releases/41/Cloud/x86_64/images/Fedora-Cloud-Base-Generic-41-1.4.x86_64.qcow2",
    { os: "fedora", version: "41", arch: "x86_64", format: "qcow2" },
  ],
  [
    "https://cloud.centos.org/centos/9-stream/x86_64/images/CentOS-Stream-GenericCloud-9-latest.x86_64.qcow2",
    { os: "centos", version: "9", arch: "x86_64", format: "qcow2" },
  ],
  [
    "https://dl-cdn.alpinelinux.org/alpine/v3.20/releases/cloud/nocloud_alpine-3.20.3-x86_64-bios-cloudinit-r0.qcow2",
    { os: "alpine", version: "3.20", arch: "x86_64", format: "qcow2" },
  ],
  [
    "https://example.com/iso/Win11_23H2_Korean_x64.iso",
    { os: "windows", version: "11", arch: "x86_64", format: "iso" },
  ],
  [
    "https://example.com/images/openSUSE-Leap-15.6.x86_64-NoCloud.raw.xz",
    { os: "opensuse", version: "15.6", arch: "x86_64", format: "raw" },
  ],
])("guesses the image of %s", (url, want) => {
  expect(fromUrl(url)).toEqual(expect.objectContaining(want));
});

it("guesses nothing it cannot see", () => {
  expect(fromUrl("https://example.com/disk.bin")).toEqual({ file: "disk.bin" });
  expect(fromUrl("not a url/thing.qcow2")).toEqual({ file: "thing.qcow2", format: "qcow2" });
});
