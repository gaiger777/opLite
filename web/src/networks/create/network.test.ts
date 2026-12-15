// 네트워크 만들기 요청 고정물(계획 107 설계 §8.2): 영역 꼴 본문 `{name, zone, tag?, spec?: {subnets?, folder?, mtu?}}` — 영역
// 종류 넷, 주소 셋(DHCP·고정·관리 안 함), 공급자 VLAN·유동 범위, 폴더. 기본값·비슷하게 만들기·검사.
import type { Network } from "@/api/types";
import { NODE, zoneView } from "@/test/fixtures";
import { emptySubnetRow } from "@/sdn/subnets";
import {
  autoSubnet,
  emptyNetwork,
  fromNetwork,
  initialNetwork,
  networkErrors,
  networkFromRequest,
  networkRequest,
  pickableZones,
  withAddressing,
  withZone,
} from "@/networks/create/network";
import { suggestVni, zoneKeyOf, zoneOf } from "@/networks/zones";

const net = (name: string, spec: Network["spec"]): Network => ({
  id: `id-${name}`,
  name,
  revision: 1,
  labels: {},
  spec,
  status: {},
});

const BRIDGE = zoneView("bridge-vmbr0", { kind: "bridge", bridge: "vmbr0" });
const VXLAN = zoneView("vxlan", { kind: "vxlan" });
const OVERLAY = zoneView("overlay", { kind: "overlay" });
const PHYSNET = zoneView("physnet-ext", { kind: "physnet", physnet: "ext" });
const ZONES = [BRIDGE, VXLAN, OVERLAY, PHYSNET];

const world = {
  networks: [
    net("net-1", { vxlan: { vni: 120 } }),
    net("a", { sdn: {}, subnets: [{ cidr: "10.10.0.0/24" }, { cidr: "fd00::/64" }] }),
  ],
  nodes: [NODE],
  zones: ZONES,
  bridges: true,
};

describe("request bytes (zone form)", () => {
  it("builds a bridge network with or without a VLAN tag and no subnet", () => {
    const v = { ...emptyNetwork(""), name: "lan", zone: "bridge-vmbr0", tag: "10" };
    expect(JSON.stringify(networkRequest(v, world))).toBe(
      '{"name":"lan","zone":"bridge-vmbr0","tag":10}',
    );
    expect(networkRequest({ ...v, name: "wan", tag: "" }, world)).toEqual({
      name: "wan",
      zone: "bridge-vmbr0",
    });
  });

  it("builds a VXLAN network with a VNI, an optional MTU and DHCP subnets", () => {
    const v = withAddressing(
      { ...emptyNetwork(""), name: "ov", zone: "vxlan", tag: "100" },
      "dhcp",
      world,
    );
    expect(JSON.stringify(networkRequest(v, world))).toBe(
      JSON.stringify({
        name: "ov",
        zone: "vxlan",
        tag: 100,
        spec: {
          subnets: [
            {
              cidr: "10.10.1.0/24",
              gateway: "10.10.1.1",
              pools: [{ start: "10.10.1.100", end: "10.10.1.199" }],
            },
          ],
        },
      }),
    );
    expect(networkRequest({ ...v, addressing: "none", subnets: [], mtu: "8950" }, world)).toEqual({
      name: "ov",
      zone: "vxlan",
      tag: 100,
      spec: { mtu: 8950 },
    });
  });

  it("builds an overlay network with static IPv4 and IPv6 subnets and no tag", () => {
    const v = {
      ...emptyNetwork(""),
      name: "tenant",
      zone: "overlay",
      tag: "5",
      addressing: "static" as const,
      subnets: [
        {
          ...emptySubnetRow(),
          cidr: "10.10.0.0/24",
          dns: "10.0.0.53, 1.1.1.1",
          pools: "10.10.0.100-10.10.0.199",
        },
        { ...emptySubnetRow(), cidr: "fd00:10::/64" },
      ],
    };
    expect(JSON.stringify(networkRequest(v, world))).toBe(
      JSON.stringify({
        name: "tenant",
        zone: "overlay",
        spec: {
          subnets: [
            {
              cidr: "10.10.0.0/24",
              dhcp: false,
              dns_servers: ["10.0.0.53", "1.1.1.1"],
              pools: [{ start: "10.10.0.100", end: "10.10.0.199" }],
            },
            { cidr: "fd00:10::/64" },
          ],
        },
      }),
    );
  });

  it("builds a physnet network with a VLAN, DHCP turned on, floating ranges and a folder", () => {
    const v = {
      ...emptyNetwork("f1"),
      name: "ext",
      zone: "physnet-ext",
      tag: "100",
      addressing: "dhcp" as const,
      subnets: [
        {
          ...emptySubnetRow(true),
          cidr: "203.0.113.0/24",
          gateway: "203.0.113.1",
          floating: "203.0.113.100-203.0.113.199",
        },
      ],
    };
    expect(JSON.stringify(networkRequest(v, world))).toBe(
      JSON.stringify({
        name: "ext",
        zone: "physnet-ext",
        tag: 100,
        spec: {
          subnets: [
            {
              cidr: "203.0.113.0/24",
              gateway: "203.0.113.1",
              dhcp: true,
              floating_pools: [{ start: "203.0.113.100", end: "203.0.113.199" }],
            },
          ],
          folder: "f1",
        },
      }),
    );
  });
});

describe("checks", () => {
  it("reports reserved names, a missing zone, tag and MTU ranges and a missing subnet", () => {
    expect(networkErrors({ ...emptyNetwork(""), name: "user" }, world)).toEqual({
      name: "networks.errors.reserved",
      zone: "netCreate.errors.zone",
    });
    expect(
      networkErrors({ ...emptyNetwork(""), name: "a", zone: "bridge-vmbr0", tag: "0x10" }, world),
    ).toEqual({ tag: "networks.errors.vlan" });
    expect(
      networkErrors(
        { ...emptyNetwork(""), name: "a", zone: "vxlan", tag: "16777216", mtu: "1000" },
        world,
      ),
    ).toEqual({ tag: "networks.errors.vni", mtu: "networks.errors.mtu" });
    expect(
      networkErrors(
        { ...emptyNetwork(""), name: "a", zone: "bridge-vmbr0", addressing: "static" },
        world,
      ),
    ).toEqual({ subnets: "netCreate.errors.subnetNeeded" });
  });

  it("keeps tags inside the zone's range and blocks unusable zones", () => {
    const ranged = zoneView(
      "vx",
      { kind: "vxlan" },
      { spec: { tags: { start: 5000, end: 5001 } } },
    );
    const down = zoneView(
      "overlay",
      { kind: "overlay" },
      { usable: false, reason: "sdn_not_ready" },
    );
    const w = { ...world, zones: [ranged, down] };
    expect(networkErrors({ ...emptyNetwork(""), name: "a", zone: "vx", tag: "120" }, w)).toEqual({
      tag: "netCreate.errors.tagRange",
    });
    expect(networkErrors({ ...emptyNetwork(""), name: "a", zone: "overlay" }, w)).toEqual({
      zone: "zones.reason.sdn_not_ready",
    });
  });
});

describe("zones", () => {
  it("finds the zone of each network kind from its backing", () => {
    expect(zoneKeyOf({ bridge: "vmbr0", vlan: 10 })).toBe("bridge/vmbr0");
    expect(zoneKeyOf({ vxlan: { vni: 7 } })).toBe("vxlan");
    expect(zoneKeyOf({ sdn: {} })).toBe("overlay");
    expect(zoneKeyOf({ sdn: { provider: { physnet: "ext" } } })).toBe("physnet/ext");
    expect(zoneOf(net("x", { sdn: { provider: { physnet: "ext" } } }), ZONES)?.name).toBe(
      "physnet-ext",
    );
    expect(zoneOf(net("y", { bridge: "br9" }), ZONES)).toBeUndefined();
  });

  it("offers delegates only VXLAN and overlay zones", () => {
    expect(pickableZones({ zones: ZONES, bridges: false }).map((z) => z.name)).toEqual([
      "vxlan",
      "overlay",
    ]);
    expect(pickableZones({ zones: ZONES, bridges: true })).toHaveLength(4);
  });

  it("suggests the lowest free VNI in the zone's range, else the next after the used ones", () => {
    const ranged = zoneView("vx", { kind: "vxlan" }, { spec: { tags: { start: 120, end: 122 } } });
    expect(suggestVni(ranged, world.networks)).toBe(121);
    expect(suggestVni(VXLAN, world.networks)).toBe(121);
    const full = zoneView("vx", { kind: "vxlan" }, { spec: { tags: { start: 120, end: 120 } } });
    expect(suggestVni(full, world.networks)).toBeNull();
  });
});

describe("smart defaults", () => {
  it("picks the next name and the only usable zone", () => {
    expect(initialNetwork(world, "")).toMatchObject({ name: "net-2", zone: "" });
    const one = { ...world, zones: [VXLAN, { ...OVERLAY, usable: false }] };
    expect(initialNetwork(one, "")).toMatchObject({
      name: "net-2",
      zone: "vxlan",
      tag: "121",
      addressing: "dhcp",
    });
  });

  it("defaults to DHCP with the next free /24 on VXLAN and overlay, and not managed on bridge and physnet", () => {
    const v = withZone({ ...emptyNetwork(""), name: "n" }, OVERLAY, world);
    expect(v.addressing).toBe("dhcp");
    expect(v.subnets).toEqual([
      {
        ...emptySubnetRow(),
        cidr: "10.10.1.0/24",
        gateway: "10.10.1.1",
        pools: "10.10.1.100-10.10.1.199",
      },
    ]);
    const b = withZone(v, BRIDGE, world);
    expect(b).toMatchObject({ zone: "bridge-vmbr0", addressing: "none", subnets: [], tag: "" });
    // 물리망의 고정 주소는 실제 망이라 자동으로 채우지 않는다
    expect(withAddressing(b, "static", world).subnets).toEqual([]);
    expect(withAddressing(v, "none", world).subnets).toEqual([]);
    expect(autoSubnet([])?.cidr).toBe("10.10.0.0/24");
  });

  it("copies a network for 'create similar' with fresh unique values", () => {
    const source = net("tenant", {
      sdn: {},
      mtu: 1400,
      folder: "f9",
      subnets: [
        { cidr: "10.10.0.0/24", dns_servers: ["10.0.0.53"], gateway: "10.10.0.1" },
        { cidr: "fd00::/64" },
      ],
    });
    const v = fromNetwork(source, { ...world, networks: [...world.networks, source] }, "");
    expect(v).toMatchObject({
      name: "tenant-2",
      zone: "overlay",
      mtu: "1400",
      folder: "f9",
      addressing: "dhcp",
    });
    expect(v.subnets).toHaveLength(1);
    expect(v.subnets[0]).toMatchObject({
      cidr: "10.10.1.0/24",
      gateway: "10.10.1.1",
      dns: "10.0.0.53",
      saved: false,
    });
    const vx = fromNetwork(net("ov", { vxlan: { vni: 120 } }), world, "");
    expect(vx).toMatchObject({ name: "ov", zone: "vxlan", tag: "121", addressing: "none" });
    const ext = fromNetwork(
      net("ext", {
        sdn: { provider: { physnet: "ext", vlan: 100 } },
        subnets: [
          {
            cidr: "203.0.113.0/24",
            floating_pools: [{ start: "203.0.113.10", end: "203.0.113.20" }],
          },
        ],
      }),
      world,
      "",
    );
    expect(ext).toMatchObject({ zone: "physnet-ext", tag: "100", addressing: "static" });
    expect(ext.subnets[0]).toMatchObject({ cidr: "203.0.113.0/24", floating: "", dhcp: false });
  });

  it("reads an assistant draft in the zone form and in the old form", () => {
    const v = networkFromRequest(
      { name: "t", zone: "vxlan", tag: 300, spec: { subnets: [{ cidr: "10.30.0.0/24" }] } },
      initialNetwork(world, ""),
      world,
    );
    expect(v).toMatchObject({ name: "t", zone: "vxlan", tag: "300", addressing: "dhcp" });
    const old = networkFromRequest(
      { name: "lan", spec: { bridge: "vmbr0", vlan: 20 } },
      initialNetwork(world, ""),
      world,
    );
    expect(old).toMatchObject({ name: "lan", zone: "bridge-vmbr0", tag: "20" });
  });
});
