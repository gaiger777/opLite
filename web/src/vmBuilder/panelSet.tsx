// VM 패널 묶음(만들기 개편 CX-9 — 설계 §10 줄 39·41, §11 "새 이전"): VM 꼴을 다시 짜지 않고 다른 작성기가 VM 빌더의 칸
// 그대로(계산 = 크기 프리셋 `SIZES` + vCPU·메모리 + CPU 모델·NUMA, 디스크, NIC 네트워크·주소, 첫 부팅 자동 설정)를 `ComposerSpec`의
// 패널로 쓴다. 템플릿 배포(`templates/create/DeployCreate.tsx`)와 이미지 받기의 템플릿(`images/create/DownloadCreate.tsx`)이 쓰고,
// 새 이전(CX-10)도 이것을 쓴다.
//
// 쓰는 법(흐름 쪽):
// 1. 흐름의 값 `V` 안에 `VmShape` 하나를 둔다(`emptyShape(base)`로 시작 — 빈 칸 = 바탕 값 그대로).
// 2. 바탕 `VmBase`를 만든다(`baseFromSpec(spec, disks)` — 템플릿·스냅샷의 VmSpec에서, 또는 손으로 — 이미지는 2 vCPU·2 GiB).
// 3. `vmPanels({ t, opts, get, put, base, networks, at })`가 돌려주는 패널을 `ComposerSpec.panels`에 펼쳐 넣는다
//    (id는 `VM_PANEL` — `compute`·`disks`·`nics`·`cloudInit`, 바탕에 디스크·NIC가 없으면 그 패널은 숨음).
// 4. `problems`에 `vmShapeProblems(shape, base, opts, ctx)`를, 요청에는 `vmShapeRequest(shape, base, networks)`의 덮어쓰기를 쓴다
//    (바꾼 칸만 — 템플릿 배포의 `cloneBody`와 같은 셈, 바이트 같음).
// 문구는 빌더 묶음(`vmBuilder.set.*`·`vmBuilder.slot.*`·`vmBuilder.part.size.*`)이라 그 흐름의 문구 문에서
// `loadBuilderStrings()`를 함께 부른다.
import type { TFunction } from "i18next";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";

import type { Network, Volume, VmSpec } from "@/api/types";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceList, PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import type { CreateCtx, GridAt, PanelSpec, PickerProps } from "@/composer/types";
import { archOf } from "@/cpu/cpu";
import { CpuChoice, type CpuPick, cpuOverride } from "@/cpu/CpuChoice";
import { formatBytes, formatMib } from "@/lib/format";
import {
  memoryHotplug,
  numaFrom,
  type NumaOverride,
  numaOverride,
  type NumaValues,
  overrideErrors,
} from "@/numa/numa";
import { NumaChoice } from "@/numa/NumaSection";
import { ipsOverride, ipamNetworkNamed } from "@/sdn/ips";
import { SIZES, type Size } from "@/vmBuilder/model/parts";
import {
  type CloudInit,
  type CloudInitValues,
  cloudInitErrors,
  emptyCloudInit,
  keyLines,
  toCloudInit,
  validateKeys,
} from "@/vms/cloudInit";
import { gibToBytes, MAX_VCPUS, MIN_MEMORY_MIB, type NicRow } from "@/vms/form";
import { CloudInitSection } from "@/vms/form/CloudInitSection";

const MIB = 1024 ** 2;

/** 패널 id(흐름은 다른 패널에 이 id를 쓰지 않는다) */
export const VM_PANEL = {
  compute: "compute",
  disks: "disks",
  nics: "nics",
  cloudInit: "cloudInit",
} as const;
export type VmPanelId = (typeof VM_PANEL)[keyof typeof VM_PANEL];

/** VM 꼴의 값: 빈 글·null은 바탕(`VmBase`) 그대로다. */
export interface VmShape {
  /** vCPU 수 */
  cpus: string;
  /** 메모리(MiB) */
  memory: string;
  /** CPU 모델·플래그(바꾸지 않았으면 null) */
  cpu: CpuPick | null;
  /** CPU 배치·NUMA(바꾸지 않았으면 null) */
  numa: NumaValues | null;
  /** 디스크마다 새 크기(GiB) */
  sizes: string[];
  /** NIC마다 네트워크 */
  nics: string[];
  /** NIC마다 SDN 주소(`10.0.0.5, fd00::5`) */
  ips: string[];
  cloudInit: CloudInitValues;
}

/** 바탕: 덮어쓸 VM의 지금 꼴(템플릿·스냅샷) 또는 흐름의 기본 꼴(이미지 템플릿) */
export interface VmBase {
  vcpus: number;
  memoryMib: number;
  /** 원본 VmSpec — 있을 때만 CPU 모델·NUMA 칸(덮어쓰기의 비교 기준) */
  spec?: VmSpec;
  disks: { label: string; bytes: number | null }[];
  nics: { network: string; model: NicRow["model"] }[];
}

export interface VmPanelOptions {
  /** 디스크 크기: 늘리기만(바탕보다 커야 — 템플릿 배포) 또는 바탕 이상(이미지 템플릿) */
  disks: "grow" | "atLeast";
  /** NIC 네트워크: 비우면 바탕 그대로(템플릿 배포) 또는 꼭 고름(이미지 템플릿) */
  nics: "keep" | "required";
  /** 첫 부팅: 빌더의 전체 칸(`CloudInitSection`) 또는 사용자·비밀번호·SSH 키만(늘 켬) */
  cloudInit: "full" | "basic";
  /** 칸 id 앞머리(`deploy` → `deploy-cpus`) */
  idPrefix: string;
}

/** 빈 덮어쓰기(모두 바탕 그대로). 첫 부팅은 `basic`이면 켠 채 시작한다. */
export function emptyShape(base: VmBase, opts?: Pick<VmPanelOptions, "cloudInit">): VmShape {
  return {
    cpus: "",
    memory: "",
    cpu: null,
    numa: null,
    sizes: base.disks.map(() => ""),
    nics: base.nics.map(() => ""),
    ips: base.nics.map(() => ""),
    cloudInit:
      opts?.cloudInit === "basic" ? { ...emptyCloudInit(), enabled: true } : emptyCloudInit(),
  };
}

/** VmSpec(템플릿·스냅샷)의 바탕. `disks`는 디스크 순서의 볼륨(모르면 undefined). */
export function baseFromSpec(spec: VmSpec, disks: readonly (Volume | undefined)[]): VmBase {
  return {
    vcpus: (spec.cpu.sockets ?? 1) * spec.cpu.cores,
    memoryMib: spec.memory_mib,
    spec,
    disks: (spec.disks ?? []).map((d, i) => ({
      label: d.volume,
      bytes: disks[i]?.spec.size_bytes ?? null,
    })),
    nics: (spec.nics ?? []).map((n) => ({ network: n.network, model: n.model })),
  };
}

const cpuOf = (spec: VmSpec): CpuPick => ({
  model: spec.cpu.model ?? "host",
  flags: spec.cpu.flags ?? [],
});

/** NIC마다 붙을 네트워크(바꾸지 않았으면 바탕) */
export function shapeNetworks(shape: VmShape, base: VmBase): string[] {
  return base.nics.map((n, i) => shape.nics[i] || n.network);
}

/** NIC마다 SDN 네트워크인지(주소 칸·cloud-init 주소가 IPAM 몫) */
export function shapeSdn(
  shape: VmShape,
  base: VmBase,
  networks: readonly Network[] | undefined,
): boolean[] {
  return shapeNetworks(shape, base).map((name) => name !== "" && ipamNetworkNamed(networks, name));
}

/** `min`부터 `max`까지의 정수인지 */
function intIn(value: string, min: number, max: number): boolean {
  const n = Number(value);
  return value.trim() !== "" && Number.isInteger(n) && n >= min && n <= max;
}

/** 디스크 크기 칸을 1 MiB 단위로 올린 바이트(빈 칸 null, 틀리면 undefined) */
function diskBytes(text: string): number | null | undefined {
  if (text.trim() === "") {
    return null;
  }
  const bytes = gibToBytes(text.trim());
  return bytes === undefined ? undefined : Math.ceil(bytes / MIB) * MIB;
}

/**
 * 칸 오류(칸 이름 → 번역 키 — 옛 배포·이미지 받기 대화상자의 칸 이름 그대로): `cpus`·`memory`·`numa.*`·`disk<i>`·`nic<i>`·
 * `ips<i>`·`ci.*`. `many`면 여러 VM이라 IP·호스트 이름·정적 주소를 막는다.
 */
export function vmShapeErrors(
  shape: VmShape,
  base: VmBase,
  opts: Pick<VmPanelOptions, "disks" | "nics" | "cloudInit">,
  networks: readonly Network[] | undefined,
  many = false,
): Record<string, string> {
  const found: Record<string, string> = {};
  const nicCount = base.nics.length;
  const sdn = shapeSdn(shape, base, networks);
  if (shape.cpus !== "" && !intIn(shape.cpus, 1, MAX_VCPUS)) {
    found.cpus = "vmBuilder.set.errors.vcpus";
  }
  if (shape.memory !== "" && !intIn(shape.memory, MIN_MEMORY_MIB, 16 * 1024 * 1024)) {
    found.memory = "vmBuilder.set.errors.memory";
  }
  // 덮어쓴 vCPU·메모리로 NUMA 칸을 다시 본다(바꾸지 않은 원본의 NUMA도 — vCPU를 덮어쓰면 소켓 1이라 노드 수가 틀릴 수 있다).
  if (base.spec) {
    Object.assign(
      found,
      overrideErrors(shape.numa ?? numaFrom(base.spec), base.spec, shape.cpus, shape.memory),
    );
  }
  base.disks.forEach((disk, i) => {
    const size = diskBytes(shape.sizes[i] ?? "");
    if (size === null) {
      return;
    }
    if (size === undefined) {
      found[`disk${i}`] = "vmForm.errors.size";
    } else if (opts.disks === "grow" && size <= (disk.bytes ?? 0)) {
      found[`disk${i}`] = "volumes.errors.grow";
    } else if (opts.disks === "atLeast" && disk.bytes && size < disk.bytes) {
      found[`disk${i}`] = "vmBuilder.set.errors.size";
    }
  });
  if (opts.nics === "required") {
    shapeNetworks(shape, base).forEach((name, i) => {
      if (name === "") {
        found[`nic${i}`] = "vmBuilder.set.errors.network";
      }
    });
  }
  Object.assign(
    found,
    opts.cloudInit === "basic"
      ? cloudInitErrors(shape.cloudInit, nicCount)
      : cloudInitErrors(shape.cloudInit, nicCount, sdn),
  );
  const ipTexts = shape.ips.map((text, i) => (sdn[i] ? text : ""));
  const wantIps = ipsOverride(ipTexts, found, "ips");
  // 같은 주소를 여러 VM에 줄 수 없다(CLI의 `--ip`도 `--count` 2 이상과 함께 못 쓴다).
  if (many && wantIps) {
    ipTexts.forEach((text, i) => {
      if (text.trim() !== "") {
        found[`ips${i}`] = "sdn.errors.ipCount";
      }
    });
  }
  // 여러 VM에 같은 값을 줄 수 없다(CLI와 같은 거절).
  if (many && shape.cloudInit.enabled) {
    if (shape.cloudInit.hostname.trim() !== "") {
      found["ci.hostname"] = "vmBuilder.set.errors.hostname";
    }
    shape.cloudInit.networks.slice(0, nicCount).forEach((net, i) => {
      if (net.ipv4 === "static") {
        found[`ci.networks.${i}.ipv4Address`] = "vmBuilder.set.errors.staticIp";
      }
      if (net.ipv6 === "static") {
        found[`ci.networks.${i}.ipv6Address`] = "vmBuilder.set.errors.staticIp";
      }
    });
  }
  return found;
}

/** 칸 이름 → 패널·칸 요소 id */
function placeOf(field: string, idPrefix: string): { at: VmPanelId; id?: string } {
  if (field === "cpus" || field === "memory" || field.startsWith("numa.")) {
    return { at: "compute", id: field.startsWith("numa.") ? undefined : `${idPrefix}-${field}` };
  }
  const disk = /^disk(\d+)$/.exec(field);
  if (disk) {
    return { at: "disks", id: `${idPrefix}-disk-${disk[1]}` };
  }
  const nic = /^(nic|ips)(\d+)$/.exec(field);
  if (nic) {
    return { at: "nics", id: `${idPrefix}-${nic[1]}-${nic[2]}` };
  }
  const ci = /^ci\.(\w+)$/.exec(field)?.[1];
  const ids: Record<string, string> = {
    hostname: "ci-hostname",
    user: "ci-user",
    password: "ci-password",
    sshKeys: "ci-keys",
    dns: "ci-dns",
    search: "ci-search",
    userData: "ci-user-data",
    vendorData: "ci-vendor-data",
  };
  return { at: "cloudInit", id: ci ? ids[ci] : undefined };
}

/** 칸 오류를 패널 문제로(작성기가 그 패널의 창을 열고 그 칸에 초점) */
export function vmShapeProblems(
  shape: VmShape,
  base: VmBase,
  opts: VmPanelOptions,
  ctx: { networks: readonly Network[] | undefined; many?: boolean },
): Problem[] {
  const errors = vmShapeErrors(shape, base, opts, ctx.networks, ctx.many);
  return Object.entries(errors).map(([field, key]) => {
    const place = placeOf(field, opts.idPrefix);
    return {
      at: place.at,
      key,
      values: field === "ci.sshKeys" ? validateKeys(shape.cloudInit.sshKeys)?.values : undefined,
      level: "error",
      source: "browser",
      field: place.id,
    };
  });
}

/** 요청에 넣을 덮어쓰기: 바꾼 칸만(템플릿 배포의 `DeployOverrides` 조각과 같은 꼴) */
export interface VmShapeRequest {
  vcpus?: number;
  memoryMib?: number;
  /** NIC마다 바꿀 네트워크(빈 글은 그대로) */
  nics: string[];
  /** NIC마다 SDN 주소(모두 비면 없음) */
  ips?: string[][];
  /** 디스크마다 새 크기(바이트 — null은 그대로) */
  disks: (number | null)[];
  cloudInit?: CloudInit;
  cpu: { cpu_model?: string; cpu_flags?: string[] };
  numa: NumaOverride;
}

/** 덮어쓰기(검사를 지난 값 — `vmShapeErrors`가 빈 뒤에 부른다) */
export function vmShapeRequest(
  shape: VmShape,
  base: VmBase,
  networks: readonly Network[] | undefined,
): VmShapeRequest {
  const sdn = shapeSdn(shape, base, networks);
  const nicCount = base.nics.length;
  return {
    ...(shape.cpus !== "" && { vcpus: Number(shape.cpus) }),
    ...(shape.memory !== "" && { memoryMib: Number(shape.memory) }),
    nics: [...shape.nics],
    ips: ipsOverride(
      shape.ips.map((text, i) => (sdn[i] ? text : "")),
      {},
      "ips",
    ),
    disks: base.disks.map((_, i) => diskBytes(shape.sizes[i] ?? "") ?? null),
    cloudInit: toCloudInit(shape.cloudInit, nicCount, sdn),
    cpu: base.spec ? cpuOverride(shape.cpu, cpuOf(base.spec)) : {},
    numa: base.spec ? numaOverride(shape.numa, numaFrom(base.spec)) : {},
  };
}

// ---- 패널 ----

export interface VmPanelConfig<V, W> {
  t: TFunction;
  opts: VmPanelOptions;
  get(v: V): VmShape;
  put(v: V, shape: VmShape): V;
  base(ctx: CreateCtx<W>): VmBase;
  networks(ctx: CreateCtx<W>): readonly Network[];
  /** 패널마다 캔버스 자리 */
  at: Record<VmPanelId, GridAt>;
  /** 디스크 줄 아래 한 줄(연결 복제가 되는지 등) */
  diskNote?(v: V, i: number, ctx: CreateCtx<W>): string | undefined;
  /** 첫 부팅 칸의 VM 이름(호스트 이름 보기 글) */
  vmName?(v: V): string;
  /** 첫 부팅 창 위 한 줄(템플릿 배포: 넣은 칸만 덮음) */
  cloudInitNote?: string;
}

/** 작은 폼: 창 안에서 값을 들고 있다가 Enter·"적용"으로 넣는다(Esc로 닫으면 버림) */
function Draft({
  shape,
  onApply,
  children,
}: {
  shape: VmShape;
  onApply(next: VmShape): void;
  children(d: VmShape, set: (patch: Partial<VmShape>) => void): ReactNode;
}) {
  const [d, setD] = useState(shape);
  return (
    <PickerForm onApply={() => onApply(d)}>
      {children(d, (patch) => setD((x) => ({ ...x, ...patch })))}
    </PickerForm>
  );
}

/** 창 안 칸 오류: 만들기를 누르기 전에는 손댄 칸(바탕과 다른 값)의 것만 */
function shownErrors(
  d: VmShape,
  base: VmBase,
  opts: VmPanelOptions,
  networks: readonly Network[],
  tried: boolean | undefined,
) {
  const errors = vmShapeErrors(d, base, opts, networks);
  if (!tried) {
    for (const field of Object.keys(errors)) {
      if (/^nic\d+$/.test(field)) {
        delete errors[field];
      }
    }
  }
  return errors;
}

function sizeOf(t: TFunction, cores: number, mib: number) {
  return t("vmBuilder.set.compute", { cores, memory: formatMib(mib) });
}

function ComputePicker<V, W>({ p, cfg }: { p: PickerProps<V, W>; cfg: VmPanelConfig<V, W> }) {
  const { t } = useTranslation();
  const shape = cfg.get(p.v);
  const base = cfg.base(p.ctx);
  const id = cfg.opts.idPrefix;
  const apply = (next: VmShape) => p.choose(cfg.put(p.v, next));
  const resolved = {
    cores: shape.cpus === "" ? base.vcpus : Number(shape.cpus),
    memory: shape.memory === "" ? base.memoryMib : Number(shape.memory),
  };
  return (
    <div className="flex flex-col gap-3">
      <ChoiceList
        label={t("vmBuilder.pick.sizes")}
        choices={[
          {
            id: "base",
            label: t("vmBuilder.set.keepCompute"),
            detail: sizeOf(t, base.vcpus, base.memoryMib),
            current: shape.cpus === "" && shape.memory === "",
            onChoose: () => apply({ ...shape, cpus: "", memory: "" }),
          },
          ...(Object.keys(SIZES) as Size[]).map((size) => ({
            id: size,
            label: t(`vmBuilder.part.size.${size}`),
            detail: sizeOf(t, SIZES[size].cores, SIZES[size].memory),
            current:
              shape.cpus !== "" &&
              resolved.cores === SIZES[size].cores &&
              resolved.memory === SIZES[size].memory,
            onChoose: () =>
              apply({
                ...shape,
                cpus: String(SIZES[size].cores),
                memory: String(SIZES[size].memory),
              }),
          })),
        ]}
      />
      <Draft shape={shape} onApply={apply}>
        {(d, set) => {
          const errors = shownErrors(d, base, cfg.opts, cfg.networks(p.ctx), p.tried);
          return (
            <>
              <div className="grid gap-3 sm:grid-cols-2">
                <Field
                  id={`${id}-cpus`}
                  label={t("vms.vcpus")}
                  error={errors.cpus}
                  help={t("vmBuilder.set.keepHint", { value: base.vcpus })}
                >
                  {(a11y) => (
                    <Input
                      id={`${id}-cpus`}
                      inputMode="numeric"
                      placeholder={String(base.vcpus)}
                      value={d.cpus}
                      onChange={(e) => set({ cpus: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
                <Field
                  id={`${id}-memory`}
                  label={t("vmBuilder.set.memoryMib")}
                  error={errors.memory}
                  help={t("vmBuilder.set.memoryHint", { value: base.memoryMib })}
                >
                  {(a11y) => (
                    <Input
                      id={`${id}-memory`}
                      inputMode="numeric"
                      placeholder={String(base.memoryMib)}
                      value={d.memory}
                      onChange={(e) => set({ memory: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
              </div>
              {base.spec && (
                <>
                  <CpuChoice
                    id={`${id}-cpu`}
                    arch={archOf(base.spec.machine)}
                    value={d.cpu ?? cpuOf(base.spec)}
                    onChange={(cpu) => set({ cpu })}
                    collapsed
                  />
                  <NumaChoice
                    id={`${id}-numa`}
                    sockets={d.cpus !== "" ? 1 : (base.spec.cpu.sockets ?? 1)}
                    value={d.numa ?? numaFrom(base.spec)}
                    onChange={(numa) => set({ numa })}
                    errors={overrideErrors(
                      d.numa ?? numaFrom(base.spec),
                      base.spec,
                      d.cpus,
                      d.memory,
                    )}
                    hotplug={memoryHotplug({
                      memory_mib: d.memory !== "" ? Number(d.memory) : base.spec.memory_mib,
                      max_memory_mib: base.spec.max_memory_mib,
                    })}
                  />
                </>
              )}
            </>
          );
        }}
      </Draft>
    </div>
  );
}

function DisksPicker<V, W>({ p, cfg }: { p: PickerProps<V, W>; cfg: VmPanelConfig<V, W> }) {
  const { t } = useTranslation();
  const shape = cfg.get(p.v);
  const base = cfg.base(p.ctx);
  const id = cfg.opts.idPrefix;
  const grow = cfg.opts.disks === "grow";
  return (
    <Draft shape={shape} onApply={(next) => p.choose(cfg.put(p.v, next))}>
      {(d, set) => {
        const errors = shownErrors(d, base, cfg.opts, cfg.networks(p.ctx), p.tried);
        return base.disks.map((disk, i) => {
          const note = cfg.diskNote?.(p.v, i, p.ctx);
          return (
            <div key={i} className="flex flex-col gap-1.5">
              {grow && (
                <p className="text-sm">
                  {t("vmBuilder.set.diskLine", {
                    n: i,
                    volume: disk.label,
                    size: disk.bytes === null ? "—" : formatBytes(disk.bytes),
                  })}
                  {note && <span className="block text-xs text-muted-foreground">{note}</span>}
                </p>
              )}
              <Field
                id={`${id}-disk-${i}`}
                label={
                  grow ? t("vmBuilder.set.diskSize", { n: i }) : t("vmBuilder.set.diskSizeAtLeast")
                }
                error={errors[`disk${i}`]}
                help={t(grow ? "vmBuilder.set.diskGrowHint" : "vmBuilder.set.diskAtLeastHint")}
                info={grow ? "templates.diskSize" : "images.diskSize"}
              >
                {(a11y) => (
                  <Input
                    id={`${id}-disk-${i}`}
                    inputMode="decimal"
                    placeholder={disk.bytes === null ? "" : String(disk.bytes / 1024 ** 3)}
                    value={d.sizes[i] ?? ""}
                    onChange={(e) =>
                      set({
                        sizes: base.disks.map((_, j) =>
                          j === i ? e.target.value : (d.sizes[j] ?? ""),
                        ),
                      })
                    }
                    {...a11y}
                  />
                )}
              </Field>
            </div>
          );
        });
      }}
    </Draft>
  );
}

function NicsPicker<V, W>({ p, cfg }: { p: PickerProps<V, W>; cfg: VmPanelConfig<V, W> }) {
  const { t } = useTranslation();
  const shape = cfg.get(p.v);
  const base = cfg.base(p.ctx);
  const networks = cfg.networks(p.ctx);
  const id = cfg.opts.idPrefix;
  const keep = cfg.opts.nics === "keep";
  return (
    <Draft shape={shape} onApply={(next) => p.choose(cfg.put(p.v, next))}>
      {(d, set) => {
        const errors = shownErrors(d, base, cfg.opts, networks, p.tried);
        const sdn = shapeSdn(d, base, networks);
        const at = (list: string[], i: number, value: string) =>
          base.nics.map((_, j) => (j === i ? value : (list[j] ?? "")));
        return base.nics.map((nic, i) => (
          <div key={i} className="grid gap-3 sm:grid-cols-2">
            <Field
              id={`${id}-nic-${i}`}
              label={t("vmBuilder.set.nicNetwork", { n: i })}
              error={errors[`nic${i}`]}
              help={t(keep ? "vmBuilder.set.nicHint" : "vmBuilder.set.nicRequiredHint")}
            >
              {(a11y) => (
                <NativeSelect
                  {...a11y}
                  id={`${id}-nic-${i}`}
                  className="w-full"
                  value={d.nics[i] ?? ""}
                  onChange={(e) =>
                    // 다른 네트워크로 바꾸면 그 NIC의 주소는 비운다(다른 서브넷에 가지 않게).
                    set({ nics: at(d.nics, i, e.target.value), ips: at(d.ips, i, "") })
                  }
                >
                  <NativeSelectOption value="">
                    {keep ? t("vmBuilder.set.keepNetwork", { network: nic.network }) : "—"}
                  </NativeSelectOption>
                  {networks
                    .filter((n) => !keep || n.name !== nic.network)
                    .map((n) => (
                      <NativeSelectOption key={n.id} value={n.name}>
                        {n.name}
                      </NativeSelectOption>
                    ))}
                </NativeSelect>
              )}
            </Field>
            {sdn[i] && (
              <Field
                id={`${id}-ips-${i}`}
                label={t("vmBuilder.set.nicIps", { n: i + 1 })}
                error={errors[`ips${i}`]}
                help={t("vmForm.nicIpsHint")}
              >
                {(a11y) => (
                  <Input
                    id={`${id}-ips-${i}`}
                    placeholder={t("vmForm.nicIpsAuto")}
                    value={d.ips[i] ?? ""}
                    onChange={(e) => set({ ips: at(d.ips, i, e.target.value) })}
                    {...a11y}
                  />
                )}
              </Field>
            )}
          </div>
        ));
      }}
    </Draft>
  );
}

const TEXTAREA =
  "min-h-16 w-full rounded-lg border border-input bg-transparent px-2.5 py-1.5 font-mono text-xs outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 aria-invalid:border-destructive";

function CloudInitPicker<V, W>({ p, cfg }: { p: PickerProps<V, W>; cfg: VmPanelConfig<V, W> }) {
  const { t } = useTranslation();
  const shape = cfg.get(p.v);
  const base = cfg.base(p.ctx);
  const networks = cfg.networks(p.ctx);
  const id = cfg.opts.idPrefix;
  return (
    <Draft shape={shape} onApply={(next) => p.choose(cfg.put(p.v, next))}>
      {(d, set) => {
        const errors = shownErrors(d, base, cfg.opts, networks, p.tried);
        const ci = d.cloudInit;
        const change = (patch: Partial<CloudInitValues>) => set({ cloudInit: { ...ci, ...patch } });
        if (cfg.opts.cloudInit === "full") {
          const nets = shapeNetworks(d, base);
          return (
            <>
              {cfg.cloudInitNote && (
                <p className="text-sm text-muted-foreground">{cfg.cloudInitNote}</p>
              )}
              <CloudInitSection
                values={{
                  name: cfg.vmName?.(p.v) ?? "",
                  nics: base.nics.map((n, i) => ({
                    network: nets[i] ?? n.network,
                    model: n.model,
                    mac: "",
                    securityGroups: [],
                    ips: "",
                  })),
                  cloudInit: ci,
                }}
                errors={errors}
                onChange={(patch) => set({ cloudInit: patch.cloudInit })}
                running={false}
                sdn={shapeSdn(d, base, networks)}
              />
            </>
          );
        }
        return (
          <>
            <Field
              id={`${id}-user`}
              label={t("vmForm.ciUser")}
              error={errors["ci.user"]}
              help={t("vmForm.ciUserHint")}
            >
              {(a11y) => (
                <Input
                  id={`${id}-user`}
                  value={ci.user}
                  onChange={(e) => change({ user: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id={`${id}-password`}
              label={t("vmForm.ciPassword")}
              error={errors["ci.password"]}
              help={t("vmForm.ciPasswordHint")}
            >
              {(a11y) => (
                <Input
                  id={`${id}-password`}
                  type="password"
                  autoComplete="new-password"
                  value={ci.password}
                  onChange={(e) => change({ password: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <Field
              id={`${id}-keys`}
              label={t("vmForm.ciKeys")}
              error={errors["ci.sshKeys"]}
              errorValues={validateKeys(ci.sshKeys)?.values}
              help={t("vmForm.ciKeysHint")}
            >
              {(a11y) => (
                <textarea
                  id={`${id}-keys`}
                  className={TEXTAREA}
                  value={ci.sshKeys}
                  onChange={(e) => change({ sshKeys: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          </>
        );
      }}
    </Draft>
  );
}

/** 첫 부팅 요약: 꺼짐, 또는 사용자·키 수·비밀번호 */
function cloudInitText(t: TFunction, ci: CloudInitValues, basic: boolean): string {
  if (!ci.enabled) {
    return t("vmBuilder.set.ciOff");
  }
  const parts = [
    ci.user.trim() && t("vmBuilder.set.ciUser", { user: ci.user.trim() }),
    keyLines(ci.sshKeys).length > 0 &&
      t("vmBuilder.set.ciKeys", { count: keyLines(ci.sshKeys).length }),
    ci.password !== "" && t("vmBuilder.set.ciPassword"),
    ci.hostname.trim() && ci.hostname.trim(),
  ].filter(Boolean);
  return parts.length > 0
    ? parts.join(" · ")
    : t(basic ? "vmBuilder.set.ciDefault" : "vmBuilder.set.ciOn");
}

/**
 * VM 패널 묶음: 계산·디스크·NIC·첫 부팅 패널(`ComposerSpec.panels`에 펼쳐 넣는다). 바탕에 디스크·NIC가 없으면 그 패널은 숨는다.
 * 요약은 바꾼 값(바꾸지 않았으면 바탕 값과 "그대로").
 */
export function vmPanels<V, W>(cfg: VmPanelConfig<V, W>): PanelSpec<V, W>[] {
  const { t } = cfg;
  const basic = cfg.opts.cloudInit === "basic";
  return [
    {
      id: VM_PANEL.compute,
      title: t("vmBuilder.slot.compute"),
      at: cfg.at.compute,
      wide: true,
      summary: (v, ctx) => {
        const s = cfg.get(v);
        const base = cfg.base(ctx);
        const text = sizeOf(
          t,
          s.cpus === "" ? base.vcpus : Number(s.cpus),
          s.memory === "" ? base.memoryMib : Number(s.memory),
        );
        const model =
          s.cpu && base.spec ? cpuOverride(s.cpu, cpuOf(base.spec)).cpu_model : undefined;
        return [text, model].filter(Boolean).join(" · ");
      },
      filled: () => true,
      picker: (p) => <ComputePicker p={p} cfg={cfg} />,
    },
    {
      id: VM_PANEL.disks,
      title: t("vmBuilder.set.disks"),
      at: cfg.at.disks,
      wide: true,
      visible: (_, ctx) => cfg.base(ctx).disks.length > 0,
      summary: (v, ctx) => {
        const s = cfg.get(v);
        return cfg
          .base(ctx)
          .disks.map((disk, i) => {
            const to = diskBytes(s.sizes[i] ?? "");
            const from = disk.bytes === null ? "—" : formatBytes(disk.bytes);
            return to ? t("vmBuilder.set.diskTo", { from, to: formatBytes(to) }) : from;
          })
          .join(", ");
      },
      filled: () => true,
      picker: (p) => <DisksPicker p={p} cfg={cfg} />,
    },
    {
      id: VM_PANEL.nics,
      title: t("vmBuilder.slot.nics"),
      at: cfg.at.nics,
      wide: true,
      required: cfg.opts.nics === "required",
      visible: (_, ctx) => cfg.base(ctx).nics.length > 0,
      summary: (v, ctx) => {
        const names = shapeNetworks(cfg.get(v), cfg.base(ctx));
        return names.every((n) => n !== "") ? names.join(", ") : "";
      },
      picker: (p) => <NicsPicker p={p} cfg={cfg} />,
    },
    {
      id: VM_PANEL.cloudInit,
      title: t("vmBuilder.slot.cloudInit"),
      at: cfg.at.cloudInit,
      wide: true,
      summary: (v) => cloudInitText(t, cfg.get(v).cloudInit, basic),
      filled: () => true,
      picker: (p) => <CloudInitPicker p={p} cfg={cfg} />,
    },
  ];
}
