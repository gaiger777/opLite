import type { Vm } from "@/api/types";
import { vm } from "@/test/fixtures";
import { guaranteedMib } from "@/vms/guarantee";

const spec = (over: Partial<Vm["spec"]>): Vm => {
  const v = vm("web", "stopped");
  return { ...v, spec: { ...v.spec, memory_mib: 2001, ...over } };
};

it("guarantees half of the memory unless the VM says otherwise", () => {
  expect(guaranteedMib(spec({}))).toBe(1001);
  expect(guaranteedMib(spec({ memory_guarantee_mib: 0 }))).toBe(0);
  expect(guaranteedMib(spec({ memory_guarantee_mib: 2001 }))).toBeNull();
  expect(guaranteedMib(spec({ hugepages: "2M" }))).toBeNull();
  expect(guaranteedMib(spec({ cpu: { cores: 1, policy: "dedicated" } }))).toBeNull();
});
