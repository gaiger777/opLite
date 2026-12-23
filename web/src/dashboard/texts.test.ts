import { cpuMeter, hostReserveFacts, memoryLimitSub, memoryMeter } from "@/dashboard/texts";
import i18n from "@/i18n";
import { capacityRow } from "@/physical/capacity";
import { limits } from "@/test/overcommit";
import { CAP_C } from "@/test/physical";

const en = i18n.getFixedT("en");
const ko = i18n.getFixedT("ko");

// 계획 86 설계 §3.3: 한도가 있으면 "할당" = 켜기로 된 VM ÷ 할당 가능(물리 × 배율), 꺼진 것까지는 "만든 VM 전체"
it("puts the allocatable limit under allocated, with the physical size and the ratio", () => {
  const row = capacityRow({ ...CAP_C, limits: limits() });
  expect(cpuMeter(en, row).facts).toEqual([
    {
      name: "Allocated",
      text: "3 / 32 vCPU",
      ratio: { value: 3, total: 32, limit: 1, risk: true },
      sub: "8 physical × 4",
      over: false,
    },
    { name: "All VMs", text: "6 vCPU", hint: undefined },
  ]);
  expect(cpuMeter(ko, row).facts[0]).toMatchObject({ name: "할당", sub: "물리 8 × 4배" });
  expect(memoryMeter(en, row.memory, row.limits).facts).toEqual([
    {
      name: "Allocated",
      text: "4 GiB / 16 GiB",
      ratio: { value: 4096, total: 16384, limit: 1, risk: true },
      sub: "16 GiB physical × 1",
      over: false,
    },
    { name: "All VMs", text: "8 GiB", hint: undefined },
  ]);
});

it("says this node's own ratio, over and over-if-all-start", () => {
  const row = capacityRow({
    ...CAP_C,
    limits: limits({
      source: "node",
      cpu_pct: 800,
      vcpus_allocatable: 64,
      vcpus_committed: 70,
      vcpus_defined: 90,
      over_cpu: true,
    }),
  });
  const [alloc, all] = cpuMeter(ko, row).facts;
  expect(alloc).toMatchObject({ text: "70 / 64 vCPU", sub: "물리 8 · 이 노드 8배", over: true });
  expect(all).toEqual({ name: "만든 VM 전체", text: "90 vCPU", hint: "모두 켜면 넘음" });
  expect(cpuMeter(en, row).facts[0]!.sub).toBe("8 physical · this node ×8");
});

it("keeps today's facts without limits", () => {
  const row = capacityRow(CAP_C);
  expect(cpuMeter(en, row).facts.map((f) => f.name)).toEqual(["Running"]);
  expect(cpuMeter(en, row).facts[0]!.ratio).toMatchObject({ limit: 4, risk: true });
  expect(memoryMeter(en, row.memory).facts.map((f) => f.name)).toEqual(["Running"]);
});

// 계획 147: 할당 가능의 덧붙임이 호스트 예약을 말하고(옛 서버는 칸이 없어 예약 없이), 메모리 칸은 예약·VM 몫·넘침을 센다.
it("names the host reserve under the memory limit and counts what is left for VMs", () => {
  expect(memoryLimitSub(en, limits())).toBe("16 GiB physical × 1");
  expect(memoryLimitSub(ko, limits({ host_reserve_mib: 1843 }))).toBe(
    "물리 16 GiB − 호스트 예약 1.8 GiB × 1배",
  );
  expect(memoryLimitSub(en, limits({ host_reserve_mib: 2048, source: "node" }))).toBe(
    "(16 GiB physical − 2 GiB host reserve) · this node ×1",
  );
  const memory = {
    total_mib: 16384,
    reserved_mib: 1024,
    allocated_mib: 14000,
    allocated_hugepages_mib: 512,
  };
  expect(hostReserveFacts(memory)).toBeUndefined();
  expect(
    hostReserveFacts({ ...memory, host_reserve_mib: 1843, host_reserve_source: "auto" }),
  ).toEqual({ reserve: 1843, auto: true, forVms: 13517, allocated: 13488, over: false });
  expect(
    hostReserveFacts({ ...memory, host_reserve_mib: 2048, host_reserve_source: "node" }),
  ).toEqual({ reserve: 2048, auto: false, forVms: 13312, allocated: 13488, over: true });
});
