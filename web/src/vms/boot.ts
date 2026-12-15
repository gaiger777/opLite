/**
 * 실제 부팅 순서(서버의 `effective_boot`와 같은 규칙). CD-ROM이 없으면 그대로다. CD-ROM이 있으면: 아무 장치에도 값이
 * 없을 때 디스크를 순서대로 1, 2, …, 그 뒤 CD-ROM; 값이 CD-ROM에만 있으면 디스크를 가장 큰 값 뒤에 차례로, 그 뒤 값
 * 없는 CD-ROM; 디스크에 값이 있으면 값 없는 디스크는 부팅하지 않고 값 없는 CD-ROM은 가장 큰 값 + 1부터 드라이브 순.
 * 255를 넘는 자리는 없음(null)이다.
 */
export function effectiveBoot(
  disks: readonly (number | null)[],
  cdroms: readonly (number | null)[],
): { disks: (number | null)[]; cdroms: (number | null)[] } {
  if (cdroms.length === 0) {
    return { disks: [...disks], cdroms: [] };
  }
  const given = [...disks, ...cdroms].filter((o): o is number => o !== null);
  // 디스크에 값이 하나도 없으면 디스크를 가장 큰 값(없으면 0) 뒤에 차례로
  const numbered = disks.every((o) => o === null);
  const start = given.length === 0 ? 1 : Math.max(...given) + 1;
  const outDisks = numbered ? disks.map((_, i) => start + i) : [...disks];
  let next = numbered ? start + disks.length : start;
  const outCdroms = cdroms.map((o) => o ?? next++);
  const narrow = (o: number | null) => (o !== null && o > MAX_BOOT_ORDER ? null : o);
  return { disks: outDisks.map(narrow), cdroms: outCdroms.map(narrow) };
}

/** 서버의 `boot_order`(u8) 최댓값 */
export const MAX_BOOT_ORDER = 255;

/** 부팅 장치 하나: 디스크·CD-ROM과 그 순번 */
export interface BootDevice {
  kind: "disk" | "cdrom";
  index: number;
}

/**
 * 부팅 순서대로 놓은 장치(값이 같으면 디스크 먼저, 드라이브 순)와 부팅하지 않는 장치. `effectiveBoot`의 결과를 쓴다.
 */
export function bootList(
  disks: readonly (number | null)[],
  cdroms: readonly (number | null)[],
): { booting: BootDevice[]; off: BootDevice[] } {
  const boot = effectiveBoot(disks, cdroms);
  const all = [
    ...boot.disks.map((order, index) => ({ kind: "disk" as const, index, order })),
    ...boot.cdroms.map((order, index) => ({ kind: "cdrom" as const, index, order })),
  ];
  const booting = all
    .filter((d) => d.order !== null)
    .sort((a, b) => a.order! - b.order!)
    .map(({ kind, index }) => ({ kind, index }));
  const off = all.filter((d) => d.order === null).map(({ kind, index }) => ({ kind, index }));
  return { booting, off };
}

/** 장치 이름(`disk0`, `cdrom1` — CLI `--boot`와 같은 이름) */
export function deviceName(d: BootDevice): string {
  return `${d.kind}${d.index}`;
}

/**
 * 부팅 순서를 `booting` 차례로 정한다: 1, 2, …를 명시하고, 빠진 디스크는 부팅하지 않는다(빈 값). CD-ROM은 늘
 * 부팅한다(서버 규칙 — 값 없는 CD-ROM은 맨 뒤) — `booting`에 없는 CD-ROM은 끝에 붙인다.
 */
export function orderBoot<D extends { bootOrder: string }, C extends { bootOrder: string }>(
  disks: readonly D[],
  cdroms: readonly C[],
  booting: readonly BootDevice[],
): { disks: D[]; cdroms: C[] } {
  const seq = booting.filter((d) => d.index < (d.kind === "disk" ? disks.length : cdroms.length));
  cdroms.forEach((_, index) => {
    if (!seq.some((d) => d.kind === "cdrom" && d.index === index)) {
      seq.push({ kind: "cdrom", index });
    }
  });
  const at = (kind: BootDevice["kind"], index: number) => {
    const i = seq.findIndex((d) => d.kind === kind && d.index === index);
    return i === -1 ? "" : String(i + 1);
  };
  return {
    disks: disks.map((d, i) => ({ ...d, bootOrder: at("disk", i) })),
    cdroms: cdroms.map((c, i) => ({ ...c, bootOrder: at("cdrom", i) })),
  };
}
