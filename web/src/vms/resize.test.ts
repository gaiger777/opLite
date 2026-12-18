import { hardware, NODE, task, vm } from "@/test/fixtures";
import { isExcluded, resizeReason, withExcluded } from "@/vms/quick";
import { fieldError, resizedSpec, resizeLimits } from "@/vms/resize";

const running = (hw = hardware()) => {
  const web = vm("web", "running");
  return { ...web, status: { ...web.status, hardware: hw } };
};

describe("resizeLimits", () => {
  it("changes only the spec of a stopped VM, up to its maximum", () => {
    const web = vm("web", "stopped");
    web.spec = { ...web.spec, cpu: { ...web.spec.cpu, sockets: 2, max_vcpus: 8 } };
    expect(resizeLimits(web, NODE)).toEqual({
      vcpus: { mode: "boot", now: 4, min: 2, max: 8, step: 2 },
      memory: { mode: "boot", now: 2048, min: 64, max: null, step: 1 },
    });
  });

  it("opens the running range of a VM started with maximums", () => {
    expect(
      resizeLimits(running(hardware({ layout: { vcpus: 4, plugged_mib: 1024 } })), NODE),
    ).toEqual({
      vcpus: { mode: "live", now: 4, min: 2, max: 8, step: 1 },
      memory: { mode: "live", now: 3072, min: 2048, max: 16384, step: 128 },
    });
  });

  it("says why a running VM cannot change", () => {
    const reason = (hw: ReturnType<typeof hardware>, node = NODE) => {
      const l = resizeLimits(running(hw), node);
      return [
        l.vcpus.mode === "blocked" ? l.vcpus.reason.key : l.vcpus.mode,
        l.memory.mode === "blocked" ? l.memory.reason.key : l.memory.mode,
      ];
    };
    expect(reason(hardware({ layout: null }))).toEqual([
      "vms.resize.reason.noLayout",
      "vms.resize.reason.noLayout",
    ]);
    expect(
      reason(
        hardware({
          cpu: { sockets: 1, cores: 2, model: "host" },
          layout: { max_memory_mib: 2048 },
        }),
      ),
    ).toEqual(["vms.resize.reason.noMaxVcpus", "vms.resize.reason.noMaxMemory"]);
    // 노드가 핫플러그를 못 하면 그것이 까닭이다(aarch64 — QEMU virt에 CPU 핫플러그가 없다)
    const arm = { ...NODE, status: { ...NODE.status, hotplug: { cpu: false, memory: false } } };
    expect(
      reason(
        hardware({
          cpu: { sockets: 1, cores: 2, model: "host" },
          layout: { max_memory_mib: 2048 },
        }),
        arm,
      ),
    ).toEqual(["vms.resize.reason.noCpuHotplug", "vms.resize.reason.noMemoryHotplug"]);
    const field = "cpu";
    expect(
      reason(
        hardware({
          pending: [
            { field, running: "a", wanted: "b", reason: "restart" },
            { field: "max_memory_mib", running: "1", wanted: "2", reason: "restart" },
          ],
        }),
      ),
    ).toEqual(["vms.resize.reason.cpuRestart", "vms.resize.reason.memoryRestart"]);
  });

  it("blocks a VM that is starting or has no hardware record yet", () => {
    const starting = vm("web", "starting");
    starting.spec = { ...starting.spec, power: "running" };
    expect(resizeLimits(starting, NODE).vcpus).toMatchObject({
      mode: "blocked",
      reason: { key: "vms.reason.busy" },
    });
    expect(resizeLimits(vm("web", "running"), NODE).memory).toMatchObject({
      mode: "blocked",
      reason: { key: "vms.resize.reason.noHardware" },
    });
  });
});

describe("fieldError", () => {
  const live = { mode: "live", now: 2, min: 2, max: 8, step: 2 } as const;
  const boot = { mode: "boot", now: 2048, min: 64, max: 4096, step: 128 } as const;
  it("keeps a running VM inside its running range", () => {
    expect(fieldError(live, "4", "vcpus")).toBeNull();
    expect(fieldError(live, "10", "vcpus")?.key).toBe("vms.resize.error.vcpusLive");
    expect(fieldError(live, "1", "vcpus")?.key).toBe("vms.resize.error.vcpusLive");
    expect(fieldError(live, "3", "vcpus")).toEqual({
      key: "vms.resize.error.vcpusSockets",
      values: { sockets: 2 },
    });
  });
  it("keeps a stopped VM under its maximum and aligned", () => {
    expect(fieldError(boot, "3072", "memory")).toBeNull();
    expect(fieldError(boot, "8192", "memory")?.key).toBe("vms.resize.error.memoryMax");
    expect(fieldError(boot, "32", "memory")?.key).toBe("vms.resize.error.memoryMin");
    expect(fieldError(boot, "2100", "memory")?.key).toBe("vms.resize.error.memoryAlign");
    expect(fieldError(boot, "abc", "memory")?.key).toBe("vms.resize.error.memoryMin");
  });
});

it("puts the new vCPU count into cores and keeps the rest of the spec", () => {
  const web = vm("web", "stopped");
  web.spec = { ...web.spec, cpu: { ...web.spec.cpu, sockets: 2 }, ha: true };
  const spec = resizedSpec(web, 6, 4096);
  expect(spec.cpu).toEqual({ sockets: 2, cores: 3, model: "host" });
  expect(spec.memory_mib).toBe(4096);
  expect(spec.ha).toBe(true);
});

it("toggles the optimal placement exclusion without dropping the node group", () => {
  const web = vm("web", "stopped");
  const on = withExcluded({ ...web.spec, placement: { node_group: "gpu" } }, true);
  expect(on.placement).toEqual({ node_group: "gpu", pinned: true });
  expect(withExcluded(on, false).placement).toEqual({ node_group: "gpu" });
  const off = withExcluded(withExcluded(web.spec, true), false);
  expect("placement" in off).toBe(false);
  expect(isExcluded({ ...web, spec: on })).toBe(true);
});

it("blocks the menu item while a hardware change runs or the VM is starting", () => {
  const web = running();
  expect(resizeReason(web, [])).toBeNull();
  expect(resizeReason(vm("db", "stopped"), [])).toBeNull();
  expect(resizeReason(web, [task("t1", "vm-hotplug", web.id)])).toBe(
    "vms.resize.reason.hotplugPending",
  );
  const starting = vm("web", "starting");
  starting.spec = { ...starting.spec, power: "running" };
  expect(resizeReason(starting, [])).toBe("vms.reason.busy");
});
