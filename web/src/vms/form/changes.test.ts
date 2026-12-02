import { hardware, vm } from "@/test/fixtures";
import { fromVm, type VmFormValues } from "@/vms/form";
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
    max_memory_mib: 16384,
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
  // 멈춘 VM: 하드웨어는 "저장됨 · 다음에 켤 때", 설정(재시작 정책 …)은 곧바로
  expect(formChanges(stopped, base, changed)).toEqual([
    { field: "memory_mib", step: "general", apply: "boot" },
    { field: "restart", step: "general", apply: "now" },
    { field: "disks", step: "disks", apply: "boot" },
    { field: "tpm", step: "security", apply: "boot" },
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
  expect(formChanges(old, base, changed)).toMatchObject([
    { field: "memory_mib", apply: "restart" },
  ]);
});

describe("like the server (orbivisor-types hotplug.rs)", () => {
  const apply = (patch: Partial<VmFormValues>, of = running) =>
    Object.fromEntries(
      formChanges(of, fromVm(of), { ...fromVm(of), ...patch }).map((c) => [c.field, c.apply]),
    );

  it("defers memory below the boot size, off the 2 MiB step, or with a changed maximum", () => {
    // 켤 때 2048 MiB, 상한 16384
    expect(apply({ memory: "1024" })).toEqual({ memory_mib: "restart" });
    expect(apply({ memory: "2049" })).toEqual({ memory_mib: "restart" });
    expect(apply({ memory: "2050" })).toEqual({ memory_mib: "now" });
    expect(apply({ memory: "16384" })).toEqual({ memory_mib: "now" });
    expect(apply({ memory: "16386" })).toEqual({ memory_mib: "restart" });
    // 상한을 함께 바꾸면 둘 다 재시작 뒤
    expect(apply({ memory: "4096", maxMemory: "32768" })).toEqual({
      memory_mib: "restart",
      max_memory_mib: "restart",
    });
    expect(apply({ maxMemory: "" })).toEqual({ max_memory_mib: "restart" });
  });

  it("defers memory of a VM started without a maximum (no virtio-mem)", () => {
    const plain = {
      ...running,
      spec: { ...running.spec, max_memory_mib: undefined },
      status: {
        ...running.status,
        hardware: hardware({ layout: { max_memory_mib: 2048 } }),
      },
    };
    expect(apply({ memory: "4096" }, plain)).toEqual({ memory_mib: "restart" });
  });

  it("defers vCPUs below the boot count, above the maximum, or with a changed maximum", () => {
    // 켤 때 2, 상한 8
    expect(apply({ cores: "1" })).toEqual({ cpu: "restart" });
    expect(apply({ cores: "8" })).toEqual({ cpu: "now" });
    expect(apply({ cores: "9" })).toEqual({ cpu: "restart" });
    expect(apply({ cores: "4", maxVcpus: "16" })).toEqual({ cpu: "restart" });
    expect(apply({ maxVcpus: "16" })).toEqual({ cpu: "restart" });
    expect(apply({ sockets: 2 })).toEqual({ cpu: "restart" });
    expect(apply({ cpuFlags: ["-avx512vbmi"] })).toEqual({ cpu: "restart" });
  });

  it("handles a mixed change field by field", () => {
    expect(apply({ cores: "4", memory: "1024", restart: "on-failure", tpm: true })).toEqual({
      cpu: "now",
      memory_mib: "restart",
      restart: "now",
      tpm: "restart",
    });
    // 실행 중 hw에서 늘려 둔 값에서 다시 켤 때 값으로 줄이는 것은 곧바로(켤 때 수 이상)
    const grown = {
      ...running,
      spec: { ...running.spec, cpu: { ...running.spec.cpu, cores: 6 }, memory_mib: 8192 },
      status: {
        ...running.status,
        hardware: hardware({ layout: { vcpus: 6, plugged_mib: 6144 } }),
      },
    };
    expect(apply({ cores: "2", memory: "2048" }, grown)).toEqual({
      cpu: "now",
      memory_mib: "now",
    });
    expect(apply({ cores: "1", memory: "1024" }, grown)).toEqual({
      cpu: "restart",
      memory_mib: "restart",
    });
  });

  it("says saved-for-next-start for hardware of a stopped VM", () => {
    expect(apply({ memory: "4096", cores: "4", pinned: true }, stopped)).toEqual({
      cpu: "boot",
      memory_mib: "boot",
      placement: "now",
    });
  });
});
