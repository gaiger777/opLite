import { useQueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { lazy, type RefObject, Suspense, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { Field } from "@/components/Field";
import { CreateSheet } from "@/components/CreateSheet";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Switch } from "@/components/ui/switch";
import {
  GPU_MODES,
  GPU_POOLS_KEY,
  GPUS_KEY,
  type GpuMode,
  type GpuPool,
  type GpuPoolPreview,
  type GpuPoolSpec,
  type GpuRow,
} from "@/gpu/api";
import { folderPath, folderTree } from "@/folders/folders";
import { MigLayout } from "@/gpu/MigLayout";
import { isMigProfile, modelsOf, parseLayout, poolErrorText } from "@/gpu/model";
import { useNodeGroups } from "@/nodeGroups/api";

const NodeGroupDialog = lazy(() =>
  import("@/nodeGroups/NodeGroupDialog").then((m) => ({ default: m.NodeGroupDialog })),
);

interface Draft {
  name: string;
  mode: GpuMode;
  /** 고른 모델(`10de:20b5`). 빈 글은 "지금 조건 그대로"(고치기) */
  model: string;
  nodeGroup: string;
  vgpuTypes: string[];
  layout: string;
  description: string;
  enabled: boolean;
  /** VM GPU 청구를 넣을 수 있는 VM 폴더 id(비면 모두) */
  folders: string[];
  /** 장치 고르기: 모델 조건(`select`)이나 손 목록(`devices`) */
  pick: "model" | "devices";
  /** 손 목록의 장치(`노드 이름/PCI 주소`) */
  devices: string[];
}

const deviceKey = (d: { node: string; address: string }) => `${d.node}/${d.address}`;

/** 셀렉터의 모델 키(장치 id가 하나일 때만 — 여럿이면 고르기 없이 그대로 둔다) */
/** VF 몫 vGPU를 내는 제조사(AMD MxGPU·Intel SR-IOV, 계획 126) */
const SHARE_VENDORS = ["1002", "8086"];

function modelKey(spec: GpuPoolSpec): string {
  const s = spec.select;
  return s && s.device_ids?.length === 1 ? `${s.vendor_id}:${s.device_ids[0]}` : "";
}

function draftOf(pool: GpuPool | null): Draft {
  if (!pool) {
    return {
      name: "",
      mode: "passthrough",
      model: "",
      nodeGroup: "",
      vgpuTypes: [],
      layout: "",
      description: "",
      enabled: true,
      folders: [],
      pick: "model",
      devices: [],
    };
  }
  const spec = pool.spec;
  return {
    name: pool.name,
    mode: spec.mode,
    model: modelKey(spec),
    nodeGroup: spec.select?.node_group ?? "",
    vgpuTypes: spec.vgpu_types ?? [],
    layout: (spec.mig_layout ?? []).join(", "),
    description: spec.description ?? "",
    enabled: spec.enabled,
    folders: spec.allowed_folders ?? [],
    pick: spec.devices?.length ? "devices" : "model",
    devices: (spec.devices ?? []).map(deviceKey),
  };
}

/**
 * 풀이 될 spec: 고치기면 화면에 없는 칸(`model_contains`·`nodes`)은 그대로 둔다. 방식이 passthrough가 아니면 형식 목록,
 * mig가 아니면 배치를 뺀다(서버 검사와 같다). 손 목록이면 셀렉터를, 모델 조건이면 손 목록을 뺀다(둘 중 하나만).
 */
export function specOf(draft: Draft, base: GpuPoolSpec | undefined): GpuPoolSpec {
  const spec: GpuPoolSpec = {
    ...base,
    mode: draft.mode,
    enabled: draft.enabled,
    description: draft.description.trim() || undefined,
    allowed_folders: draft.folders.length ? draft.folders : undefined,
    vgpu_types:
      draft.mode !== "passthrough" && draft.vgpuTypes.length ? draft.vgpuTypes : undefined,
    mig_layout: draft.mode === "mig" ? parseLayout(draft.layout) : undefined,
  };
  if (draft.pick === "devices") {
    delete spec.select;
    spec.devices = draft.devices.map((k) => {
      const at = k.indexOf("/");
      return { node: k.slice(0, at), address: k.slice(at + 1) };
    });
  } else {
    delete spec.devices;
    const [vendor, device] = draft.model.split(":");
    const select = vendor && device ? { vendor_id: vendor, device_ids: [device] } : base?.select;
    if (select) {
      spec.select = {
        ...base?.select,
        ...select,
        node_group: draft.nodeGroup || undefined,
        vf: draft.mode === "passthrough" ? base?.select?.vf : undefined,
      };
    }
  }
  return spec;
}

/**
 * GPU 풀 만들기·고치기(설계 §5): 방식 → 찾은 장치에서 모델 고르기 → vGPU 형식·MIG 배치 → 미리 보기(`?dry_run=true` — 이 풀이
 * 가질 장치와 vfio-pci에 묶을 함수) → 만들기. 409 `gpu_device_taken`·`gpu_pool_in_use`는 무엇이 막는지 말한다.
 */
export function PoolDialog({
  pool,
  rows,
  returnFocus,
  onClose,
}: {
  pool: GpuPool | null;
  rows: readonly GpuRow[];
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const queryClient = useQueryClient();
  const groups = useNodeGroups();
  // 풀에 쓸 노드 그룹이 없으면 이 자리에서 만든다(GPU 자동) — 만든 이름을 노드 그룹 칸에 놓는다
  const [creatingGroup, setCreatingGroup] = useState(false);
  const newGroupButton = useRef<HTMLButtonElement>(null);
  const folders = useList("folder");
  const vmFolders = useMemo(() => {
    const tree = folderTree(folders.data, "vm");
    return tree.folders
      .map((f) => ({ id: f.id, path: folderPath(tree, f.id) }))
      .sort((a, b) => a.path.localeCompare(b.path));
  }, [folders.data]);
  const [draft, setDraft] = useState(() => draftOf(pool));
  const [errors, setErrors] = useState<Partial<Record<"name" | "model" | "layout", string>>>({});
  const [preview, setPreview] = useState<{ key: string; data: GpuPoolPreview } | null>(null);
  const [previewError, setPreviewError] = useState<string | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const manual = draft.pick === "devices";
  // 손으로 고를 장치: 찾은 장치(VF 빼고) + 목록에 있는데 지금 보이지 않는 장치
  const deviceChoices = useMemo(() => {
    const found = rows
      .filter((r) => !r.device.vf_of)
      .map((r) => ({
        key: deviceKey({ node: r.node_name, address: r.device.address }),
        model: r.device.model ?? r.device.device_id,
        pool: r.pool,
      }));
    const missing = (pool?.spec.devices ?? [])
      .map(deviceKey)
      .filter((k) => !found.some((f) => f.key === k))
      .map((key) => ({ key, model: undefined, pool: undefined }));
    return [...found, ...missing];
  }, [rows, pool]);

  const models = useMemo(() => modelsOf(rows), [rows]);
  const model = models.find((m) => m.key === draft.model);
  // 고치는 풀의 모델이 지금 보이지 않으면(장치가 빠진 노드) 고르기에 그대로 둔다
  const missingModel = draft.model !== "" && !model ? draft.model : null;
  const typeChoices =
    draft.mode === "vgpu"
      ? (model?.vgpuTypes ?? [])
      : draft.mode === "mig"
        ? (model?.migTypes ?? [])
        : [];
  // 고른 형식이 지금 장치에 없어도(다른 노드) 보인다
  const types = [...new Set([...typeChoices, ...draft.vgpuTypes])];
  const layout = parseLayout(draft.layout);

  const set = <K extends keyof Draft>(key: K, value: Draft[K]) =>
    setDraft((d) => ({ ...d, [key]: value }));
  const spec = specOf(draft, pool?.spec);
  const specKey = JSON.stringify(spec);

  function check(): boolean {
    const found: typeof errors = {};
    if (!pool && !draft.name.trim()) {
      found.name = "gpu.form.nameRequired";
    }
    if (manual ? draft.devices.length === 0 : !spec.select) {
      found.model = manual ? "gpu.form.devicesRequired" : "gpu.form.modelRequired";
    }
    if (draft.mode === "mig" && (layout.length === 0 || !layout.every(isMigProfile))) {
      found.layout = "gpu.form.layoutInvalid";
    }
    setErrors(found);
    return Object.keys(found).length === 0;
  }

  /** `dry_run=true`로 보낸다(만들기·고치기 같은 길) */
  function send(dryRun: boolean) {
    return pool
      ? call(
          api.PUT("/gpu-pools/{key}", {
            params: {
              path: { key: pool.id },
              header: { "If-Match": pool.revision },
              ...(dryRun && { query: { dry_run: true } }),
            },
            body: { labels: pool.labels, spec },
          }),
        )
      : call(
          api.POST("/gpu-pools", {
            params: dryRun ? { query: { dry_run: true } } : {},
            body: { name: draft.name.trim(), spec },
          }),
        );
  }

  async function runPreview() {
    if (!check()) {
      return;
    }
    setPreviewing(true);
    setPreviewError(null);
    try {
      const data = (await send(true)) as GpuPoolPreview;
      setPreview({ key: specKey, data });
    } catch (err) {
      setPreview(null);
      setPreviewError(poolErrorText(t, err));
    } finally {
      setPreviewing(false);
    }
  }

  async function submit() {
    if (!check()) {
      return false;
    }
    try {
      await send(false);
    } catch (err) {
      throw new Error(poolErrorText(t, err), { cause: err });
    }
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: GPU_POOLS_KEY }),
      queryClient.invalidateQueries({ queryKey: GPUS_KEY }),
    ]);
    toast.success(t(pool ? "gpu.pool.saved" : "gpu.pool.created", { name: draft.name.trim() }));
  }

  const shown = preview?.key === specKey ? preview.data : null;
  const bindNodes = [...new Set(shown?.devices.map((d) => d.node) ?? [])];

  return (
    <CreateSheet
      size="xl"
      title={pool ? t("gpu.pool.editTitle", { name: pool.name }) : t("gpu.pool.createTitle")}
      description={t("gpu.pool.dialogHint")}
      submitLabel={pool ? t("common.save") : t("common.create")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {!pool && (
        <Field id={`${id}-name`} label={t("gpu.form.name")} error={errors.name}>
          {(a11y) => (
            <Input
              id={`${id}-name`}
              value={draft.name}
              autoComplete="off"
              onChange={(e) => set("name", e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      )}
      <div role="radiogroup" aria-labelledby={`${id}-mode`} className="flex flex-col gap-2">
        <span id={`${id}-mode`} className="text-sm font-medium">
          {t("gpu.form.mode")}
        </span>
        {GPU_MODES.map((m) => (
          <label key={m} className="flex items-start gap-2 text-sm">
            <input
              type="radio"
              name={`${id}-mode`}
              value={m}
              checked={draft.mode === m}
              onChange={() => set("mode", m)}
              className="mt-1"
            />
            <span className="flex min-w-0 flex-col">
              <span className="font-medium">{t(`gpu.mode.${m}`)}</span>
              <span className="text-xs text-muted-foreground">{t(`gpu.modeHint.${m}`)}</span>
            </span>
          </label>
        ))}
      </div>
      <div role="radiogroup" aria-labelledby={`${id}-pick`} className="flex flex-col gap-2">
        <span id={`${id}-pick`} className="text-sm font-medium">
          {t("gpu.form.pickBy")}
        </span>
        {(["model", "devices"] as const).map((p) => (
          <label key={p} className="flex items-center gap-2 text-sm">
            <input
              type="radio"
              name={`${id}-pick`}
              value={p}
              checked={draft.pick === p}
              onChange={() => set("pick", p)}
            />
            {t(`gpu.form.pickByChoice.${p}`)}
          </label>
        ))}
      </div>
      {manual ? (
        <fieldset className="flex min-w-0 flex-col gap-2">
          <legend className="text-sm font-medium">{t("gpu.form.devices")}</legend>
          <p className="text-xs text-muted-foreground">{t("gpu.form.devicesHint")}</p>
          {errors.model && (
            <p role="alert" className="text-sm text-destructive">
              {t(errors.model)}
            </p>
          )}
          {deviceChoices.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("gpu.form.noModels")}</p>
          ) : (
            <ul className="flex flex-col gap-1.5">
              {deviceChoices.map((d) => (
                <li key={d.key}>
                  <label className="flex items-start gap-2 text-sm">
                    <Checkbox
                      className="mt-0.5"
                      checked={draft.devices.includes(d.key)}
                      onCheckedChange={(on) =>
                        set(
                          "devices",
                          on === true
                            ? [...draft.devices, d.key]
                            : draft.devices.filter((x) => x !== d.key),
                        )
                      }
                    />
                    <span className="flex min-w-0 flex-col">
                      <span className="font-mono text-xs break-all">{d.key.replace("/", " ")}</span>
                      <span className="text-xs text-muted-foreground">
                        {d.model === undefined
                          ? t("gpu.form.deviceMissing")
                          : d.pool && d.pool !== pool?.name
                            ? t("gpu.form.deviceInPool", { model: d.model, pool: d.pool })
                            : d.model}
                      </span>
                    </span>
                  </label>
                </li>
              ))}
            </ul>
          )}
        </fieldset>
      ) : (
        <>
          <Field
            id={`${id}-model`}
            label={t("gpu.form.model")}
            help={models.length === 0 ? t("gpu.form.noModels") : t("gpu.form.modelHint")}
            error={errors.model}
          >
            {(a11y) => (
              <NativeSelect
                id={`${id}-model`}
                value={draft.model}
                onChange={(e) => set("model", e.target.value)}
                {...a11y}
              >
                <NativeSelectOption value="">
                  {pool && !modelKey(pool.spec) && pool.spec.select
                    ? t("gpu.form.keepSelector")
                    : t("gpu.form.pickModel")}
                </NativeSelectOption>
                {missingModel && (
                  <NativeSelectOption value={missingModel}>{missingModel}</NativeSelectOption>
                )}
                {models.map((m) => (
                  <NativeSelectOption key={m.key} value={m.key}>
                    {t("gpu.form.modelOption", {
                      model: m.npu ? `${m.model} · ${t("gpu.kind.npu")}` : m.model,
                      key: m.key,
                      count: m.count,
                    })}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
          <Field
            id={`${id}-group`}
            label={t("gpu.form.nodeGroup")}
            help={t("gpu.form.nodeGroupHint")}
          >
            {(a11y) => (
              <NativeSelect
                id={`${id}-group`}
                value={draft.nodeGroup}
                onChange={(e) => set("nodeGroup", e.target.value)}
                {...a11y}
              >
                <NativeSelectOption value="">{t("gpu.form.allNodes")}</NativeSelectOption>
                {draft.nodeGroup && !groups.data?.some((g) => g.name === draft.nodeGroup) && (
                  <NativeSelectOption value={draft.nodeGroup}>{draft.nodeGroup}</NativeSelectOption>
                )}
                {(groups.data ?? []).map((g) => (
                  <NativeSelectOption key={g.id} value={g.name}>
                    {g.name}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
          <button
            ref={newGroupButton}
            type="button"
            className="-mt-2 flex items-center gap-1.5 self-start rounded-md px-2 py-1 text-sm font-medium text-brand hover:bg-brand/10"
            onClick={() => setCreatingGroup(true)}
          >
            <Plus className="size-4" aria-hidden />
            {t("gpu.form.newGroup")}
          </button>
          {creatingGroup && (
            <Suspense fallback={null}>
              <NodeGroupDialog
                group={null}
                gpuPreset
                returnFocus={newGroupButton}
                onClose={() => setCreatingGroup(false)}
                onCreated={(name) => set("nodeGroup", name)}
              />
            </Suspense>
          )}
        </>
      )}
      {vmFolders.length > 0 && (
        <fieldset className="flex min-w-0 flex-col gap-2">
          <legend className="text-sm font-medium">{t("gpu.form.folders")}</legend>
          <p className="text-xs text-muted-foreground">{t("gpu.form.foldersHint")}</p>
          <ul className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
            {vmFolders.map((f) => (
              <li key={f.id}>
                <label className="flex items-center gap-2 text-sm">
                  <Checkbox
                    checked={draft.folders.includes(f.id)}
                    onCheckedChange={(on) =>
                      set(
                        "folders",
                        on === true
                          ? [...draft.folders, f.id]
                          : draft.folders.filter((x) => x !== f.id),
                      )
                    }
                  />
                  <span className="break-all">{f.path}</span>
                </label>
              </li>
            ))}
          </ul>
        </fieldset>
      )}
      {draft.mode !== "passthrough" && (
        <fieldset className="flex min-w-0 flex-col gap-2">
          <legend className="text-sm font-medium">{t("gpu.form.vgpuTypes")}</legend>
          <p className="text-xs text-muted-foreground">{t("gpu.form.vgpuTypesHint")}</p>
          {draft.mode === "vgpu" && model && SHARE_VENDORS.includes(model.vendorId) && (
            <p className="text-xs text-muted-foreground">
              {t(model.vendorId === "1002" ? "gpu.form.shareHintAmd" : "gpu.form.shareHintIntel")}
            </p>
          )}
          {types.length === 0 ? (
            <p className="text-sm text-muted-foreground">{t("gpu.form.noTypes")}</p>
          ) : (
            <ul className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
              {types.map((name) => (
                <li key={name}>
                  <label className="flex items-center gap-2 text-sm">
                    <Checkbox
                      checked={draft.vgpuTypes.includes(name)}
                      onCheckedChange={(on) =>
                        set(
                          "vgpuTypes",
                          on === true
                            ? [...draft.vgpuTypes, name].sort()
                            : draft.vgpuTypes.filter((n) => n !== name),
                        )
                      }
                    />
                    <span className="font-mono text-xs">{name}</span>
                  </label>
                </li>
              ))}
            </ul>
          )}
        </fieldset>
      )}
      {draft.mode === "mig" && (
        <div className="flex min-w-0 flex-col gap-2">
          <Field
            id={`${id}-layout`}
            label={t("gpu.form.layout")}
            help={t("gpu.form.layoutHint")}
            error={errors.layout}
          >
            {(a11y) => (
              <Input
                id={`${id}-layout`}
                value={draft.layout}
                placeholder="3g.40gb, 2g.20gb, 2g.20gb"
                autoComplete="off"
                onChange={(e) => set("layout", e.target.value)}
                {...a11y}
              />
            )}
          </Field>
          {(model?.migProfiles.length ?? 0) > 0 && (
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-xs text-muted-foreground">{t("gpu.form.addProfile")}</span>
              {model!.migProfiles.map((p) => (
                <Button
                  key={p}
                  type="button"
                  variant="outline"
                  size="xs"
                  aria-label={t("gpu.form.addProfileNamed", { profile: p })}
                  onClick={() => set("layout", [...layout, p].join(", "))}
                >
                  {p}
                </Button>
              ))}
            </div>
          )}
          <MigLayout layout={layout} label={t("gpu.form.layout")} />
        </div>
      )}
      <Field id={`${id}-description`} label={t("gpu.form.description")}>
        {(a11y) => (
          <Input
            id={`${id}-description`}
            value={draft.description}
            onChange={(e) => set("description", e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <label className="flex items-center gap-2 text-sm">
        <Switch checked={draft.enabled} onCheckedChange={(on) => set("enabled", on)} />
        {t("gpu.form.enabled")}
      </label>
      <section aria-labelledby={`${id}-preview`} className="flex min-w-0 flex-col gap-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h3 id={`${id}-preview`} className="text-sm font-medium">
            {t("gpu.preview.title")}
          </h3>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={previewing}
            onClick={() => void runPreview()}
          >
            {t("gpu.preview.run")}
          </Button>
        </div>
        {previewError && (
          <p role="alert" className="text-sm break-words text-destructive">
            {previewError}
          </p>
        )}
        {shown ? (
          <div role="status" className="flex flex-col gap-1.5 rounded-md border px-3 py-2 text-sm">
            <p>
              {t("gpu.preview.devices", {
                count: shown.devices.length,
                nodes: bindNodes.join(", ") || "—",
              })}
            </p>
            {shown.bind.length > 0 ? (
              <>
                <p className="text-muted-foreground">{t("gpu.preview.bind")}</p>
                <ul className="flex flex-col gap-0.5 font-mono text-xs">
                  {shown.bind.map((b) => (
                    <li key={`${b.node}/${b.address}`} className="break-all">
                      {b.node} {b.functions.join(" ")}
                    </li>
                  ))}
                </ul>
              </>
            ) : (
              <p className="text-muted-foreground">{t("gpu.preview.noBind")}</p>
            )}
          </div>
        ) : (
          !previewError && <p className="text-xs text-muted-foreground">{t("gpu.preview.hint")}</p>
        )}
      </section>
    </CreateSheet>
  );
}
