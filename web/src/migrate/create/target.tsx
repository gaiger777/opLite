// 대상 맞추기(새 이전 작성기 — CX-10, 옛 `ImportRun` 실행 폼 대신): OVA·ESXi 가져오기를 만든 뒤 같은 자리에서 [VM 이름] · [풀]
// (가져오기 노드에서 여유 가장 큰 풀 자동) · VM 패널 묶음(계산 — CPU 모델·NUMA 함께, NIC — 원본 NIC마다 네트워크·SDN 주소) ·
// [펌웨어·장치] · [MAC]. 처음 값은 서버의 제안이고 보내는 본문은 옛 실행 폼의 `toRun` 그대로다(`POST /vm-imports/{key}/run`).
// 원본 NIC가 같은 원본 네트워크에 있으면 한 NIC의 네트워크를 바꿀 때 같은 원본 네트워크의 NIC도 함께 바꾼다(요청은 원본 네트워크
// → 네트워크 표다).
import type { TFunction } from "i18next";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";

import { ApiError, api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { ImportRun, Network, Node, StoragePool, VmImport, VmSpec } from "@/api/types";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceList, PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import { roomiestPool } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import { codeMessage } from "@/i18n/errors";
import { type RunForm, sourceNetworks, toRun, validateRun } from "@/imports/imports";
import { FIELDS } from "@/migrate/create/common";
import { USER_NETWORK } from "@/migrate/create/disk";
import { emptyNuma } from "@/numa/numa";
import { trackTask } from "@/tasks/tasks";
import {
  emptyShape,
  shapeNetworks,
  shapeSdn,
  type VmBase,
  type VmPanelOptions,
  vmPanels,
  type VmShape,
} from "@/vmBuilder/panelSet";
import { MIN_MEMORY_MIB } from "@/vms/form";

type Schemas = components["schemas"];

export interface TargetValues {
  name: string;
  /** 빈 글이면 자동(가져오기 노드에서 여유 가장 큰 풀) */
  pool: string;
  vm: VmShape;
  firmware: Schemas["Firmware"];
  diskBus: Schemas["DiskBus"];
  nicModel: Schemas["NicModel"];
  keepMacs: boolean;
}

export interface TargetWorld {
  imp: VmImport;
  /** 가져오기 노드에서 쓸 수 있는 풀 */
  pools: readonly StoragePool[];
  nodes: readonly Node[];
  networks: readonly Network[];
  vms: readonly string[];
  volumes: readonly string[];
  /** 가져오기 노드의 아키텍처(모르면 서버가 고른다) */
  arch?: Schemas["Arch"];
  /** 클러스터 기준 CPU 모델이 있다(있으면 `cluster`를 미리 고른다 — 옛 실행 폼 그대로) */
  clusterCpu: boolean;
}

type Ctx = CreateCtx<TargetWorld>;
type P = PickerProps<TargetValues, TargetWorld>;

export const TARGET_VM: VmPanelOptions = {
  disks: "atLeast",
  nics: "required",
  cloudInit: "basic",
  idPrefix: "import",
};

/** 제안의 꼴(계산·NIC 패널의 바탕): CPU 모델·NUMA 칸은 바탕 VmSpec이 있을 때만이라 제안으로 짠다 */
export function targetBase(w: TargetWorld): VmBase {
  const p = w.imp.status.proposal;
  const sockets = p?.sockets ?? 1;
  const cores = p?.cores ?? 1;
  const memory = p?.memory_mib ?? MIN_MEMORY_MIB;
  const machine = w.arch === "aarch64" ? "virt" : "q35";
  return {
    vcpus: sockets * cores,
    memoryMib: memory,
    spec: {
      machine,
      cpu: { sockets, cores, ...(w.clusterCpu && { model: "cluster" }) },
      memory_mib: memory,
    } as VmSpec,
    disks: [],
    nics: (w.imp.status.source_vm?.nics ?? []).map(() => ({
      network: "",
      model: p?.nic_model ?? "virtio",
    })),
  };
}

export function initialTarget(w: TargetWorld): TargetValues {
  const p = w.imp.status.proposal;
  const nics = w.imp.status.source_vm?.nics ?? [];
  const base = targetBase(w);
  return {
    name: w.imp.name,
    pool: "",
    vm: { ...emptyShape(base), nics: nics.map((n) => p?.networks[n.network] ?? "") },
    firmware: p?.firmware ?? "bios",
    diskBus: p?.disk_bus ?? "virtio-blk",
    nicModel: p?.nic_model ?? "virtio",
    keepMacs: true,
  };
}

const poolOf = (v: TargetValues, w: TargetWorld) =>
  v.pool || (roomiestPool(w.pools, w.nodes, { node: w.imp.spec.node })?.value.name ?? "");

/** 옛 실행 폼의 값(검사·요청은 그 함수 그대로) */
export function runFormOf(v: TargetValues, w: TargetWorld): RunForm {
  const p = w.imp.status.proposal;
  const base = targetBase(w);
  const nics = w.imp.status.source_vm?.nics ?? [];
  const nets = shapeNetworks(v.vm, base);
  const cpu = v.vm.cpu ?? { model: base.spec!.cpu.model ?? "host", flags: [] };
  return {
    name: v.name,
    pool: poolOf(v, w),
    // vCPU를 바꾸면 소켓 하나(VM 패널 묶음과 같은 셈)
    sockets: v.vm.cpus !== "" ? "1" : String(p?.sockets ?? 1),
    cores: v.vm.cpus !== "" ? v.vm.cpus : String(p?.cores ?? 1),
    memory: v.vm.memory !== "" ? v.vm.memory : String(p?.memory_mib ?? MIN_MEMORY_MIB),
    firmware: v.firmware,
    diskBus: v.diskBus,
    nicModel: v.nicModel,
    networks: Object.fromEntries(
      sourceNetworks(w.imp).map((n) => [n, nets[nics.findIndex((x) => x.network === n)] ?? ""]),
    ),
    keepMacs: v.keepMacs,
    cpuModel: cpu.model,
    cpuFlags: cpu.flags,
    numa: v.vm.numa ?? emptyNuma(),
    ips: v.vm.ips,
  };
}

const networkNames = (w: TargetWorld) => ["user", ...w.networks.map((n) => n.name)];

export function targetRequest(v: TargetValues, w: TargetWorld): ImportRun {
  return toRun(runFormOf(v, w), shapeSdn(v.vm, targetBase(w), w.networks));
}

export function targetProblems(v: TargetValues, w: TargetWorld): Problem[] {
  const nics = w.imp.status.source_vm?.nics ?? [];
  const errors = validateRun(
    runFormOf(v, w),
    w.imp,
    { vms: w.vms, volumes: w.volumes },
    networkNames(w),
  );
  return Object.entries(errors).map(([field, key]): Problem => {
    const source = /^networks\.(.+)$/.exec(field)?.[1];
    const ip = /^ips(\d+)$/.exec(field)?.[1];
    const [at, id] =
      field === "name"
        ? ["name", "import-name"]
        : field === "pool"
          ? ["pool", undefined]
          : source !== undefined
            ? ["nics", `import-nic-${nics.findIndex((n) => n.network === source)}`]
            : ip !== undefined
              ? ["nics", `import-ips-${ip}`]
              : ["compute", field === "memory" ? "import-memory" : "import-cpus"];
    return { at, key, level: "error", source: "browser", field: id };
  });
}

/** NIC 패널의 값: 바꾼 NIC와 같은 원본 네트워크의 NIC도 함께(요청은 원본 네트워크마다 하나) */
function putNics(v: TargetValues, next: VmShape, imp: VmImport): TargetValues {
  const nics = imp.status.source_vm?.nics ?? [];
  const nets = [...next.nics];
  const ips = [...next.ips];
  next.nics.forEach((value, i) => {
    if (value !== v.vm.nics[i]) {
      nics.forEach((n, j) => {
        if (j !== i && n.network === nics[i]?.network) {
          nets[j] = value;
          ips[j] = "";
        }
      });
    }
  });
  return { ...v, vm: { ...next, nics: nets, ips } };
}

function Draft({
  p,
  children,
}: {
  p: P;
  children(d: TargetValues, set: (patch: Partial<TargetValues>) => void): ReactNode;
}) {
  const [d, setD] = useState(p.v);
  return (
    <PickerForm onApply={() => p.choose(d)}>
      {children(d, (patch) => setD((x) => ({ ...x, ...patch })))}
    </PickerForm>
  );
}

function NamePicker(p: P) {
  const { t } = useTranslation();
  return (
    <Draft p={p}>
      {(d, set) => {
        const error = targetProblems(d, p.ctx.world).find((x) => x.at === "name");
        return (
          <Field
            id="import-name"
            label={t("imports.vmName")}
            error={error?.key}
            help={t("help.imports.vmName")}
          >
            {(a11y) => (
              <Input
                id="import-name"
                autoComplete="off"
                value={d.name}
                onChange={(e) => set({ name: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        );
      }}
    </Draft>
  );
}

function PoolPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const node = ctx.world.nodes.find((n) => n.id === ctx.world.imp.spec.node)?.name ?? "—";
  const auto = roomiestPool(ctx.world.pools, ctx.world.nodes, { node: ctx.world.imp.spec.node });
  return (
    <div className="flex flex-col gap-2">
      <ChoiceList
        label={t("imports.pool")}
        empty={t("migrateCreate.target.noPools", { node })}
        choices={ctx.world.pools.map((pool) => ({
          id: pool.name,
          label: pool.name,
          detail:
            pool.name === auto?.value.name ? t(`composer.why.${auto.why}`) : pool.spec.backend.kind,
          current: poolOf(v, ctx.world) === pool.name,
          onChoose: () => choose({ ...v, pool: pool.name === auto?.value.name ? "" : pool.name }),
        }))}
      />
      <p className="text-xs text-muted-foreground">{t("imports.poolHint", { node })}</p>
    </div>
  );
}

function DevicesPicker(p: P) {
  const { t } = useTranslation();
  const select = <K extends "firmware" | "diskBus" | "nicModel">(
    d: TargetValues,
    set: (patch: Partial<TargetValues>) => void,
    key: K,
    id: string,
    label: string,
    options: readonly TargetValues[K][],
    help: string,
  ) => (
    <Field id={id} label={label} help={help}>
      {(a11y) => (
        <NativeSelect
          id={id}
          className="w-full"
          value={d[key]}
          onChange={(e) => set({ [key]: e.target.value } as Partial<TargetValues>)}
          {...a11y}
        >
          {options.map((o) => (
            <NativeSelectOption key={o} value={o}>
              {o}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      )}
    </Field>
  );
  return (
    <Draft p={p}>
      {(d, set) => (
        <div className={FIELDS}>
          {select(
            d,
            set,
            "firmware",
            "import-firmware",
            t("vms.firmware"),
            ["uefi", "bios"],
            t("help.imports.firmware"),
          )}
          {select(
            d,
            set,
            "diskBus",
            "import-disk-bus",
            t("imports.diskBus"),
            ["virtio-blk", "sata"],
            t("help.imports.diskBus"),
          )}
          {select(
            d,
            set,
            "nicModel",
            "import-nic-model",
            t("imports.nicModel"),
            ["virtio", "e1000e"],
            t("help.imports.nicModel"),
          )}
        </div>
      )}
    </Draft>
  );
}

function MacPicker({ v, choose }: P) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2">
      <ChoiceList
        label={t("imports.keepMacs")}
        choices={[true, false].map((keepMacs) => ({
          id: String(keepMacs),
          label: t(keepMacs ? "imports.keepMacs" : "migrateCreate.target.newMacs"),
          current: v.keepMacs === keepMacs,
          onChoose: () => choose({ ...v, keepMacs }),
        }))}
      />
      <p className="text-xs text-muted-foreground">{t("imports.keepMacsHint")}</p>
    </div>
  );
}

/** 실행 오류를 가져오기에 맞는 문장으로(옛 실행 폼과 같은 문구) */
function runError(t: TFunction, err: unknown): unknown {
  if (!(err instanceof ApiError)) {
    return err;
  }
  const own: Record<string, string> = {
    pool_not_on_node: "imports.errors.poolNotOnNode",
    pool_unavailable: "imports.errors.poolUnavailable",
  };
  return new Error(
    own[err.code]
      ? t(own[err.code]!)
      : err.code === "name_taken"
        ? t("imports.errors.nameTaken", { message: err.message })
        : codeMessage(t, err.code, err.message, "imports.codes"),
  );
}

export function targetSpec(
  t: TFunction,
  imp: VmImport,
  onDone: () => void = () => {},
): ComposerSpec<TargetValues, ImportRun, TargetWorld> {
  return {
    id: "migration-target",
    opens: true,
    title: () => t("migrateCreate.target.title", { name: imp.name }),
    initial: (ctx: Ctx) => initialTarget(ctx.world),
    cols: 2,
    panels: [
      {
        id: "name",
        title: t("imports.vmName"),
        required: true,
        at: { col: 1, row: 1 },
        summary: (v) => v.name,
        picker: (p) => <NamePicker {...p} />,
      },
      {
        id: "pool",
        title: t("imports.pool"),
        required: true,
        at: { col: 2, row: 1 },
        summary: (v, ctx) => poolOf(v, ctx.world),
        auto: (v, ctx) => {
          const auto = roomiestPool(ctx.world.pools, ctx.world.nodes, {
            node: ctx.world.imp.spec.node,
          });
          return v.pool === "" && auto ? t(`composer.why.${auto.why}`) : null;
        },
        picker: (p) => <PoolPicker {...p} />,
      },
      ...vmPanels<TargetValues, TargetWorld>({
        t,
        opts: TARGET_VM,
        get: (v) => v.vm,
        put: (v, vm) => putNics(v, vm, imp),
        base: (ctx) => targetBase(ctx.world),
        networks: (ctx) => [USER_NETWORK, ...ctx.world.networks],
        at: {
          compute: { col: 1, row: 2 },
          nics: { col: 2, row: 2 },
          disks: { col: 1, row: 4 },
          cloudInit: { col: 2, row: 4 },
        },
      }).flatMap((panel) =>
        // 디스크는 원본 그대로(풀만 고름), 첫 부팅 설정은 가져오기에 없다
        panel.id === "disks" || panel.id === "cloudInit" ? [] : [panel],
      ),
      {
        id: "devices",
        title: t("migrateCreate.target.devices"),
        wide: true,
        at: { col: 1, row: 3 },
        summary: (v) => `${v.firmware.toUpperCase()} · ${v.diskBus} · ${v.nicModel}`,
        filled: () => true,
        picker: (p) => <DevicesPicker {...p} />,
      },
      {
        id: "macs",
        title: t("migrateCreate.target.macs"),
        at: { col: 2, row: 3 },
        summary: (v) => t(v.keepMacs ? "imports.keepMacs" : "migrateCreate.target.newMacs"),
        filled: () => true,
        picker: (p) => <MacPicker {...p} />,
      },
    ],
    problems: (v, ctx) => targetProblems(v, ctx.world),
    request: (v, ctx) => targetRequest(v, ctx.world),
    submit: async (body) => {
      try {
        const task = await call(
          api.POST("/vm-imports/{key}/run", { params: { path: { key: imp.id } }, body }),
        );
        trackTask(task, t("tasks.op.vm-import", { target: body.name ?? imp.name }));
      } catch (err) {
        throw runError(t, err);
      }
      onDone();
      return { name: imp.name, href: `/imports/${encodeURIComponent(imp.name)}` };
    },
    sentence: (v, ctx) =>
      t("migrateCreate.target.sentence", {
        name: v.name || "…",
        pool: poolOf(v, ctx.world) || "…",
        networks: shapeNetworks(v.vm, targetBase(ctx.world)).filter(Boolean).join(", ") || "—",
      }),
  };
}
