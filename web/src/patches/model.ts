// 보안 패치(계획 199)의 상태 판정: 노드와 VM이 알린 보고(`status.os_patches`)를 상태 하나와 할 일로.
import type { components } from "@/api/schema";
import type { Node, Vm, Volume } from "@/api/types";
import { isIso } from "@/isos/isos";
import { isTemplate } from "@/templates/templates";
import { holdsFt } from "@/vms/ft/model";

type Schemas = components["schemas"];
export type Report = Schemas["OsPatchReport"];
export type Problem = Schemas["OsPatchProblem"];
export type Advisory = Schemas["OsAdvisory"];

/** 모든 노드가 알아야 하는 기능(서버 `node::OS_PATCHING`) */
export const OS_PATCHING = "os-patching";

export type PatchState =
  | "patches"
  | "reboot"
  | "current"
  /** 공지가 없다고 한 패치 파일이 오래되었다: 그 뒤의 공지는 모른다 */
  | "oldFile"
  /** 쓴 원본에 보안 공지가 없다(배포판 설치 DVD) */
  | "noAdvisories"
  | "failed"
  | "never"
  | "off"
  | "noAgent";

/** 심각·중요 말고의 공지 수(apt는 심각도를 모른다) */
export const others = (r: Report) => r.counts.medium + r.counts.low + r.counts.unrated;
export const urgent = (r: Report) => r.counts.critical + r.counts.high;
export const total = (r: Report) => urgent(r) + others(r);

/** 패치 파일로 확인한 결과를 "최신"으로 볼 수 있는 기간 */
const FRESH_FILE = 30 * 24 * 3600 * 1000;

export function reportState(r: Report | null | undefined): PatchState {
  if (!r) return "never";
  if (r.problem || r.error) return "failed";
  if (r.checked_at == null) return "never";
  if (total(r) > 0) return "patches";
  if (r.reboot_required) return "reboot";
  if (r.advisories_missing) return "noAdvisories";
  return r.source_made && Date.now() - Date.parse(r.source_made) > FRESH_FILE
    ? "oldFile"
    : "current";
}

/** 에이전트 채널이 있는 VM(서버 `VmSpec::agent_channel`) */
const hasChannel = ({ spec: { guest_agent: agent, ha } }: Vm) =>
  agent != null || (typeof ha === "object" && ha?.guest_watch != null);
const running = (vm: Vm) => vm.status.phase === "running";

/** 확인한 적이 없으면 확인할 수 없는 까닭이 상태다. */
export function vmState(vm: Vm): PatchState {
  const state = reportState(vm.status.os_patches);
  if (state !== "never") return state;
  if (!hasChannel(vm)) return "noAgent";
  return running(vm) ? "never" : "off";
}

/** 패치를 설치할 수 없는 까닭(`patches.block.<값>`) */
export type Block = "off" | "ft" | "noAgent" | Extract<Problem, `agent_${string}` | "unsupported">;

export function vmBlock(vm: Vm): Block | null {
  if (!running(vm)) return "off";
  if (!hasChannel(vm)) return "noAgent";
  if (holdsFt(vm)) return "ft";
  const p = vm.status.os_patches?.problem;
  return p === "agent_missing" || p === "agent_old" || p === "agent_denied" || p === "unsupported"
    ? p
    : null;
}

/** 게스트 OS가 있는 VM(템플릿·컨테이너 빼고) */
export const guests = (vms: readonly Vm[]) =>
  vms.filter((vm) => !isTemplate(vm) && !vm.spec.container);
/** OS를 패치하는 노드(위트니스는 사람이 따로 한다) */
export const hosts = (nodes: readonly Node[]) => nodes.filter((n) => !n.spec.witness);

/** 패치 스크립트가 만든 파일(이름이 `orbivisor-patch-`로 시작한다) */
export const isPatchFile = (v: Volume) => isIso(v) && v.name.startsWith("orbivisor-patch");

const DISTROS: Record<string, string> = {
  rocky: "Rocky Linux",
  almalinux: "AlmaLinux",
  rhel: "RHEL",
  centos: "CentOS",
  ol: "Oracle Linux",
  fedora: "Fedora",
  debian: "Debian",
  ubuntu: "Ubuntu",
};

/** `rocky-10-x86_64` → `Rocky Linux 10 (x86_64)` */
export function osLabel(slug: string): string {
  const m = /^([a-z]+)-([0-9.]+)-(.+)$/.exec(slug);
  return m ? `${DISTROS[m[1]!] ?? m[1]} ${m[2]} (${m[3]})` : slug;
}

/** 패치 파일을 만들어 본 배포판 이미지(`scripts/test-patch-iso.sh`). 없으면 같은 OS의 PC나 VM에서 만든다(RHEL은 구독이 있어야 한다). */
export function containerImage(slug: string): string | null {
  const [id, major] = slug.split("-");
  switch (id) {
    case "rocky":
      return `docker.io/rockylinux/rockylinux:${major}`;
    case "debian":
      return `docker.io/library/debian:${major}`;
    case "ubuntu":
      return `docker.io/library/ubuntu:${major}.04`;
    default:
      return null;
  }
}

/** 노드와 게스트가 쓰는 OS의 이름표(겹침 없이, 이름 순) */
export function osSlugs(reports: readonly (Report | null | undefined)[]): string[] {
  return [...new Set(reports.flatMap((r) => (r?.os ? [r.os] : [])))].sort();
}

/** 화면 위의 "지금 할 일" 하나. 급한 것부터 */
export type Step =
  | "offline"
  | "source"
  | "nodes"
  | "rebootNodes"
  | "vms"
  | "failed"
  | "noAdvisories"
  | "oldFile"
  | "waiting"
  | "done";

export function nextStep(nodes: readonly Node[], vms: readonly Vm[]): Step {
  const ours = nodes.map((n) => n.status.os_patches);
  const states = ours.map(reportState);
  const problem = (p: Problem) => ours.some((r) => r?.problem === p);
  if (problem("unreachable")) return "offline";
  if (problem("source")) return "source";
  if (states.includes("patches")) return "nodes";
  if (states.includes("reboot")) return "rebootNodes";
  if (vms.some((vm) => ["patches", "reboot"].includes(vmState(vm)) && !vmBlock(vm))) return "vms";
  if (states.includes("failed")) return "failed";
  // 공지 정보가 없으면 "모두 설치됨"이라고 말할 수 없다.
  if (states.includes("noAdvisories")) return "noAdvisories";
  if (states.includes("oldFile")) return "oldFile";
  return states.includes("never") ? "waiting" : "done";
}

type Plan = Schemas["UpgradePlan"];

/** 계획에서 멈추지 않고 옮기는 VM 수와, 멈추는 VM의 이름(노드를 비우지 않는 줄은 빼고) */
export function impact(plan: Plan): { live: number; stops: string[] } {
  const vms = plan.nodes.filter((n) => !n.skip).flatMap((n) => n.vms);
  const stops = vms.filter((v) => v.action === "cold" || v.action === "stay").map((v) => v.name);
  // 여러 노드를 거치며 같은 VM이 두 번 나올 수 있다.
  const live = new Set(vms.filter((v) => v.action === "live").map((v) => v.name));
  return {
    live: [...live].filter((name) => !stops.includes(name)).length,
    stops: [...new Set(stops)],
  };
}
