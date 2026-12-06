// 이전·가져오기의 원본 표(계획 80 §5): 새 이전 작성기의 [원본] 카드(CX-10)가 이 표를 읽는다. 새 원본은 표 한 줄과 원본
// 작성기(`migrate/create/`) 하나다. 서버 API는 원본마다 지금 것 그대로다.
import {
  Cloud,
  Disc,
  File,
  HardDrive,
  type LucideIcon,
  Monitor,
  Orbit,
  Server,
} from "lucide-react";

import type { Kind, Permissions, Privilege } from "@/auth/permissions";

export type SourceId = "vmware" | "proxmox" | "hyperv" | "ova" | "disk" | "esxi" | "orbivisor";

/** 카드 묶음(가상화 플랫폼 / 파일 / Orbivisor) */
export type SourceGroup = "platform" | "file" | "orbivisor";

/** 마법사 단계 이름(`migrations.step.<id>` — 단계 표시 `WizardSteps`의 기본 이름) */
export type StepId =
  "source" | "connect" | "upload" | "vms" | "target" | "spec" | "method" | "confirm";

export interface MigrateSource {
  id: SourceId;
  group: SourceGroup;
  icon: LucideIcon;
  /** 카드 아래 배지(`migrations.badge.<key>`). `brand`면 브랜드 색 */
  badges: { key: string; brand?: boolean }[];
  /** 아직 없는 원본(카드만 — 누르면 "준비 중" 안내) */
  soon?: boolean;
  /** 고를 수 있는지 보는 권한: 읽어야 하는 종류와 루트에 있어야 하는 권한 */
  reads?: Kind[];
  needs?: Privilege[];
}

/**
 * 마법사가 만든 리소스(디스크 이미지로 만든 VM — 값 `disk_image`, 다른 클러스터에서 옮기는 복구 계획 — `orbivisor`)에 서버가
 * 다는 레이블(서버 `MIGRATED_FROM_LABEL`). 만들기 요청의 `?migrated_from=`로 서버에 알리고, 사용자는 붙이거나 지울 수 없다
 * (리뷰 2). 이전·가져오기 목록이 이 레이블로 그 줄을 찾는다.
 */
export const MIGRATED_FROM_LABEL = "orbivisor.io/migrated-from";

export const SOURCE_GROUPS: readonly SourceGroup[] = ["platform", "file", "orbivisor"];

export const SOURCES: readonly MigrateSource[] = [
  {
    id: "vmware",
    group: "platform",
    icon: Cloud,
    badges: [{ key: "warm", brand: true }, { key: "many" }, { key: "revert" }],
    reads: ["vmware-source", "vmware-migration"],
    needs: ["vm.create"],
  },
  {
    id: "proxmox",
    group: "platform",
    icon: Server,
    badges: [{ key: "soon" }],
    soon: true,
  },
  {
    id: "hyperv",
    group: "platform",
    icon: Monitor,
    badges: [{ key: "soon" }],
    soon: true,
  },
  {
    // 서버가 OVA를 받아 풀어 본 뒤(가져오기 리소스) 마법사 안에서 대상 맞추기(실행 폼)를 잇는다. 실행하면 가져오기 화면.
    id: "ova",
    group: "file",
    icon: File,
    badges: [{ key: "cold" }],
    needs: ["vm.create"],
  },
  {
    // qcow2·vmdk·raw(서버 `SourceFormat`) — vhdx는 노드 변환을 확인하기 전까지 받지 않는다(계획 80 제한).
    id: "disk",
    group: "file",
    icon: HardDrive,
    badges: [{ key: "upload" }],
    needs: ["vm.create", "storage.allocate"],
  },
  {
    id: "esxi",
    group: "file",
    icon: Disc,
    badges: [{ key: "cold" }],
    needs: ["vm.create"],
  },
  {
    // 원격 복제(백업 사본)로 옮기고 이쪽에서 켠다 — 복구 계획의 계획된 이전(계획 76)을 만든다.
    id: "orbivisor",
    group: "orbivisor",
    icon: Orbit,
    badges: [{ key: "replication" }, { key: "nearZero", brand: true }],
    reads: ["remote"],
    needs: ["cluster.admin"],
  },
];

export function sourceOf(id: string | null | undefined): MigrateSource | undefined {
  return SOURCES.find((s) => s.id === id);
}

/** 이 사용자가 고를 수 있는지. 못 고르면 없는 권한(카드의 까닭) */
export function missingPrivilege(
  source: MigrateSource,
  perms: Pick<Permissions, "has" | "reads">,
): Privilege | Kind | null {
  for (const kind of source.reads ?? []) {
    if (!perms.reads(kind)) {
      return kind;
    }
  }
  for (const privilege of source.needs ?? []) {
    if (!perms.has(privilege)) {
      return privilege;
    }
  }
  return null;
}
