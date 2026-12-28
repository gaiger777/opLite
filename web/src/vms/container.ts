import type { TFunction } from "i18next";
import type { Vm } from "@/api/types";

type HasContainer = { spec: Pick<Vm["spec"], "container"> };

/** 노드의 커널을 함께 쓰는 컨테이너인지(격리 "일반"). 강한 격리(계획 176)는 자기 커널로 돈다. */
export function sharesKernel(vm: HasContainer): boolean {
  return vm.spec.container != null && vm.spec.container.isolation !== "vm";
}

/** 강한 격리 컨테이너인지 */
export function strongContainer(vm: HasContainer): boolean {
  return vm.spec.container?.isolation === "vm";
}

/** 노드가 컨테이너를 켤 수 없는 까닭(서버의 영어 글)의 앞부분 → `containerReason.*` */
const REASONS: [RegExp, string][] = [
  [/^(this node has no hardware virtualization)/, "kvm"],
  [/^(no helper image|the helper image)/, "image"],
  [/^(crun is not installed|crun 1[.]8 or newer)/, "crun"],
  [/^(the mount command cannot shift)/, "mount"],
  [/^(this node does not use cgroup v2)/, "cgroup"],
  [/^(user namespaces are turned off)/, "userns"],
  [/^(the SELinux policy has no container domain)/, "selinux"],
];

/** 노드가 컨테이너를 켤 수 없는 까닭. 모르는 글은 그대로 보인다. */
export function containerReason(t: TFunction, reason: string): string {
  const key = REASONS.find(([start]) => start.test(reason))?.[1];
  return key ? t(`containerReason.${key}`) : reason;
}
