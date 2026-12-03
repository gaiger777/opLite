import { groupByNode } from "@/dashboard/VmUsageWidget";
import { vm } from "@/test/fixtures";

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

it("groups VMs under their node with counts from the VM list and sums of live use", () => {
  const on = (name: string, node: string) =>
    vm(name, "running", { status: { ...vm(name, "running").status, node } });
  const all = [
    on("a1", "n1"),
    on("a2", "n1"),
    vm("a3", "stopped", { spec: { ...vm("a3", "stopped").spec, node: "n1" } }),
    vm("bad", "failed", { spec: { ...vm("bad", "failed").spec, node: "n2" } }),
    on("b1", "n2"),
    vm("loose", "stopped", { spec: { ...vm("loose", "stopped").spec, node: null } }),
  ];
  const rows = [
    usage("b1", "n2", 50, 4, 4096),
    usage("a1", "n1", 100, 2),
    usage("a2", "n1", 50, 2),
    usage("a3", null, null),
    usage("loose", null, null),
  ];
  const groups = groupByNode(rows, all, (id) => ({ n1: "svc01", n2: "svc02" })[id] ?? id);
  // 노드 이름 순, 노드 없는 VM은 끝
  expect(groups.map((g) => [g.name, g.vms.map((v) => v.name)])).toEqual([
    ["svc01", ["a1", "a2", "a3"]],
    ["svc02", ["b1"]],
    ["", ["loose"]],
  ]);
  const [n1, n2, none] = groups;
  expect([n1!.running, n1!.stopped, n1!.failed]).toEqual([2, 1, 0]);
  expect([n2!.running, n2!.stopped, n2!.failed]).toEqual([1, 0, 1]);
  expect([none!.running, none!.stopped]).toEqual([0, 1]);
  // CPU 합은 vCPU 수로: 100 % × 2 + 50 % × 2 = 3 vCPU(할당 4), 메모리 512 + 512 / 2048
  expect([n1!.cpuUsed, n1!.cpuAlloc, n1!.memUsed, n1!.memAlloc]).toEqual([3, 4, 1024, 2048]);
  expect([n1!.io, n1!.rx, n1!.tx]).toEqual([200, 20, 10]);
  expect([n2!.cpuUsed, n2!.cpuAlloc]).toEqual([2, 4]);
});
