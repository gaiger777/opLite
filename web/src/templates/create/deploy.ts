// 템플릿 배포의 값·검사·요청(만들기 개편 CX-9 — 순수 함수, 시험이 바이트를 비교): 값 꼴은 옛 배포 서랍의 칸 그대로(이름 패턴·개수·
// 첫 번호·디스크 복제 방식·풀·노드·켜기) + VM 패널 묶음의 `VmShape`(vCPU·메모리·CPU·NUMA·디스크 크기·NIC·주소·cloud-init).
// 요청은 VM마다 `cloneBody(이름, 덮어쓰기)` — 옛 서랍과 같은 셈이라 같은 값이면 같은 바이트다.
import type { components } from "@/api/schema";
import type { Network, Node, StoragePool, Vm, Volume } from "@/api/types";
import type { Problem } from "@/composer/problems";
import {
  cloneBody,
  type DeployMode,
  type DeployOverrides,
  deployNames,
  diskVolumes,
  linkableDisks,
  templateNode,
} from "@/templates/templates";
import {
  baseFromSpec,
  emptyShape,
  type VmBase,
  type VmPanelOptions,
  type VmShape,
  vmShapeProblems,
  vmShapeRequest,
} from "@/vmBuilder/panelSet";
import { validName } from "@/vms/form";

type CloneRequest = components["schemas"]["CloneRequest"];

export interface DeployValues {
  /** 이름 패턴(`{n}`이 번호) */
  name: string;
  count: string;
  first: string;
  mode: DeployMode;
  /** 디스크를 둘 풀(빈 글 — 템플릿과 같은 풀) */
  pool: string;
  /** 켤 노드(빈 글 — 스케줄러) */
  node: string;
  start: boolean;
  vm: VmShape;
  /** GPU 청구(계획 94): null은 템플릿 것 그대로, 풀이 빈 글이면 GPU 빼기 */
  gpu: DeployGpu | null;
}

/** 배포가 주는 GPU 청구 하나(프로필은 passthrough면 빈 글) */
export interface DeployGpu {
  pool: string;
  profile: string;
  count: number;
}

/** 배포가 읽는 것 */
export interface DeployWorld {
  template: Vm;
  vms: readonly Vm[];
  volumes: readonly Volume[];
  pools: readonly StoragePool[];
  nodes: readonly Node[];
  networks: readonly Network[];
}

/** 템플릿 배포의 VM 패널 묶음(늘리기만 하는 디스크·바꾸지 않으면 그대로인 NIC·전체 cloud-init) */
export const DEPLOY_VM: VmPanelOptions = {
  disks: "grow",
  nics: "keep",
  cloudInit: "full",
  idPrefix: "deploy",
};

export function deployBase(w: DeployWorld): VmBase {
  return baseFromSpec(w.template.spec, diskVolumes(w.template, w.volumes));
}

/** 첫 값: 옛 서랍과 같다 — 이름 `<템플릿>-{n}`, 1개, 첫 번호 1, 되는 디스크는 연결 복제, 템플릿과 같은 풀 */
export function initialDeploy(w: DeployWorld): DeployValues {
  return {
    name: `${w.template.name}-{n}`,
    count: "1",
    first: "1",
    mode: "auto",
    pool: "",
    node: "",
    start: false,
    vm: emptyShape(deployBase(w)),
    gpu: null,
  };
}

/** 만들 VM 이름(틀리면 빈 목록) */
export function namesOf(v: DeployValues): string[] {
  const parsed = deployNames(v.name, Number(v.count), Number(v.first));
  return "names" in parsed ? parsed.names : [];
}

/** 디스크마다 연결 복제가 되는지(고른 풀에서) */
export function linkableOf(v: DeployValues, w: DeployWorld): boolean[] {
  return linkableDisks(diskVolumes(w.template, w.volumes), [...w.pools], v.pool);
}

/** 배포 Task가 돌 노드(서버의 `template_node`) */
export function taskNode(w: DeployWorld, serving: string | undefined) {
  return templateNode(w.template, [...w.volumes], [...w.pools], [...w.nodes], serving);
}

/** 옛 서랍의 검사 그대로(이름·개수·첫 번호 → 이름 패널, 연결 복제 → 복사 패널, VM 꼴 → VM 패널) */
export function deployProblems(v: DeployValues, w: DeployWorld): Problem[] {
  const out: Problem[] = [];
  const at = (key: string, field: string, panel = "name"): Problem => ({
    at: panel,
    key,
    level: "error",
    source: "browser",
    field,
  });
  const parsed = deployNames(v.name, Number(v.count), Number(v.first));
  let names: string[] = [];
  if ("error" in parsed) {
    const field =
      { "templates.errors.pattern": "deploy-name", "templates.errors.first": "deploy-first" }[
        parsed.error
      ] ?? "deploy-count";
    out.push(at(parsed.error, field));
  } else {
    names = parsed.names;
    const taken = new Set(w.vms.map((x) => x.name));
    if (names.some((n) => !validName(n))) {
      out.push(at("forms.name", "deploy-name"));
    } else if (names.some((n) => taken.has(n))) {
      out.push(at("vmSideCreate.clone.errors.exists", "deploy-name"));
    }
  }
  if (v.mode === "linked" && linkableOf(v, w).some((ok) => !ok)) {
    out.push(at("vmSideCreate.deploy.errors.notLinkable", "deploy-mode", "copy"));
  }
  out.push(
    ...vmShapeProblems(v.vm, deployBase(w), DEPLOY_VM, {
      networks: w.networks,
      many: names.length > 1,
    }),
  );
  return out;
}

/** 덮어쓰기(옛 서랍의 `overrides` 그대로) */
export function deployOverrides(v: DeployValues, w: DeployWorld): DeployOverrides {
  const r = vmShapeRequest(v.vm, deployBase(w), w.networks);
  return {
    mode: v.mode,
    pool: v.pool,
    node: v.node,
    ...(r.vcpus !== undefined && { vcpus: r.vcpus }),
    ...(r.memoryMib !== undefined && { memoryMib: r.memoryMib }),
    nics: r.nics,
    ips: r.ips,
    disks: r.disks,
    cloudInit: r.cloudInit,
    start: v.start,
    cpu: r.cpu,
    numa: r.numa,
    ...(v.gpu && { gpus: gpusOf(v.gpu) }),
  };
}

/** 배포 GPU 값의 청구 목록(풀이 빈 글이면 빈 목록 — GPU 빼기) */
export function gpusOf(g: DeployGpu): NonNullable<CloneRequest["gpus"]> {
  return g.pool === ""
    ? []
    : [{ pool: g.pool, ...(g.profile !== "" && { profile: g.profile }), count: g.count }];
}

/** VM마다의 `POST /vms/{key}/clone` 본문(차례대로 보낸다) */
export function deployRequests(v: DeployValues, w: DeployWorld): CloneRequest[] {
  const overrides = deployOverrides(v, w);
  return namesOf(v).map((name) => cloneBody(name, overrides));
}
