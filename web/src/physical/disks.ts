// 디스크 단위의 스토리지 수(디스크 사용 정확히): 한 노드의 로컬 풀 여럿이 같은 파일시스템에 있으면 풀마다의 전체·사용은 같은
// 디스크를 여러 번 센 것이다. 서버(`GET /capacity`)가 노드마다 디스크(`disks` — 장치로 묶음)와 합(`totals.storage.disk_*`)을
// 주면 그것을, 옛 서버면 풀마다의 합(옛 수 — 겹쳐 셀 수 있음)을 쓴다. 볼륨의 실제 사용(`Volume.status.allocated_bytes`)으로
// VM 디스크와 그 밖(운영체제·이미지·백업)을 나눈다. 그리기와 떨어진 순수 함수다.
import type { TFunction } from "i18next";

import type { StoragePool, Volume } from "@/api/types";
import { formatBytes } from "@/lib/format";
import type { Capacity, NodeCapacity } from "@/physical/api";
import { onSharedLvm } from "@/storage/san";

export interface DiskSummary {
  /** 디스크마다 한 번 센 전체·사용(옛 서버면 풀마다의 합) */
  total: number;
  used: number;
  /** 만든 디스크 크기의 합(할당) */
  provisioned: number;
  /** 디스크 수(모르면 없다 — 옛 서버) */
  disks?: number;
  /** 그 디스크에 놓인 준비된 풀 수 */
  pools: number;
  /** VM 디스크(볼륨)의 실제 사용 — 옛 서버면 없다 */
  vmUsed?: number;
  /** 백업 풀이 VM 디스크 풀과 같은 디스크에 있다 */
  backupsShared: boolean;
}

/** 사용 가운데 VM 디스크가 아닌 몫(운영체제·이미지·백업 등) — VM 디스크 사용을 모르면 없다 */
export function otherUsed(s: DiskSummary): number | undefined {
  return s.vmUsed === undefined ? undefined : Math.max(0, s.used - s.vmUsed);
}

/** 노드 하나: 서버가 준 디스크(준비된 풀이 놓인 곳), 없으면 풀마다의 합 */
export function nodeDisks(n: NodeCapacity): DiskSummary {
  const provisioned = n.storage.reduce((s, p) => s + p.provisioned_bytes, 0);
  const disks = n.disks ?? [];
  const known = n.storage.some((p) => p.volumes_used_bytes !== undefined);
  if (disks.length > 0) {
    return {
      total: disks.reduce((s, d) => s + d.total_bytes, 0),
      used: disks.reduce((s, d) => s + d.used_bytes, 0),
      provisioned,
      disks: disks.length,
      pools: disks.reduce((s, d) => s + d.pools.length, 0),
      vmUsed: disks.reduce((s, d) => s + d.volumes_used_bytes, 0),
      backupsShared: disks.some((d) => d.backups_shared === true),
    };
  }
  return {
    total: n.storage.reduce((s, p) => s + p.total_bytes, 0),
    used: n.storage.reduce((s, p) => s + p.used_bytes, 0),
    provisioned,
    // 새 서버인데 디스크가 없으면(준비된 풀 없음) 0개다
    disks: known ? 0 : undefined,
    pools: n.storage.filter((p) => p.ready && p.total_bytes > 0).length,
    vmUsed: known ? n.storage.reduce((s, p) => s + (p.volumes_used_bytes ?? 0), 0) : undefined,
    backupsShared: false,
  };
}

/** 클러스터(온라인 노드의 디스크 + 공유 풀): 서버의 디스크 합, 없으면 옛 합 */
export function clusterDisks(c: Capacity): DiskSummary {
  const st = c.totals.storage;
  const online = c.nodes.filter((n) => n.online);
  const pools =
    online.reduce((s, n) => s + nodeDisks(n).pools, 0) +
    c.shared_pools.filter((p) => p.total_bytes > 0).length;
  return {
    total: st.disk_total_bytes ?? st.total_bytes,
    used: st.disk_used_bytes ?? st.used_bytes,
    provisioned: st.provisioned_bytes,
    disks: st.disks,
    pools,
    vmUsed: st.volumes_used_bytes,
    backupsShared: online.some((n) => nodeDisks(n).backupsShared),
  };
}

/** "38.6 GiB (디스크 1개, 풀 3개 공유)" — 디스크마다 풀이 하나면 괄호 없이, 디스크 수를 모르면 크기만 */
export function diskTotalText(t: TFunction, s: DiskSummary): string {
  const total = formatBytes(s.total);
  if (s.disks === undefined || s.disks === 0 || s.pools <= s.disks) return total;
  return t("disk.totalShared", { total, disks: s.disks, pools: s.pools });
}

/** VM의 디스크(볼륨)들: 개수·할당 합·실제 사용 합(모르는 볼륨이 있으면 사용은 아는 것만, `known`이 거짓) */
export interface VmDisks {
  count: number;
  provisioned: number;
  used: number;
  /** 모든 볼륨의 실제 사용을 안다 */
  known: boolean;
  /** 가장 오래된 측정 시각(유닉스 ms) — 하나라도 모르면 없다 */
  measuredAt?: number;
}

/**
 * VM 디스크 이름들의 볼륨 사용. 볼륨을 읽을 수 없으면(권한·목록 전) 없다. 공유 LVM 볼륨은 실제 사용을 모른다(알리는 것은 LV의
 * 크기다).
 */
export function vmDisks(
  names: readonly string[],
  volumes: readonly Volume[] | undefined,
  pools: readonly StoragePool[] = [],
): VmDisks | undefined {
  if (!volumes) return undefined;
  const byName = new Map(volumes.map((v) => [v.name, v]));
  let provisioned = 0;
  let used = 0;
  let known = true;
  let measuredAt: number | undefined;
  let stamps = true;
  for (const name of names) {
    const v = byName.get(name);
    if (!v) {
      known = false;
      stamps = false;
      continue;
    }
    provisioned += v.spec.size_bytes;
    const a = v.status.allocated_bytes;
    if (a === undefined || a === null || onSharedLvm(v, pools)) known = false;
    else used += a;
    const at = v.status.allocated_at;
    if (at === undefined) stamps = false;
    else measuredAt = measuredAt === undefined ? at : Math.min(measuredAt, at);
  }
  return {
    count: names.length,
    provisioned,
    used,
    known,
    measuredAt: stamps ? measuredAt : undefined,
  };
}

/** "1.2 / 2 GiB" — 같은 단위면 단위를 한 번(아니면 "200 MiB / 2 GiB") */
export function pairText(used: number, total: number): string {
  const a = formatBytes(used);
  const b = formatBytes(total);
  const [av, au] = a.split(" ");
  return au === b.split(" ")[1] ? `${av} / ${b}` : `${a} / ${b}`;
}
