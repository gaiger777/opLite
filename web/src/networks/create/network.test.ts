// 네트워크 만들기 요청 고정물(만들기 개편 설계 §15 "요청 바이트 같음"): 옛 만들기 서랍의 시험이 보던 본문 그대로 — 종류 넷,
// 서브넷 IPv4/6, 공급자 VLAN·유동 범위, 폴더.
import type { Network } from "@/api/types";
import { NODE } from "@/test/fixtures";
import { emptySubnetRow } from "@/sdn/subnets";
import {
  autoSubnet,
  emptyNetwork,
  fromNetwork,
  initialNetwork,
  networkErrors,
  networkRequest,
  withKind,
} from "@/networks/create/network";

const net = (name: string, spec: Network["spec"]): Network => ({
  id: `id-${name}`,
  name,
  revision: 1,
  labels: {},
  spec,
  status: {},
});

describe("request bytes (same as the old create sheet)", () => {
  it("builds a bridge network with or without a VLAN tag", () => {
    const v = { ...emptyNetwork("bridge", ""), name: "lan", bridge: "vmbr0", vlan: "10" };
    expect(JSON.stringify(networkRequest(v))).toBe(
      JSON.stringify({ name: "lan", spec: { bridge: "vmbr0", vlan: 10 } }),
    );
    expect(networkRequest({ ...v, name: "wan", vlan: "" })).toEqual({
      name: "wan",
      spec: { bridge: "vmbr0", vlan: null },
    });
  });

  it("builds a VXLAN network with an optional MTU and ignores bridge fields", () => {
    const v = { ...emptyNetwork("vxlan", ""), name: "ov", vni: "100", bridge: "vmbr0", vlan: "3" };
    expect(JSON.stringify(networkRequest(v))).toBe('{"name":"ov","spec":{"vxlan":{"vni":100}}}');
    expect(JSON.stringify(networkRequest({ ...v, name: "jumbo", vni: "7", mtu: "8950" }))).toBe(
      '{"name":"jumbo","spec":{"vxlan":{"vni":7},"mtu":8950}}',
    );
  });

  it("builds an SDN network with IPv4 and IPv6 subnets", () => {
    const v = {
      ...emptyNetwork("sdn", ""),
      name: "tenant",
      subnets: [
        {
          ...emptySubnetRow(),
          cidr: "10.10.0.0/24",
          dhcp: false,
          dns: "10.0.0.53, 1.1.1.1",
          pools: "10.10.0.100-10.10.0.199",
        },
        { ...emptySubnetRow(), cidr: "fd00:10::/64" },
      ],
    };
    expect(JSON.stringify(networkRequest(v))).toBe(
      JSON.stringify({
        name: "tenant",
        spec: {
          sdn: {},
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
    // 서브넷 없는 SDN
    expect(JSON.stringify(networkRequest({ ...v, subnets: [] }))).toBe(
      '{"name":"tenant","spec":{"sdn":{}}}',
    );
  });

  it("builds a provider network with a physnet, VLAN, floating ranges and a folder", () => {
    const v = {
      ...emptyNetwork("provider", "f1"),
      name: "ext",
      physnet: "ext",
      vlan: "100",
      subnets: [
        {
          ...emptySubnetRow(true),
          cidr: "203.0.113.0/24",
          gateway: "203.0.113.1",
          floating: "203.0.113.100-203.0.113.199",
        },
      ],
    };
    expect(JSON.stringify(networkRequest(v))).toBe(
      JSON.stringify({
        name: "ext",
        spec: {
          sdn: { provider: { physnet: "ext", vlan: 100 } },
          subnets: [
            {
              cidr: "203.0.113.0/24",
              gateway: "203.0.113.1",
              floating_pools: [{ start: "203.0.113.100", end: "203.0.113.199" }],
            },
          ],
          folder: "f1",
        },
      }),
    );
  });
});

describe("checks (same as the old create sheet)", () => {
  it("reports reserved names, bridge rules, VNI and MTU ranges", () => {
    expect(
      networkErrors({ ...emptyNetwork("bridge", ""), name: "user", vlan: "0x10" }, false),
    ).toEqual({
      name: "networks.errors.reserved",
      bridge: "networks.errors.bridge",
      vlan: "networks.errors.vlan",
    });
    expect(
      networkErrors({ ...emptyNetwork("bridge", ""), name: "a", bridge: "oplv100" }, false),
    ).toEqual({ bridge: "networks.errors.managed" });
    expect(
      networkErrors(
        { ...emptyNetwork("vxlan", ""), name: "a", vni: "16777216", mtu: "1000" },
        false,
      ),
    ).toEqual({ vni: "networks.errors.vni", mtu: "networks.errors.mtu" });
    expect(networkErrors({ ...emptyNetwork("sdn", ""), name: "a" }, true)).toEqual({
      kind: "sdn.notReadyHint",
    });
    expect(
      networkErrors({ ...emptyNetwork("provider", ""), name: "a", physnet: "Ext" }, false),
    ).toEqual({ physnet: "sdn.physnet.errors.name" });
  });
});

describe("smart defaults", () => {
  const bridged = {
    ...NODE,
    status: { ...NODE.status, bridges: [{ name: "vmbr0", vlan_filtering: false }] },
  };
  const world = {
    networks: [
      net("net-1", { vxlan: { vni: 120 } }),
      net("a", { sdn: {}, subnets: [{ cidr: "10.10.0.0/24" }, { cidr: "fd00::/64" }] }),
    ],
    nodes: [bridged],
    bridges: true,
  };

  it("picks the next name, VNI and the only bridge", () => {
    const v = initialNetwork(world, "");
    expect(v).toMatchObject({ name: "net-2", kind: "bridge", bridge: "vmbr0", vni: "121" });
    expect(initialNetwork({ ...world, bridges: false }, "").kind).toBe("vxlan");
  });

  it("adds the next free /24 with a gateway and a DHCP range when SDN is chosen", () => {
    const v = withKind(initialNetwork(world, ""), "sdn", world);
    expect(v.subnets).toEqual([
      {
        ...emptySubnetRow(),
        cidr: "10.10.1.0/24",
        gateway: "10.10.1.1",
        pools: "10.10.1.100-10.10.1.199",
      },
    ]);
    // 공급자로 가면 서브넷을 새로(DHCP 기본이 다름) — 실제 망이라 자동으로 채우지 않는다
    expect(withKind(v, "provider", world).subnets).toEqual([]);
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
    expect(v).toMatchObject({ name: "tenant-2", kind: "sdn", mtu: "1400", folder: "f9" });
    expect(v.subnets).toHaveLength(1);
    expect(v.subnets[0]).toMatchObject({
      cidr: "10.10.1.0/24",
      gateway: "10.10.1.1",
      dns: "10.0.0.53",
      saved: false,
    });
    const vx = fromNetwork(net("ov", { vxlan: { vni: 120 } }), world, "");
    expect(vx).toMatchObject({ name: "ov", kind: "vxlan", vni: "121" });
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
    expect(ext).toMatchObject({ kind: "provider", physnet: "ext", vlan: "100" });
    expect(ext.subnets[0]).toMatchObject({ cidr: "203.0.113.0/24", floating: "", dhcp: false });
  });
});
