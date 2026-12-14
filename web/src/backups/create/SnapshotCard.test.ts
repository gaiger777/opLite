import { vm } from "@/test/fixtures";
import { memoryReason } from "@/backups/create/SnapshotCard";

const disk = { volume: "root", bus: "virtio-blk" as const };

// 메모리를 담을 수 없는 까닭: 꺼짐·디스크 없음·블록 스냅샷, 기밀 VM(계획 106 — 409 `confidential_state_not_savable`)
it("does not offer memory for a stopped, diskless, block-snapshot or confidential VM", () => {
  const running = vm("a", "running");
  const withDisk = { ...running, spec: { ...running.spec, disks: [disk] } };
  expect(memoryReason(vm("b", "stopped"), false)).toBe("protectCreate.snapshot.memoryStopped");
  expect(memoryReason(running, false)).toBe("protectCreate.snapshot.memoryNoDisks");
  expect(memoryReason(withDisk, true)).toBe("snapshots.blockHint");
  expect(memoryReason(withDisk, false)).toBeNull();
  expect(
    memoryReason({ ...withDisk, spec: { ...withDisk.spec, confidential: "sev-snp" } }, false),
  ).toBe("protectCreate.snapshot.memoryConfidential");
});
