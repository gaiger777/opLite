import { renderHook } from "@testing-library/react";

import type { Node, Vm } from "@/api/types";
import { groupByNode, hostsOf, useNameCol, withUnplaced } from "@/dashboard/VmUsageWidget";
import { NODE, vm } from "@/test/fixtures";
import { CAP_B } from "@/test/physical";

const usage = (name: string, node: string | null, cpu: number | null, vcpus = 2, mem = 1024) => ({
  vm: vm(name, "running").id,
  name,
  phase: cpu === null ? ("stopped" as const) : ("running" as const),
  node,
  alloc: { vcpus, memory_mib: mem, disk_bytes: 0 },
  usage: cpu === null ? ("stopped" as const) : ("ok" as const),
  samples:
    cpu === null
      ? []
      : [{ t: 1, cpu, mem_rss_mib: mem / 2, disk_read_bps: 100, net_rx_bps: 10, net_tx_bps: 5 }],
});

const node = (
  id: string,
  name: string,
  extra: Partial<Node["status"]> = {},
  witness = false,
): Node => ({
  ...NODE,
  id,
  name,
  spec: { ...NODE.spec, witness },
  status: { ...NODE.status, ...extra },
});

/** svc01 실험실 모양: 4 스레드·7.4 GiB, test-vm(실행 1 vCPU·512 MiB), sus78(정지 1 vCPU·256 MiB), 템플릿 하나 */
const lab = () => {
  const one = (name: string, phase: Vm["status"]["phase"], memory: number, template = false) => {
    const base = vm(name, phase);
    return vm(name, phase, {
      spec: {
        ...base.spec,
        cpu: { sockets: 1, cores: 1, model: "host" },
        memory_mib: memory,
        template,
      },
      status: { ...base.status, node: "n1" },
    });
  };
  return [
    one("test-vm", "running", 512),
    one("sus78", "stopped", 256),
    one("tpl", "stopped", 4096, true),
  ];
};
const NODES = [
  node("n2", "svc02", { cpus: 4, memory_mib: 7580 }),
  node("n1", "svc01", { cpus: 4, memory_mib: 7580 }),
  node("w", "witness", {}, true),
  node("n3", "svc03", { online: false, cpus: 8, memory_mib: 16384 }),
];

it("describes every node (not witnesses) by capacity and allocation of all its VMs, stopped too, without templates", () => {
  const hosts = hostsOf(NODES, undefined, lab());
  // 이름 순, 위트니스 빼고, 오프라인 노드도
  expect(hosts.map((h) => [h.name, h.facts.online])).toEqual([
    ["svc01", true],
    ["svc02", true],
    ["svc03", false],
  ]);
  // 옛 서버(`/capacity`에 할당 칸 없음)면 VM 목록으로: 할당 = 모든 VM(정지 포함, 템플릿 빼고), 켜진 몫은 따로
  expect(hosts[0]!.facts).toEqual({
    online: true,
    threads: 4,
    memoryMib: 7580,
    cpuOf: 4,
    memOf: 7580,
    alloc: { vcpus: 2, memMib: 768, vcpusOn: 1, memOnMib: 512 },
  });
  expect(hosts[1]!.facts.alloc).toEqual({ vcpus: 0, memMib: 0, vcpusOn: 0, memOnMib: 0 });
  // 모든 VM을 볼 수 없으면(일부만이면 모자란 수) 셀 수 없다
  expect(hostsOf(NODES, undefined, undefined)[0]!.facts.alloc).toBeUndefined();
});

it("takes capacity and allocation from /capacity like the node cards, and the allocatable limits when present", () => {
  const cap = {
    ...CAP_B,
    id: "n1",
    node: "svc01",
    cpu: { ...CAP_B.cpu, threads: 4, vcpus_defined: 2, vcpus_allocated: 1 },
    memory: { ...CAP_B.memory, total_mib: 7580, defined_mib: 768, allocated_mib: 512 },
  };
  // 서버 수가 VM 목록보다 앞선다(VM 목록이 없어도)
  expect(hostsOf(NODES, [cap], undefined)[0]!.facts).toEqual({
    online: true,
    threads: 4,
    memoryMib: 7580,
    cpuOf: 4,
    memOf: 7580,
    alloc: { vcpus: 2, memMib: 768, vcpusOn: 1, memOnMib: 512 },
    // 노드의 디스크(옛 서버 모양 — 디스크 칸이 없으면 풀 합, VM 디스크 사용은 모름)
    disk: {
      total: 0,
      used: 0,
      provisioned: 0,
      disks: undefined,
      pools: 0,
      vmUsed: undefined,
      backupsShared: false,
    },
  });
  // 오프라인은 `/capacity`가 말한다
  expect(hostsOf(NODES, [{ ...cap, online: false }], undefined)[0]!.facts.online).toBe(false);
  // 계획 86 한도가 있으면 분모가 할당 가능
  const limited = {
    ...cap,
    limits: {
      cpu_pct: 400,
      memory_pct: 150,
      source: "cluster",
      shared_threads: 4,
      normal_memory_mib: 7580,
      vcpus_allocatable: 16,
      vcpus_committed: 1,
      memory_allocatable_mib: 11370,
      memory_committed_mib: 512,
      over_cpu: false,
      over_memory: false,
    },
  } as unknown as typeof cap;
  const facts = hostsOf(NODES, [limited], undefined)[0]!.facts;
  expect([facts.threads, facts.cpuOf, facts.memoryMib, facts.memOf]).toEqual([4, 16, 7580, 11370]);
  expect(facts.limits?.cpu_pct).toBe(400);
});

it("groups VMs under every node — nodes without VMs too — with counts from the VM list, templates left out", () => {
  const on = (name: string, id: string) =>
    vm(name, "running", { status: { ...vm(name, "running").status, node: id } });
  const all = [
    ...lab(),
    vm("bad", "failed", { spec: { ...vm("bad", "failed").spec, node: "n3" } }),
    on("x1", "gone"),
    vm("loose", "stopped", { spec: { ...vm("loose", "stopped").spec, node: null } }),
  ];
  const rows = [
    usage("test-vm", "n1", 1, 1, 512),
    usage("sus78", null, null),
    usage("x1", "gone", 50),
    usage("loose", null, null),
  ];
  const hosts = hostsOf(NODES, undefined, all);
  const groups = groupByNode(rows, all, hosts, (id) => `?${id}`);
  // 노드 이름 순(모르는 노드는 그 이름으로), 노드 없는 VM은 끝
  expect(groups.map((g) => [g.name, g.vms.map((v) => v.name)])).toEqual([
    ["?gone", ["x1"]],
    ["svc01", ["test-vm", "sus78"]],
    ["svc02", []],
    ["svc03", []],
    ["", ["loose"]],
  ]);
  const [gone, n1, n2, n3, none] = groups;
  expect([n1!.running, n1!.stopped, n1!.failed]).toEqual([1, 1, 0]);
  expect([n2!.running, n2!.stopped, n2!.failed]).toEqual([0, 0, 0]);
  expect([n3!.running, n3!.stopped, n3!.failed]).toEqual([0, 0, 1]);
  expect([none!.running, none!.stopped]).toEqual([0, 1]);
  // 노드의 용량·할당이 묶음에 있다(모르는 노드·노드 없음에는 없다)
  expect(n1!.host?.alloc).toEqual({ vcpus: 2, memMib: 768, vcpusOn: 1, memOnMib: 512 });
  expect(n3!.host?.online).toBe(false);
  expect([gone!.host, none!.host]).toEqual([undefined, undefined]);
});

// "노드 없음" 묶음이 깜빡이지 않게(사용자 2026-12-20): 늦춘 값이 참일 때만 두고, 그새 없어졌으면 빈 묶음으로 자리를 지킨다
it("keeps the no-node group steady while VMs come and go", () => {
  const placed = {
    id: "n1",
    name: "node-a",
    vms: [],
    running: 1,
    stopped: 0,
    failed: 0,
    copies: [],
  };
  const none = { id: "", name: "", vms: [], running: 1, stopped: 0, failed: 0, copies: [] };
  // 막 나타난 묶음은 아직 두지 않는다
  expect(withUnplaced([placed, none], false)).toEqual([placed]);
  // 자리를 잡은 묶음은 VM이 잠깐 빠져도 빈 묶음으로 남는다
  expect(withUnplaced([placed, none], true)).toEqual([placed, none]);
  expect(withUnplaced([placed], true)).toEqual([
    placed,
    { id: "", name: "", vms: [], running: 0, stopped: 0, failed: 0, copies: [] },
  ]);
  expect(withUnplaced([placed], false)).toEqual([placed]);
  expect(withUnplaced([], true)).toEqual([]);
});

// 이름 열 폭은 늘기만 한다 — 긴 이름의 VM을 잇달아 만들고 지우면(실험실 soak) 폭이 오가며 표가 좌우로 흔들렸다(사용자 2026-12-20)
test("the name column only grows", () => {
  const { result, rerender } = renderHook(({ names }) => useNameCol(names), {
    initialProps: { names: ["test-vm", "san-vm"] },
  });
  expect(result.current).toBe("18ch");
  rerender({ names: ["test-vm", "san-vm", "soak-12200813-15340"] });
  expect(result.current).toBe("22ch");
  // 긴 이름의 VM이 지워져도 그대로
  rerender({ names: ["test-vm", "san-vm"] });
  expect(result.current).toBe("22ch");
  // 24글자까지
  rerender({ names: ["a".repeat(40)] });
  expect(result.current).toBe("24ch");
});

it("puts the standby of a fault tolerant VM under its own node without counting it as a VM", () => {
  const base = vm("ft-demo", "running");
  const ft = vm("ft-demo", "running", {
    status: {
      ...base.status,
      node: "n1",
      ft: { epoch: 1, state: { kind: "protected" }, secondary: "n2", replicas: [] } as never,
    },
  });
  const groups = groupByNode(
    [usage("ft-demo", "n1", 10)],
    [ft],
    hostsOf(NODES, undefined, [ft]),
    String,
  );
  const at = (id: string) => groups.find((g) => g.id === id)!;
  expect(at("n1").copies).toEqual([]);
  expect(at("n2").copies.map((v) => v.name)).toEqual(["ft-demo"]);
  expect([at("n2").running, at("n2").vms.length]).toEqual([0, 0]);
});
