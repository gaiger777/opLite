// 화면 설명(ⓘ 패널 · 도움말)의 시작 단계(계획 116 — 설계 §6): 메뉴 화면마다 처음 할 일(실제 상태로 저절로 체크, 저마다 바로 가는
// 동작). 문구는 늦게 받는 `pageGuide` 묶음이다. 그리기와 떨어져 있어 시험이 바로 부른다.
import type { Resources, WatchKind } from "@/api/types";
import type { Privilege } from "@/auth/permissions";
import { FROM_IMAGE_LABEL, isImage } from "@/images/library";
import { isIso } from "@/isos/isos";
import { isShared } from "@/storage/pools";
import { isTemplate } from "@/templates/templates";
import { haEnabled } from "@/vms/ha";

/** 메뉴 화면 주소 → 안내 id(`/` → `home`, `/settings/ha` → `settings-ha`, `/vms/-new` → `vms--new`) */
export function guideId(path: string): string {
  return path === "/" ? "home" : path.slice(1).replace(/\//g, "-");
}

/** 바로 가는 곳: 주소와 문구에 붙일 이름(`{{name}}`) — 목록에 따라 정할 때 */
export interface StepLink {
  to: string;
  name?: string;
}

/**
 * 처음 할 일 하나: 문구 `pageGuide.steps.<id>`, 그 종류 목록으로 했는지 보고, `to`로 바로 간다. `to`가 목록으로 정하는 것이면
 * 갈 곳이 없을 때(`undefined`) 링크 없이 글로만 보인다 — 같은 화면을 다시 여는 죽은 링크를 두지 않는다.
 */
export interface GuideStep<K extends WatchKind = WatchKind> {
  id: string;
  kind: K;
  /** 이 일을 하는 데 필요한 권한(없는 사용자에게는 관리자가 할 일로 보인다) */
  needs?: Privilege;
  done(items: readonly Resources[K][]): boolean;
  to: string | ((items: readonly Resources[K][]) => StepLink | undefined);
}

const step = <K extends WatchKind>(s: GuideStep<K>) => s as unknown as GuideStep;
const any = () => true;

const POOL = step({
  id: "pool",
  kind: "storage-pool",
  needs: "storage.config",
  done: (l) => l.some(any),
  to: "/storage-pools?create=1",
});
const NETWORK = step({
  id: "network",
  kind: "network",
  needs: "network.config",
  done: (l) => l.some(any),
  to: "/networks?create=1",
});
const IMAGE = step({
  id: "image",
  kind: "volume",
  needs: "storage.allocate",
  done: (l) => l.some((v) => isImage(v) || isIso(v)),
  to: "/images?create=1",
});
const VM = step({
  id: "vm",
  kind: "vm",
  needs: "vm.create",
  done: (l) => l.some((v) => !isTemplate(v)),
  to: "/vms/-new",
});
const SECURITY_GROUP = step({
  id: "securityGroup",
  kind: "security-group",
  needs: "network.config",
  done: (l) => l.some(any),
  to: "/security-groups?create=1",
});
const BACKUP_JOB = step({
  id: "backupJob",
  kind: "backup-job",
  needs: "backup.job",
  done: (l) => l.some(any),
  to: "/backup-jobs?create=1",
});

/**
 * 이미지로 VM 만들기: 준비된 이미지 가운데 가장 최근 것(id가 UUIDv7 — 클수록 나중)으로 VM 만들기를 바로 연다(이미지 목록 줄의
 * [VM 만들기]와 같은 주소). 준비된 이미지가 없으면 갈 곳이 없다(먼저 올리기).
 */
function newestImageVm(volumes: readonly Resources["volume"][]): StepLink | undefined {
  const ready = volumes.filter((v) => isImage(v) && v.status.phase === "ready");
  const newest = ready.reduce<(typeof ready)[number] | undefined>(
    (a, v) => (!a || v.id > a.id ? v : a),
    undefined,
  );
  return (
    newest && {
      to: `/vms/-new?purpose=image&image=${encodeURIComponent(newest.name)}`,
      name: newest.name,
    }
  );
}

/** HA는 VM 목록의 HA 칸 스위치로 켠다(계획 135) — VM 목록으로 간다(VM이 없으면 글로만) */
function vmListForHa(vms: readonly Resources["vm"][]): StepLink | undefined {
  return vms.some((v) => !isTemplate(v)) ? { to: "/vms" } : undefined;
}

/** 화면마다 처음 할 일(없는 화면은 소개와 움직임만) */
export const GUIDE_STEPS: Record<string, readonly GuideStep[]> = {
  // 홈은 첫 걸음 카드가 같은 단계를 단추와 함께 보인다 — 두 벌 두지 않는다
  vms: [POOL, NETWORK, IMAGE, VM],
  images: [
    step({
      id: "image",
      kind: "volume",
      needs: "storage.allocate",
      done: (l) => l.some(isImage),
      to: "/images?create=1",
    }),
    step({
      id: "imageVm",
      kind: "volume",
      needs: "vm.create",
      done: (l) => l.some((v) => !!v.labels?.[FROM_IMAGE_LABEL]),
      to: newestImageVm,
    }),
  ],
  "storage-pools": [
    POOL,
    step({
      id: "sharedPool",
      kind: "storage-pool",
      needs: "storage.config",
      done: (l) => l.some(isShared),
      to: "/storage-pools?tab=guide",
    }),
  ],
  volumes: [
    POOL,
    step({
      id: "disk",
      kind: "volume",
      needs: "storage.allocate",
      done: (l) => l.some((v) => !isImage(v) && !isIso(v)),
      to: "/volumes?create=1",
    }),
  ],
  networks: [NETWORK, SECURITY_GROUP],
  "security-groups": [SECURITY_GROUP],
  backups: [
    BACKUP_JOB,
    // 백업은 이 화면 목록에 생긴다 — 갈 곳이 없어 글로만 보인다
    step({ id: "backup", kind: "backup", done: (l) => l.some(any), to: () => undefined }),
  ],
  "backup-jobs": [BACKUP_JOB],
  "ha-groups": [
    step({
      id: "haGroup",
      kind: "ha-group",
      needs: "cluster.admin",
      done: (l) => l.some(any),
      to: "/ha-groups?create=1",
    }),
    step({
      id: "haVm",
      kind: "vm",
      needs: "vm.config",
      done: (l) => l.some((v) => !isTemplate(v) && haEnabled(v.spec)),
      to: vmListForHa,
    }),
  ],
  "placement-rules": [
    step({
      id: "placementRule",
      kind: "placement-rule",
      needs: "cluster.admin",
      done: (l) => l.some(any),
      to: "/placement-rules?create=1",
    }),
  ],
  templates: [
    step({
      id: "template",
      kind: "vm",
      needs: "vm.config",
      done: (l) => l.some(isTemplate),
      to: "/vms",
    }),
  ],
};
