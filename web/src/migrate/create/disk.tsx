// 디스크 이미지 원본(새 이전 작성기 — CX-10): [원본] · [디스크](올리기 + 붙지 않은 볼륨) · [이름] · VM 패널 묶음(계산·NIC —
// `vmBuilder/panelSet`, 옛 디스크 흐름의 vCPU·메모리·네트워크 칸 대신) · [부팅](펌웨어·디스크 버스) · [만든 뒤](켜기). 만들기는
// 옛 확인 단계 그대로 그 볼륨을 첫 디스크로 붙인 VM을 만든다(`POST /vms?migrated_from=disk_image` — 본문 바이트 같음).
import type { TFunction } from "i18next";
import { Upload } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { Network, Node, Volume } from "@/api/types";
import type { Permissions } from "@/auth/permissions";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceList, PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import type { ComposerSpec, PickerProps } from "@/composer/types";
import { formatBytes, formatMib } from "@/lib/format";
import { FIELDS, type FlowHost, sourcePanel } from "@/migrate/create/common";
import { sourceOf } from "@/migrate/sources";
import { nameFromFile } from "@/storage/upload";
import {
  emptyShape,
  shapeNetworks,
  type VmBase,
  type VmPanelOptions,
  vmPanels,
  type VmShape,
  vmShapeProblems,
} from "@/vmBuilder/panelSet";
import { FROM_IMAGE_LABEL } from "@/images/library";
import { clusterHas } from "@/storage/san";
import {
  defaultMachine,
  emptyForm,
  toSpec,
  validate,
  type VmFormValues,
  volumeRequest,
} from "@/vms/form";

type Schemas = components["schemas"];

export interface DiskValues {
  volume: string;
  name: string;
  /** 이름을 제안한 볼륨(고른 볼륨이 바뀔 때만 이름을 다시 제안 — 고친 이름은 둔다) */
  namedFor: string;
  vm: VmShape;
  firmware: Schemas["Firmware"];
  bus: Schemas["DiskBus"];
  start: boolean;
  /** 이미지로도 남기기(계획 116): 올린 디스크는 이미지가 되고 VM은 그 복사본으로 만든다 */
  keepImage: boolean;
}

export interface DiskWorld {
  volumes: readonly Volume[];
  networks: readonly Network[];
  nodes: readonly Node[];
  vms: readonly string[];
}

type P = PickerProps<DiskValues, DiskWorld>;
export type DiskRequest = {
  name: string;
  spec: Schemas["VmSpec"];
  /** 이미지로도 남길 때 VM 디스크로 먼저 만드는 복사본(`POST /volumes` 본문) — VM 본문에는 넣지 않는다 */
  copy?: ReturnType<typeof volumeRequest>;
};

/** 이미지로도 남길 때 VM이 쓰는 복사본 볼륨 이름 */
export const copyName = (name: string) => `${name}-disk`;

/** `user` 네트워크(NAT — 브리지 없음): 고르기 목록의 맨 앞 */
export const USER_NETWORK = { id: "user", name: "user" } as Network;

/** 옛 디스크 흐름의 기본 꼴(2 vCPU · 2 GiB · `user` 네트워크 virtio NIC 하나) */
const BASE: VmBase = {
  vcpus: 2,
  memoryMib: 2048,
  disks: [],
  nics: [{ network: "", model: "virtio" }],
};
export const DISK_VM: VmPanelOptions = {
  disks: "atLeast",
  nics: "required",
  cloudInit: "basic",
  idPrefix: "disk-vm",
};

export function initialDisk(): DiskValues {
  return {
    volume: "",
    name: "",
    namedFor: "",
    vm: { ...emptyShape(BASE), nics: ["user"] },
    firmware: "bios",
    bus: "virtio-blk",
    start: true,
    keepImage: false,
  };
}

/** 붙지 않은 디스크 볼륨(ISO·다른 VM의 디스크는 뺀다) — 가져오는 중인 것도 보이되 고를 수 없다 */
export function diskVolumes(volumes: readonly Volume[]): Volume[] {
  return volumes
    .filter(
      (v) => (v.spec.content ?? "disk") === "disk" && !v.status.attached_to && !v.spec.replica_of,
    )
    .sort((a, b) => a.name.localeCompare(b.name));
}

function formOf(v: DiskValues, w: DiskWorld): VmFormValues {
  const base = emptyForm(defaultMachine([...w.nodes]));
  const network = shapeNetworks(v.vm, BASE)[0] ?? "user";
  return {
    ...base,
    name: v.name,
    cores: v.vm.cpus || String(BASE.vcpus),
    memory: v.vm.memory || String(BASE.memoryMib),
    firmware: v.firmware,
    disks: [
      {
        kind: "existing",
        volume: v.keepImage ? copyName(v.name) : v.volume,
        pool: "",
        sizeGib: "",
        bus: v.bus,
        bootOrder: "1",
      },
    ],
    nics: [{ ...base.nics[0]!, network, ips: v.vm.ips[0] ?? "" }],
    start: v.start,
  };
}

export function diskRequest(v: DiskValues, w: DiskWorld): DiskRequest {
  const form = formOf(v, w);
  const request: DiskRequest = {
    name: form.name,
    spec: toSpec(form, form.start ? "running" : "stopped"),
  };
  const chosen = w.volumes.find((x) => x.name === v.volume);
  if (v.keepImage && chosen) {
    request.copy = {
      name: copyName(v.name),
      labels: { [FROM_IMAGE_LABEL]: chosen.name },
      spec: {
        pool: chosen.spec.pool,
        size_bytes: chosen.spec.size_bytes,
        format: chosen.spec.format,
      },
      source: { volume: chosen.name },
    };
  }
  return request;
}

/** 이미지로도 남기기를 고를 수 있는지(모든 노드가 `image-library`를 앎) */
export const canKeepImage = (w: Pick<DiskWorld, "nodes">) => clusterHas(w.nodes, "image-library");

export function diskProblems(v: DiskValues, w: DiskWorld): Problem[] {
  const out: Problem[] = [];
  const chosen = w.volumes.find((x) => x.name === v.volume);
  if (!chosen || chosen.status.phase !== "ready") {
    out.push({
      at: "volume",
      key: "migrations.disk.errors.volume",
      level: "error",
      source: "browser",
    });
  }
  const name = validate(formOf(v, w), true).name;
  if (name || w.vms.includes(v.name)) {
    out.push({
      at: "name",
      key: name ?? "migrations.disk.errors.vmExists",
      level: "error",
      source: "browser",
      field: "disk-vm-name",
    });
  }
  if (v.keepImage && w.volumes.some((x) => x.name === copyName(v.name))) {
    out.push({
      at: "start",
      key: "migrateCreate.disk.errors.copyExists",
      level: "error",
      source: "browser",
    });
  }
  out.push(...vmShapeProblems(v.vm, BASE, DISK_VM, { networks: w.networks }));
  return out;
}

function VolumePicker({ v, ctx, choose, onUpload }: P & { onUpload(): void }) {
  const { t } = useTranslation();
  const disks = diskVolumes(ctx.world.volumes);
  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <Button type="button" variant="outline" size="sm" onClick={onUpload}>
          <Upload />
          {t("migrations.disk.uploadButton")}
        </Button>
        <span className="text-xs text-muted-foreground">{t("migrations.disk.formats")}</span>
      </div>
      <ChoiceList
        label={t("migrations.disk.volume")}
        empty={t("migrateCreate.disk.noVolumes")}
        choices={disks.map((x) => ({
          id: x.name,
          label: x.name,
          detail:
            x.status.phase === "ready"
              ? `${x.spec.pool} · ${formatBytes(x.spec.size_bytes)}`
              : undefined,
          reason: x.status.phase === "ready" ? undefined : t("migrateCreate.disk.importing"),
          current: v.volume === x.name,
          onChoose: () =>
            choose({
              ...v,
              volume: x.name,
              // 이름은 고른 볼륨이 바뀔 때만 다시 제안한다(고친 이름은 둔다)
              ...(v.name === "" || v.name === nameFromFile(v.namedFor)
                ? { name: nameFromFile(x.name), namedFor: x.name }
                : {}),
            }),
        }))}
      />
      <p className="text-xs text-muted-foreground">{t("migrations.disk.volumeHint")}</p>
    </div>
  );
}

function Draft({
  p,
  children,
}: {
  p: P;
  children(d: DiskValues, set: (patch: Partial<DiskValues>) => void): ReactNode;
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
        const error = diskProblems(d, p.ctx.world).find((x) => x.at === "name");
        return (
          <Field
            id="disk-vm-name"
            label={t("common.name")}
            error={(p.tried || d.name !== "") && error ? error.key : undefined}
            help={t("migrateCreate.disk.nameHint")}
          >
            {(a11y) => (
              <Input
                id="disk-vm-name"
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

function BootPicker(p: P) {
  const { t } = useTranslation();
  return (
    <Draft p={p}>
      {(d, set) => (
        <div className={FIELDS}>
          <Field
            id="disk-vm-firmware"
            label={t("migrations.disk.firmware")}
            help={t("migrations.disk.firmwareHint")}
          >
            {(a11y) => (
              <NativeSelect
                id="disk-vm-firmware"
                className="w-full"
                value={d.firmware}
                onChange={(e) => set({ firmware: e.target.value as DiskValues["firmware"] })}
                {...a11y}
              >
                <NativeSelectOption value="bios">BIOS</NativeSelectOption>
                <NativeSelectOption value="uefi">UEFI</NativeSelectOption>
              </NativeSelect>
            )}
          </Field>
          <Field
            id="disk-vm-bus"
            label={t("migrations.disk.bus")}
            help={t("migrations.disk.busHint")}
          >
            {(a11y) => (
              <NativeSelect
                id="disk-vm-bus"
                className="w-full"
                value={d.bus}
                onChange={(e) => set({ bus: e.target.value as DiskValues["bus"] })}
                {...a11y}
              >
                <NativeSelectOption value="virtio-blk">virtio-blk</NativeSelectOption>
                <NativeSelectOption value="sata">SATA</NativeSelectOption>
              </NativeSelect>
            )}
          </Field>
        </div>
      )}
    </Draft>
  );
}

function StartPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-3">
      <ChoiceList
        label={t("migrateCreate.disk.after")}
        choices={[true, false].map((start) => ({
          id: String(start),
          label: t(start ? "migrations.disk.start" : "migrateCreate.disk.stay"),
          current: v.start === start,
          onChoose: () => choose({ ...v, start }),
        }))}
      />
      {canKeepImage(ctx.world) && (
        <ChoiceList
          label={t("migrateCreate.disk.keepImage")}
          choices={[false, true].map((keepImage) => ({
            id: `keep-${keepImage}`,
            label: t(keepImage ? "migrateCreate.disk.keepYes" : "migrateCreate.disk.keepNo"),
            detail: keepImage
              ? t("migrateCreate.disk.keepHint", { name: copyName(v.name || "…") })
              : undefined,
            current: v.keepImage === keepImage,
            onChoose: () => choose({ ...v, keepImage }),
          }))}
        />
      )}
    </div>
  );
}

export function diskSpec(
  t: TFunction,
  host: FlowHost,
  perms: Pick<Permissions, "has" | "reads">,
  deps: {
    onUpload(): void;
    created(name: string): Promise<void>;
    /** 복사본 볼륨을 만들고 다 될 때까지 기다린다(이미지로도 남기기) */
    copyVolume(body: NonNullable<DiskRequest["copy"]>, signal: AbortSignal): Promise<void>;
  },
): ComposerSpec<DiskValues, DiskRequest, DiskWorld> {
  return {
    id: "migration-disk",
    opens: true,
    title: () => t("migrations.wizard.title"),
    initial: () => (host.kept as DiskValues | undefined) ?? initialDisk(),
    cols: 2,
    panels: [
      sourcePanel(t, sourceOf("disk")!, host, perms),
      {
        id: "volume",
        title: t("migrations.disk.volume"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
        summary: (v, ctx) => {
          const x = ctx.world.volumes.find((x) => x.name === v.volume);
          return x ? `${x.name} · ${x.spec.pool} · ${formatBytes(x.spec.size_bytes)}` : "";
        },
        picker: (p) => <VolumePicker {...p} onUpload={deps.onUpload} />,
      },
      {
        id: "name",
        title: t("common.name"),
        required: true,
        at: { col: 2, row: 2 },
        summary: (v) => v.name,
        auto: (v) =>
          v.name !== "" && v.name === nameFromFile(v.namedFor)
            ? t("migrateCreate.disk.why.name")
            : null,
        picker: (p) => <NamePicker {...p} />,
      },
      ...vmPanels<DiskValues, DiskWorld>({
        t,
        opts: DISK_VM,
        get: (v) => v.vm,
        put: (v, vm) => ({ ...v, vm }),
        base: () => BASE,
        networks: (ctx) => [USER_NETWORK, ...ctx.world.networks],
        at: {
          compute: { col: 1, row: 3 },
          nics: { col: 2, row: 3 },
          disks: { col: 1, row: 5 },
          cloudInit: { col: 2, row: 5 },
        },
      }).map((panel) =>
        // 디스크는 [디스크] 패널이 고르고, 첫 부팅 설정은 옛 흐름에 없었다(이미지 그대로 부팅)
        panel.id === "disks" || panel.id === "cloudInit"
          ? { ...panel, visible: () => false }
          : panel,
      ),
      {
        id: "boot",
        title: t("migrateCreate.disk.boot"),
        wide: true,
        at: { col: 1, row: 4 },
        summary: (v) => `${v.firmware.toUpperCase()} · ${v.bus}`,
        filled: () => true,
        picker: (p) => <BootPicker {...p} />,
      },
      {
        id: "start",
        title: t("migrateCreate.disk.after"),
        at: { col: 2, row: 4 },
        summary: (v) =>
          [
            t(v.start ? "migrations.disk.start" : "migrateCreate.disk.stay"),
            v.keepImage && t("migrateCreate.disk.keepYes"),
          ]
            .filter(Boolean)
            .join(" · "),
        filled: () => true,
        picker: (p) => <StartPicker {...p} />,
      },
    ],
    problems: (v, ctx) => diskProblems(v, ctx.world),
    request: (v, ctx) => diskRequest(v, ctx.world),
    submit: async ({ copy, ...body }, signal) => {
      // 이미지로도 남기기: 복사본을 VM 디스크로 만든 뒤 올린 디스크를 이미지로 표시한다
      if (copy) {
        await deps.copyVolume(copy, signal);
        await call(
          api.PUT("/volumes/{key}/role", {
            params: { path: { key: copy.source!.volume } },
            body: { image: true },
          }),
        );
      }
      const vm = await call(
        api.POST("/vms", {
          // 이전 출처 레이블은 서버가 단다(옛 노드는 이 질의를 모르고 레이블 없이 만든다)
          params: { query: { migrated_from: "disk_image" } },
          body,
        }),
      );
      await deps.created(vm.name);
      return { name: vm.name, href: `/vms/${encodeURIComponent(vm.name)}` };
    },
    sentence: (v) =>
      t("migrateCreate.disk.sentence", {
        name: v.name || "…",
        volume: v.volume || "…",
        network: shapeNetworks(v.vm, BASE)[0] || "…",
        size: t("vmBuilder.set.compute", {
          cores: v.vm.cpus || BASE.vcpus,
          memory: formatMib(Number(v.vm.memory || BASE.memoryMib)),
        }),
      }),
  };
}
