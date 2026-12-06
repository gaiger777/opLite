// 이미지 받기(+템플릿)의 값·검사·요청(만들기 개편 CX-9 — 순수 함수): 빠른 카드(`DownloadCard`)와 "자세히"의 작성기
// (`DownloadCreate`)가 같은 값을 쓴다. 템플릿 VM의 꼴은 VM 패널 묶음(`vmBuilder/panelSet`)의 `VmShape` — 바탕은 2 vCPU·2048 MiB·
// 이미지 디스크 하나·NIC 하나(네트워크는 꼭 고름)·첫 부팅은 사용자·비밀번호·SSH 키. 요청은 옛 서랍 그대로
// (`POST /image-catalog/{id}/download {pool, arch, name?, template?}`).
import type { TFunction } from "i18next";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Network, Node, StoragePool, Vm, Volume } from "@/api/types";
import type { Problem } from "@/composer/problems";
import { type Auto, roomiestPool, uniqueName } from "@/composer/suggest";
import { type CatalogEntry, defaultVolumeName } from "@/images/images";
import { volumeNameError } from "@/storage/volumes";
import { trackTask } from "@/tasks/tasks";
import {
  emptyShape,
  type VmBase,
  type VmPanelOptions,
  type VmShape,
  vmShapeErrors,
  vmShapeProblems,
  vmShapeRequest,
} from "@/vmBuilder/panelSet";
import { toCloudInit } from "@/vms/cloudInit";
import { validName } from "@/vms/form";

type CatalogTemplate = components["schemas"]["CatalogTemplate"];
type DownloadRequest = components["schemas"]["CatalogDownloadRequest"];

export interface DownloadValues {
  /** 고른 풀(null — 자동) */
  pool: string | null;
  /** 볼륨 이름(빈 글 — 서버의 제안 이름) */
  name: string;
  /** 받은 뒤 템플릿도 만듦 */
  template: boolean;
  tmplName: string;
  vm: VmShape;
}

export interface DownloadWorld {
  entry: CatalogEntry;
  /** 받을 수 있는 풀(노드를 읽지 못하면 모두) */
  pools: readonly StoragePool[];
  nodes: readonly Node[];
  volumes: readonly Volume[];
  vms: readonly Vm[];
  networks: readonly Network[];
  /** 루트 vm.create(템플릿은 폴더 없이 루트에 만든다 — 설계 §18) */
  canTemplate: boolean;
}

/** 이미지 템플릿의 VM 패널 묶음(이미지 이상인 디스크·꼭 고르는 네트워크·사용자·비밀번호·SSH 키) */
export const IMAGE_VM: VmPanelOptions = {
  disks: "atLeast",
  nics: "required",
  cloudInit: "basic",
  idPrefix: "image",
};

/** 템플릿 VM의 바탕(옛 서랍의 첫 값: 2 vCPU, 2048 MiB, 이미지 크기 그대로) */
export function imageBase(entry: CatalogEntry): VmBase {
  return {
    vcpus: 2,
    memoryMib: 2048,
    disks: [{ label: defaultVolumeName(entry), bytes: entry.min_size_bytes ?? null }],
    nics: [{ network: "", model: "virtio" }],
  };
}

export function initialDownload(w: DownloadWorld): DownloadValues {
  return {
    pool: null,
    name: "",
    template: false,
    tmplName: uniqueName(
      `${defaultVolumeName(w.entry)}-tmpl`,
      w.vms.map((v) => v.name),
    ),
    vm: emptyShape(imageBase(w.entry), IMAGE_VM),
  };
}

/** 자동 풀: 여유가 가장 큰 풀 */
export function autoPool(w: DownloadWorld): Auto<StoragePool> | null {
  return roomiestPool(w.pools, w.nodes);
}

export function poolOf(v: DownloadValues, w: DownloadWorld): string {
  return v.pool ?? autoPool(w)?.value.name ?? "";
}

/** 옛 서랍의 검사 그대로(풀·볼륨 이름 → 받기 패널, 템플릿 이름 → 템플릿 패널, VM 꼴 → VM 패널) */
export function downloadProblems(v: DownloadValues, w: DownloadWorld): Problem[] {
  const out: Problem[] = [];
  const at = (panel: string, key: string, field: string): Problem => ({
    at: panel,
    key,
    level: "error",
    source: "browser",
    field,
  });
  if (!poolOf(v, w)) {
    out.push(at("pool", "vmForm.errors.pool", "image-pool"));
  }
  const volumeName = v.name.trim() === "" ? defaultVolumeName(w.entry) : v.name.trim();
  const nameError = volumeNameError(
    volumeName,
    w.volumes.map((x) => x.name),
  );
  if (nameError) {
    out.push(at("volume", nameError, "image-name"));
  }
  if (v.template) {
    if (!validName(v.tmplName)) {
      out.push(at("template", "forms.name", "image-tmpl-name"));
    } else if (w.vms.some((x) => x.name === v.tmplName)) {
      out.push(at("template", "vmSideCreate.clone.errors.exists", "image-tmpl-name"));
    }
    out.push(...vmShapeProblems(v.vm, imageBase(w.entry), IMAGE_VM, { networks: w.networks }));
  }
  return out;
}

/** 빠른 카드의 칸 오류(템플릿 VM 꼴 — 칸 이름 그대로) */
export function templateErrors(v: DownloadValues, w: DownloadWorld) {
  return vmShapeErrors(v.vm, imageBase(w.entry), IMAGE_VM, w.networks);
}

/** 템플릿 VM 꼴(옛 서랍의 `draft` 그대로) */
export function templateDraft(v: DownloadValues, w: DownloadWorld): CatalogTemplate {
  const base = imageBase(w.entry);
  const r = vmShapeRequest(v.vm, base, w.networks);
  const size = r.disks[0];
  // 옛 서랍은 NIC 수 1로 SDN 여부 없이 셌다(템플릿의 NIC 주소는 IPAM이 아니라 서버가 늘 지운다).
  const cloudInit = toCloudInit(v.vm.cloudInit, 1);
  return {
    name: v.tmplName,
    network: v.vm.nics[0] ?? "",
    vcpus: r.vcpus ?? base.vcpus,
    memory_mib: r.memoryMib ?? base.memoryMib,
    ...(size != null && { size_bytes: size }),
    ...(cloudInit && Object.keys(cloudInit).length > 0 && { cloud_init: cloudInit }),
  };
}

export function downloadRequest(v: DownloadValues, w: DownloadWorld): DownloadRequest {
  const draft = v.template ? templateDraft(v, w) : undefined;
  return {
    pool: poolOf(v, w),
    arch: w.entry.arch,
    ...(v.name.trim() !== "" && { name: v.name.trim() }),
    ...(draft && { template: draft }),
  };
}

/** 받기(카드·작성기가 함께): 요청을 보내고 Task를 알림에 건다. */
export async function postDownload(t: TFunction, entry: CatalogEntry, req: DownloadRequest) {
  const task = await call(
    api.POST("/image-catalog/{id}/download", { params: { path: { id: entry.id } }, body: req }),
  );
  const volumeName = req.name ?? defaultVolumeName(entry);
  trackTask(
    task,
    req.template
      ? t("vmSideCreate.images.downloadTemplateOp", {
          name: volumeName,
          template: req.template.name,
        })
      : t("tasks.op.volume-download", { target: volumeName }),
  );
  return { name: volumeName };
}
