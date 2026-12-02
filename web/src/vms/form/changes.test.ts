import { hardware, vm } from "@/test/fixtures";
import { fromVm } from "@/vms/form";
import { formChanges } from "@/vms/form/changes";

const stopped = vm("web", "stopped", {
  spec: {
    ...vm("web", "stopped").spec,
    disks: [{ volume: "web-root", bus: "virtio-blk", boot_order: 1 }],
    cdroms: [{ iso: "alpine", boot_order: 2 }],
  },
});
const running = vm("web", "running", {
  spec: {
    ...stopped.spec,
    power: "running",
    cpu: { sockets: 1, cores: 2, model: "host", max_vcpus: 8 },
  },
  status: { ...vm("web", "running").status, hardware: hardware() },
});

it("finds nothing when nothing changed", () => {
  expect(formChanges(stopped, fromVm(stopped), fromVm(stopped))).toEqual([]);
});

it("names each changed field with its section, in section order", () => {
  const base = fromVm(stopped);
  const changed = {
    ...base,
    memory: "4096",
    restart: "on-failure" as const,
    disks: [...base.disks, { ...base.disks[0]!, volume: "web-data", bootOrder: "" }],
    tpm: true,
  };
  expect(formChanges(stopped, base, changed)).toEqual([
    { field: "memory_mib", step: "general", apply: "now" },
    { field: "restart", step: "general", apply: "now" },
    { field: "disks", step: "disks", apply: "now" },
    { field: "tpm", step: "security", apply: "now" },
  ]);
});

it("counts a changed boot order once, not as a disk change", () => {
  const base = fromVm(stopped);
  const changed = {
    ...base,
    disks: [{ ...base.disks[0]!, bootOrder: "2" }],
    cdroms: [{ ...base.cdroms[0]!, bootOrder: "1" }],
  };
  expect(formChanges(stopped, base, changed).map((c) => c.field)).toEqual(["boot"]);
});

it("says what applies right away and what waits for a restart on a running VM", () => {
  const base = fromVm(running);
  const apply = (patch: Partial<typeof base>) =>
    Object.fromEntries(
      formChanges(running, base, { ...base, ...patch }).map((c) => [c.field, c.apply]),
    );
  // 켤 때 정한 상한(8 vCPU, 16 GiB) 안의 크기, 끝에 붙이는 디스크, 매체, 설정은 곧바로
  expect(apply({ cores: "4" })).toEqual({ cpu: "now" });
  expect(apply({ memory: "4096" })).toEqual({ memory_mib: "now" });
  expect(
    apply({ disks: [...base.disks, { ...base.disks[0]!, volume: "web-data", bootOrder: "" }] }),
  ).toEqual({ disks: "now" });
  expect(apply({ cdroms: [{ ...base.cdroms[0]!, iso: "ubuntu" }] })).toEqual({ cdroms: "now" });
  expect(apply({ restart: "on-failure" })).toEqual({ restart: "now" });
  // 상한을 넘는 크기, CPU 모델, 펌웨어·보안, 드라이브 수, 첫 부팅 설정은 재시작 뒤
  expect(apply({ cores: "16" })).toEqual({ cpu: "restart" });
  expect(apply({ model: "max" })).toEqual({ cpu: "restart" });
  expect(apply({ memory: "32768" })).toEqual({ memory_mib: "restart" });
  expect(apply({ tpm: true })).toEqual({ tpm: "restart" });
  expect(apply({ cdroms: [] })).toMatchObject({ cdroms: "restart" });
  // 에이전트 채널을 붙이는 것은 재시작 뒤
  expect(apply({ guestAgent: true })).toEqual({ guest_agent: "restart" });
});

it("waits for a restart for devices of a VM started without hotplug", () => {
  const old = { ...running, status: { ...running.status, hardware: hardware({ layout: null }) } };
  const base = fromVm(old);
  const changed = { ...base, memory: "4096" };
  expect(formChanges(old, base, changed)).toEqual([
    { field: "memory_mib", step: "general", apply: "restart" },
  ]);
});
