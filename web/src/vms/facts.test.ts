import type { Vm } from "@/api/types";
import { vm } from "@/test/fixtures";
import { createdOf, disksOf, ipFacts, networksOf, osOf, tagsOf } from "@/vms/facts";

const nic = { network: "blue", model: "virtio" as const, mac: null };
const running = (extra: Partial<Vm["spec"]> = {}) =>
  vm("a", "running", { spec: { ...vm("a", "running").spec, nics: [nic], ...extra } });
const answered = (ips: string[], os?: string) => ({
  state: "answered" as const,
  info: {
    collected_at: 1,
    ...(os && { os: { name: os } }),
    interfaces: [{ name: "eth0", addresses: ips.map((ip) => ({ ip, prefix: 24 })) }],
  },
});

it("gives the addresses or the reason they are unknown", () => {
  const agent = { guest_agent: { freeze_fs: true } };
  expect(ipFacts(vm("a", "running"), undefined)).toEqual({ addresses: [], reason: "noNic" });
  const off = vm("a", "stopped", { spec: { ...vm("a", "stopped").spec, nics: [nic] } });
  expect(ipFacts(off, undefined).reason).toBe("stopped");
  // 꺼진 VM의 옛 답은 쓰지 않는다
  expect(ipFacts(off, answered(["10.0.0.1"])).reason).toBe("stopped");
  expect(ipFacts(running(), undefined).reason).toBe("noAgent");
  expect(ipFacts(running(agent), undefined).reason).toBe("reading");
  expect(ipFacts(running(agent), { state: "no_agent" }).reason).toBe("silent");
  expect(ipFacts(running(agent), { state: "unreachable" }).reason).toBe("unknown");
  expect(ipFacts(running(agent), answered(["127.0.0.1"])).reason).toBe("none");
  expect(ipFacts(running(agent), answered(["127.0.0.1", "10.0.0.5", "fd00::5"]))).toEqual({
    addresses: ["10.0.0.5", "fd00::5"],
    reason: null,
  });
  // 고정 주소(cloud-init)는 꺼져 있어도 안다
  const fixed = vm("a", "stopped", {
    spec: {
      ...vm("a", "stopped").spec,
      nics: [nic],
      cloud_init: { networks: [{ ipv4: { mode: "static", address: "192.168.1.9/24" } }] },
    },
  });
  expect(ipFacts(fixed, undefined)).toEqual({ addresses: ["192.168.1.9"], reason: null });
});

it("reads networks, disks, labels, OS and the creation time", () => {
  const v = vm("a", "running", {
    labels: { env: "prod", "orbivisor.io/managed-by": "terraform", flag: "" },
    spec: {
      ...vm("a", "running").spec,
      nics: [nic, { ...nic, network: "green" }, nic],
      disks: [
        { volume: "a-root", bus: "virtio-blk" },
        { volume: "a-data", bus: "virtio-blk" },
      ],
    },
  });
  expect(networksOf(v)).toEqual(["blue", "green"]);
  expect(
    disksOf(
      v,
      new Map([
        ["a-root", 10],
        ["a-data", 5],
      ]),
    ),
  ).toEqual({ count: 2, bytes: 15 });
  expect(disksOf(v, null)).toEqual({ count: 2, bytes: null });
  expect(tagsOf(v)).toEqual(["env=prod", "flag"]);
  expect(osOf(v, answered([], "Alpine Linux"))).toBe("Alpine Linux");
  expect(osOf(v, { state: "no_agent" })).toBeNull();
  // 리소스 id(UUIDv7)의 앞 48비트가 만든 시각(ms)
  expect(createdOf(vm("a", "running")).getTime()).toBe(0x019a0f3c0000);
});
