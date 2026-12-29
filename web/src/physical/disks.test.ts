// 디스크 단위의 스토리지 수: 서버의 디스크 칸(장치로 묶음)이 있으면 그것을, 없으면(옛 서버) 풀마다의 합으로.
import i18n from "i18next";

import type { StoragePool, Volume } from "@/api/types";
import {
  clusterDisks,
  diskTotalText,
  nodeDisks,
  otherUsed,
  pairText,
  vmDisks,
} from "@/physical/disks";
import { CAP_A, CAPACITY, LAB, SVC01 } from "@/test/physical";

const GIB = 1024 ** 3;
const MIB = 1024 ** 2;
const t = i18n.t.bind(i18n);

it("counts pools sharing one disk once and splits use into VM disks and the rest", () => {
  const s = nodeDisks(SVC01);
  expect(s).toEqual({
    total: 38.6 * GIB,
    used: 6 * GIB,
    provisioned: 2.1 * GIB,
    disks: 1,
    pools: 3,
    vmUsed: 1.2 * GIB,
    backupsShared: true,
  });
  expect(otherUsed(s)).toBeCloseTo(4.8 * GIB);
  expect(diskTotalText(t, s)).toBe("38.6 GiB (1 disk(s), 3 pools share)");
});

it("falls back to the per-pool sums when the server has no disk fields", () => {
  // 옛 서버: 풀마다의 합(겹쳐 셀 수 있음), VM 디스크 사용을 모른다 — 그 외도 없다
  const s = nodeDisks(CAP_A);
  expect(s).toMatchObject({ total: 100 * GIB, used: 95 * GIB, disks: undefined, pools: 1 });
  expect(s.vmUsed).toBeUndefined();
  expect(otherUsed(s)).toBeUndefined();
  expect(diskTotalText(t, s)).toBe("100 GiB");
  // 새 서버인데 준비된 풀이 없으면 디스크 0개, VM 디스크 사용은 0
  const none = nodeDisks({
    ...CAP_A,
    storage: [{ ...CAP_A.storage[0]!, ready: false, total_bytes: 0, volumes_used_bytes: 0 }],
  });
  expect(none).toMatchObject({ disks: 0, pools: 0, vmUsed: 0 });
});

it("uses the cluster's per-disk totals and falls back to the old sums", () => {
  const s = clusterDisks(LAB);
  expect(s).toMatchObject({ total: 77.2 * GIB, used: 12 * GIB, disks: 2, pools: 5 });
  expect(s.backupsShared).toBe(true);
  expect(diskTotalText(t, s)).toBe("77.2 GiB (2 disk(s), 5 pools share)");
  // 옛 서버: 풀 합 그대로
  const old = clusterDisks(CAPACITY);
  expect(old).toMatchObject({ total: 1100 * GIB, used: 195 * GIB, disks: undefined });
  expect(old.vmUsed).toBeUndefined();
});

const volume = (name: string, size: number, used?: number, at?: number): Volume =>
  ({
    id: name,
    name,
    revision: 1,
    labels: {},
    spec: { pool: "local", size_bytes: size, format: "qcow2" },
    status: { phase: "ready", allocated_bytes: used ?? null, allocated_at: at },
  }) as unknown as Volume;

it("sums a VM's volumes: actual use, allocation and the oldest measurement", () => {
  const vols = [
    volume("root", 2 * GIB, 1.2 * GIB, 1_800_000_000_000),
    volume("data", GIB, 100 * MIB, 1_799_999_000_000),
    volume("new", GIB),
  ];
  expect(vmDisks(["root", "data"], vols)).toEqual({
    count: 2,
    provisioned: 3 * GIB,
    used: 1.2 * GIB + 100 * MIB,
    known: true,
    measuredAt: 1_799_999_000_000,
  });
  // 실제 사용을 모르는 볼륨이 있으면 known이 거짓, 측정 시각도 없다
  expect(vmDisks(["root", "new"], vols)).toMatchObject({ known: false, measuredAt: undefined });
  // 볼륨 목록이 없으면(권한·읽기 전) 모른다
  expect(vmDisks(["root"], undefined)).toBeUndefined();
});

it("does not take the LV size of a shared LVM volume for its use, even when the pool is unknown", () => {
  const lv = volume("san", 2 * GIB, 2 * GIB + 64 * MIB);
  const shared = {
    name: "local",
    spec: { backend: { kind: "lvm-shared", vg: "v" } },
  } as unknown as StoragePool;
  const dir = { name: "local", spec: { backend: { kind: "dir" } } } as unknown as StoragePool;
  expect(vmDisks(["san"], [lv], [shared])).toMatchObject({ known: false });
  // 풀 목록을 볼 수 없다: LV는 디스크보다 작지 않으므로 크기로 짐작한다
  expect(vmDisks(["san"], [lv], [])).toMatchObject({ known: false });
  expect(vmDisks(["san"], [volume("san", 2 * GIB, GIB)], [])).toMatchObject({ known: true });
  // 풀을 알면 그 종류만 본다(꽉 찬 qcow2 파일은 디스크보다 조금 클 수 있다)
  expect(vmDisks(["san"], [lv], [dir])).toMatchObject({ known: true });
});

it("writes a used / total pair with the unit once when they share it", () => {
  expect(pairText(1.2 * GIB, 2 * GIB)).toBe("1.2 / 2 GiB");
  expect(pairText(200 * MIB, 2 * GIB)).toBe("200 MiB / 2 GiB");
});
