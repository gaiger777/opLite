import { capacityRow, capacityRows, overflow } from "@/physical/capacity";
import { buildChain, carrierOf, faultList, lowerPorts } from "@/physical/chain";
import { threadGroups, threadsOf } from "@/physical/threads";
import { vmPath } from "@/physical/vmPath";
import type { NodeTopologyInfo } from "@/numa/numa";
import type { NodePhysical } from "@/physical/api";
import { vm, volume } from "@/test/fixtures";
import { limits } from "@/test/overcommit";
import {
  CAP_A,
  CAP_B,
  CAP_C,
  CAPACITY,
  LAN,
  NODE_A,
  NODE_B,
  OVERLAY,
  PHYSICAL,
  RAILS,
  TENANT,
} from "@/test/physical";

const TOPO: NodeTopologyInfo = {
  node: "node-a",
  host_nodes: [],
  vms: [
    { vm: "db", host_nodes: [1], vcpus: [8, 9], siblings: "", emulator: "", page: "2M", pages: 64 },
    { vm: "web", host_nodes: [], vcpus: [], siblings: "", emulator: "", pages: 0 },
  ],
  sets: { reserved: "0", dedicated: "8-15", shared: "1-7" },
  warnings: [],
};

describe("network chain", () => {
  it("lays out ports, bonds, VLANs, bridges, the underlay and networks", () => {
    const chain = buildChain(NODE_A, RAILS, new Map([[LAN, 3]]));
    expect(chain.items.map((i) => [i.kind, i.label])).toEqual([
      ["ethernet", "eno1"],
      ["ethernet", "eno2"],
      ["bond", "bond0"],
      ["vlan", "bond0.100"],
      ["ethernet", "eno3"],
      ["bridge", "vmbr0"],
      ["bridge", "vmbr100"],
      ["underlay", "10.0.0.1"],
      ["network", "lan"],
      ["network", "overlay"],
      ["network", "tenant"],
    ]);
    // 쓰지 않는 포트는 칸이 아니라 수로만
    expect(chain.unused).toBe(1);
    expect(chain.edges.map((e) => `${e.from}>${e.to}`).sort()).toEqual(
      [
        "i:eno1>i:bond0",
        "i:eno2>i:bond0",
        "i:bond0>i:vmbr0",
        "i:bond0.100>i:vmbr100",
        "i:bond0>i:bond0.100",
        "i:eno3>u:underlay",
        "u:underlay>n:" + OVERLAY,
        "i:vmbr0>n:" + LAN,
        "i:vmbr100>n:" + TENANT,
      ].sort(),
    );
    const lan = chain.items.find((i) => i.label === "lan")!;
    expect([lan.health, lan.vms]).toEqual(["degraded", 3]);
    expect(chain.items.find((i) => i.label === "tenant")!.note).toBe("VLAN 100");
    expect(chain.items.find((i) => i.label === "bond0.100")!.note).toBe("VLAN 100");
  });

  it("paints the path from a fault port to the networks it reaches", () => {
    const chain = buildChain(NODE_A, RAILS);
    const fault = (label: string) => chain.items.find((i) => i.label === label)?.fault;
    expect(["eno1", "bond0", "bond0.100", "vmbr0", "vmbr100", "lan", "tenant"].map(fault)).toEqual(
      Array(7).fill("degraded"),
    );
    // 장애에서 닿지 않는 것은 그대로
    expect(["eno2", "eno3", "10.0.0.1", "overlay"].map(fault)).toEqual(Array(4).fill(undefined));
    expect(chain.edges.filter((e) => e.fault).map((e) => e.from)).toEqual(
      expect.arrayContaining(["i:eno1", "i:bond0", "i:vmbr0"]),
    );
    expect(chain.edges.find((e) => e.from === "i:eno2")!.fault).toBeUndefined();

    // 둘이 닿으면 down이 이긴다.
    const down = buildChain(
      {
        ...NODE_A,
        impact: [
          ...NODE_A.impact!,
          { port: "bond0", severity: "down", bridges: [], networks: [], vms: 0, vm_ids: [] },
        ],
      },
      RAILS,
    );
    expect(down.items.find((i) => i.label === "lan")!.fault).toBe("down");
    expect(down.items.find((i) => i.label === "eno1")!.fault).toBe("degraded");
  });

  it("walks back from a network to its carrier and physical ports", () => {
    const chain = buildChain(NODE_A, RAILS);
    expect(carrierOf(chain, TENANT)!.label).toBe("vmbr100");
    expect(lowerPorts(chain, "i:vmbr100").map((p) => p.label)).toEqual(["eno1", "eno2"]);
    expect(carrierOf(chain, OVERLAY)!.kind).toBe("underlay");
    expect(lowerPorts(chain, "u:underlay").map((p) => p.label)).toEqual(["eno3"]);
    // 이 노드에 없는 네트워크는 칸이 없다.
    const b = buildChain(NODE_B, RAILS);
    expect(b.items.map((i) => i.label)).toEqual(["eth0", "vmbr0", "lan"]);
    expect(carrierOf(b, OVERLAY)).toBeUndefined();
  });

  it("lists faults across the cluster", () => {
    const entry = {
      id: "n1",
      node: "node-a",
      focus: "eno1",
      missing: false,
      uses: [],
      addresses: [],
      maintenance: false,
    };
    // 본딩 구성 포트의 장애는 본딩 하나로 접고, 고를 포트는 끊긴 구성 포트다(리뷰 2).
    expect(faultList(PHYSICAL.nodes)).toEqual([
      {
        ...entry,
        port: "bond0",
        members: [{ port: "eno1", missing: false }],
        severity: "degraded",
        vms: 2,
        stale: false,
      },
    ]);
    // 오프라인 노드의 것은 마지막으로 본 값, 노드에 없는 네트워크의 NIC도 장애다(리뷰 1). 유지보수 노드는 표시한다.
    const off = {
      ...NODE_A,
      online: false,
      unreachable: [{ network: LAN, vms: 1, vm_ids: ["v"] }],
    };
    expect(faultList([off], new Set(["n1"]))).toEqual([
      {
        ...entry,
        port: "bond0",
        members: [{ port: "eno1", missing: false }],
        severity: "degraded",
        vms: 2,
        stale: true,
        maintenance: true,
      },
      {
        ...entry,
        focus: undefined,
        network: LAN,
        members: [],
        severity: "down",
        vms: 1,
        stale: true,
        maintenance: true,
      },
    ]);
    // 본딩이 통째로 끊김(eno1 down, eno2 사라짐): 하나로, 사라진 포트·더 나쁜 무게. 주소만 가진 포트는 쓰임·주소.
    const whole: NodePhysical = {
      ...NODE_A,
      ports: [
        ...NODE_A.ports,
        {
          name: "ens1f0",
          kind: "ethernet",
          state: "down",
          role: "service",
          uses: ["cluster"],
          addresses: ["10.10.0.11"],
          health: "down",
        },
      ],
      impact: [
        { ...NODE_A.impact![0]!, severity: "down" },
        { ...NODE_A.impact![0]!, port: "eno2", severity: "down", missing: true },
        {
          port: "ens1f0",
          severity: "down",
          bridges: [],
          uses: ["cluster"],
          networks: [],
          vms: 0,
          vm_ids: [],
        },
      ],
    };
    expect(faultList([whole])).toEqual([
      {
        ...entry,
        port: "bond0",
        members: [
          { port: "eno1", missing: false },
          { port: "eno2", missing: true },
        ],
        missing: true,
        severity: "down",
        vms: 2,
        stale: false,
      },
      {
        ...entry,
        port: "ens1f0",
        focus: "ens1f0",
        members: [],
        uses: ["cluster"],
        addresses: ["10.10.0.11"],
        severity: "down",
        vms: 0,
        stale: false,
      },
    ]);
  });

  it("keeps `other` ports (dummy bond members) and paints their faults", () => {
    // 실험실의 dummy 본딩(설계 §6): 구성 포트가 서버 종류 `other`
    const dummy: NodePhysical = {
      ...NODE_B,
      ports: [
        {
          name: "dummy0",
          kind: "other",
          state: "down",
          carrier: false,
          role: "uplink",
          health: "down",
          master: "bondx",
        },
        {
          name: "dummy1",
          kind: "other",
          state: "up",
          role: "uplink",
          health: "up",
          master: "bondx",
        },
        {
          name: "bondx",
          kind: "bond",
          state: "up",
          role: "uplink",
          health: "degraded",
          master: "vmbr0",
        },
        { name: "ovs-system", kind: "other", state: "down", role: "other", health: "down" },
      ],
      bridges: [
        {
          name: "vmbr0",
          uplinks: ["bondx"],
          vlan_filtering: false,
          networks: [LAN],
          vm_nics: 1,
          health: "degraded",
        },
      ],
      impact: [
        {
          port: "dummy0",
          severity: "degraded",
          bond: "bondx",
          bridges: ["vmbr0"],
          networks: [LAN],
          vms: 1,
          vm_ids: [],
        },
      ],
    };
    const chain = buildChain(dummy, RAILS);
    const dummy0 = chain.items.find((i) => i.label === "dummy0");
    expect(dummy0).toMatchObject({ kind: "ethernet", fault: "degraded" });
    expect(chain.items.find((i) => i.label === "ovs-system")).toBeUndefined();
    expect(chain.items.find((i) => i.id === `n:${LAN}`)?.fault).toBe("degraded");
    const vmbr0 = chain.items.find((i) => i.label === "vmbr0")!;
    expect(lowerPorts(chain, vmbr0.id).map((p) => p.label)).toEqual(["dummy0", "dummy1"]);
  });

  it("does not call the underlay up when its interface is unknown", () => {
    const lost = (port?: string): NodePhysical => ({
      ...NODE_A,
      underlay: { address: "10.1.0.11", ...(port ? { port } : {}) },
    });
    const health = (n: NodePhysical) =>
      buildChain(n, RAILS).items.find((i) => i.kind === "underlay")?.health;
    expect(health(lost("eno3"))).toBe("up");
    // 이름만 남고 목록에 없음(사라짐) → 끊김, 이름도 없음 → 모름
    expect(health(lost("eno9"))).toBe("down");
    expect(health(lost())).toBe("unknown");
  });
});

describe("capacity table", () => {
  it("measures CPU on the shared threads, memory and local pools", () => {
    const a = capacityRow(CAP_A, NODE_A);
    // 16 − 예약 1 − 전용 8 = 공유 7, 공유 vCPU 14. 노드 사용률은 공유 풀 막대에 얹지 않는다(전용 VM 몫이 든다 — 리뷰 1).
    expect(a.cpu).toEqual({ total: 7, allocated: 14 });
    expect(a.cpuOvercommit).toBe(2);
    expect(a.cpuUsePct).toBe(40);
    expect(a.cpuDedicated).toEqual({ used: 2, total: 8 });
    expect(capacityRow(CAP_C).cpuDedicated).toBeUndefined();
    expect(overflow(a.cpu)).toBe(7);
    expect(a.memory).toEqual({ total: 65536, allocated: 32768, used: 20480 });
    expect(overflow(a.memory)).toBe(0);
    expect(a.storage.allocated).toBe(150 * 1024 ** 3);
    // 공유 vCPU ×2는 흔한 정상 운영이라 문제가 아니다(×4 넘음부터). 메모리는 ×1을 넘으면 문제다.
    expect(a.problems).toEqual(["hot", "link"]);
    expect(
      capacityRow({ ...CAP_A, cpu: { ...CAP_A.cpu, overcommit: 4.5 } }, NODE_A).problems,
    ).toEqual(["overcommit", "hot", "link"]);
    expect(capacityRow(CAP_B).problems).toEqual(["overcommit", "pool"]);
    expect(capacityRow(CAP_C).problems).toEqual([]);
    expect(capacityRow({ ...CAP_C, online: false }).problems).toEqual(["offline"]);
  });

  // 계획 86: 한도가 있으면 "문제만"의 오버커밋은 서버의 넘침(설정 비율 기준)이다 — 옛 주의 선(×4·메모리 ×1)을 보지 않는다
  it("takes the overcommit problem from the server's limits when there are limits", () => {
    const over = capacityRow({ ...CAP_C, limits: limits({ over_memory: true }) });
    expect(over.problems).toEqual(["overcommit"]);
    expect(over.limits?.over_memory).toBe(true);
    // ×4.5는 옛 선을 넘지만 설정 비율 안이면 문제가 아니다
    const fine = capacityRow({
      ...CAP_C,
      cpu: { ...CAP_C.cpu, overcommit: 4.5 },
      limits: limits({ cpu_pct: 800 }),
    });
    expect(fine.problems).toEqual([]);
    // 한도가 없으면(옛 서버·설정 없음) 지금 그대로
    expect(capacityRow({ ...CAP_C, cpu: { ...CAP_C.cpu, overcommit: 4.5 } }).problems).toEqual([
      "overcommit",
    ]);
    expect(capacityRow(CAP_C).limits).toBeUndefined();
    expect(
      capacityRows(
        [CAP_C, { ...CAP_B, id: "n9", node: "node-z", limits: limits({ over_cpu: true }) }],
        [],
        { problemsOnly: true },
      ).map((r) => [r.node, r.problems]),
    ).toEqual([["node-z", ["overcommit", "pool"]]]);
  });

  it("sorts and filters to the nodes with problems", () => {
    const names = (opts: Parameters<typeof capacityRows>[2]) =>
      capacityRows(CAPACITY.nodes, PHYSICAL.nodes, opts).map((r) => r.node);
    expect(names({})).toEqual(["node-a", "node-b", "node-c"]);
    expect(names({ sort: "node", desc: true })).toEqual(["node-c", "node-b", "node-a"]);
    // 메모리 할당 ÷ 총: a 0.5, b 1.5, c 0.25
    expect(names({ sort: "memory", desc: true })).toEqual(["node-b", "node-a", "node-c"]);
    expect(names({ sort: "cpu" })).toEqual(["node-b", "node-c", "node-a"]);
    // 총이 0인데 할당이 없으면 0(b의 풀은 비었다)
    expect(names({ sort: "storage", desc: true })).toEqual(["node-a", "node-b", "node-c"]);
    expect(names({ problemsOnly: true })).toEqual(["node-a", "node-b"]);
    // 물리 관계를 받지 못했으면 링크는 "모름"(문제 거르기에는 넣지 않음)
    const rows = capacityRows(CAPACITY.nodes, undefined);
    expect(rows.every((r) => r.linkUnknown && !r.problems.includes("link"))).toBe(true);
    expect(capacityRows(CAPACITY.nodes, PHYSICAL.nodes).some((r) => r.linkUnknown)).toBe(false);
  });
});

describe("thread grid", () => {
  it("groups threads by NUMA node with reserved, dedicated and pinned VMs", () => {
    const groups = threadGroups(CAP_A, TOPO);
    expect(groups.map((g) => [g.numa, g.cells.length])).toEqual([
      [0, 8],
      [1, 8],
    ]);
    expect(groups[0]!.cells[0]).toEqual({ cpu: 0, kind: "reserved" });
    expect(groups[0]!.cells[1]).toEqual({ cpu: 1, kind: "shared" });
    expect(groups[1]!.cells.slice(0, 3)).toEqual([
      { cpu: 8, kind: "dedicated", vm: "db" },
      { cpu: 9, kind: "dedicated", vm: "db" },
      { cpu: 10, kind: "dedicated" },
    ]);
    expect(threadsOf(TOPO, "db")).toEqual([8, 9]);
    expect(threadsOf(TOPO, "web")).toEqual([]);
  });

  it("falls back to one group without NUMA", () => {
    // 토폴로지의 집합으로
    const one = threadGroups({ ...CAP_A, numa: [] }, TOPO);
    expect(one).toHaveLength(1);
    expect(one[0]!.numa).toBeUndefined();
    expect(one[0]!.cells.map((c) => c.kind).slice(0, 2)).toEqual(["reserved", "shared"]);
    // 아무것도 모르면 스레드 수만큼 공유
    const bare = threadGroups(CAP_B);
    expect(bare[0]!.cells).toHaveLength(8);
    expect(bare[0]!.cells.every((c) => c.kind === "shared" && c.vm === undefined)).toBe(true);
  });
});

describe("VM path", () => {
  it("follows vCPUs, memory, disks and NICs down to the ports", () => {
    const db = vm("db", "running", {
      spec: {
        ...vm("db", "running").spec,
        hugepages: "2M",
        disks: [
          { volume: "db-root", bus: "virtio-blk" },
          { volume: "db-data", bus: "virtio-blk" },
          { volume: "gone", bus: "virtio-blk" },
        ],
        nics: [
          { network: "tenant", model: "virtio" },
          { network: "overlay", model: "virtio" },
          { network: "nowhere", model: "virtio" },
        ],
      },
    });
    const path = vmPath(db, {
      topology: TOPO,
      capacity: CAP_A,
      physical: NODE_A,
      rails: RAILS,
      volumes: [volume("db-root", "fast"), volume("db-data", "ceph")],
      sharedPools: CAPACITY.shared_pools,
    });
    expect([path.vcpus, path.pinned, path.numa, path.hugepages]).toEqual([2, [8, 9], [1], "2M"]);
    expect(path.disks).toEqual([
      { volume: "db-root", pool: "fast", ready: true },
      { volume: "db-data", pool: "ceph", ready: true },
      { volume: "gone", pool: undefined, ready: undefined },
    ]);
    const [tenant, overlay, nowhere] = path.nics;
    expect(tenant!.carrier!.label).toBe("vmbr100");
    expect(tenant!.state).toBe("degraded");
    expect(tenant!.ports.map((p) => [p.label, p.health])).toEqual([
      ["eno1", "down"],
      ["eno2", "up"],
    ]);
    expect(overlay!.ports.map((p) => p.label)).toEqual(["eno3"]);
    expect(nowhere).toEqual({
      network: "nowhere",
      state: undefined,
      carrier: undefined,
      ports: [],
    });
  });

  it("leaves a shared, unplaced VM without pins or ports", () => {
    const web = vm("web", "stopped");
    const path = vmPath(web, { rails: RAILS, volumes: [] });
    expect([path.pinned, path.numa, path.disks, path.nics]).toEqual([[], [], [], []]);
  });
});
