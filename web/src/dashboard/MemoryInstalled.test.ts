import { memoryBreakdown } from "@/dashboard/MemoryInstalled";
import { NODE } from "@/test/fixtures";

const status = (installed?: number, kdump?: number) => ({
  ...NODE.status,
  memory_mib: 7596,
  memory_installed_mib: installed,
  memory_kdump_mib: kdump,
});

it("splits installed memory into kdump and kernel/firmware", () => {
  // 실험실 노드: 장착 8 GiB, MemTotal 7596 MiB, kdump 320 MiB
  expect(memoryBreakdown(status(8192, 320))).toEqual({
    installed: 8192,
    usable: 7596,
    kdump: 320,
    other: 276,
  });
  expect(memoryBreakdown(status(8192))).toMatchObject({ kdump: 0, other: 596 });
  // kdump가 차이보다 커도(반올림) 커널·펌웨어는 0 아래로 가지 않는다
  expect(memoryBreakdown(status(7600, 320))).toMatchObject({ other: 0 });
});

it("says nothing when installed memory is unknown or not larger", () => {
  expect(memoryBreakdown(status())).toBeNull();
  expect(memoryBreakdown(status(7596, 320))).toBeNull();
});
