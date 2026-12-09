// 템플릿 배포 작성기 서랍(만들기 개편 CX-9, 설계 §10 줄 39): [이름·개수(`{n}` 미리 보기)] · [디스크 복제 방식] · [풀·노드] ·
// VM 패널 묶음(`vmBuilder/panelSet` — 계산·디스크·NIC·첫 부팅, 빌더와 같은 크기 프리셋) · [배포 뒤]. 비운 칸은 템플릿 값 그대로다.
// 만들기는 VM마다 `POST /vms/{key}/clone`을 차례로 보낸다(옛 서랍 그대로 — 처음 것이 거절되면 오류, 나중 것이 거절되면 나머지를
// 보내지 않고 알림). 요청 보기는 VM마다의 본문 목록이다.
import { type ReactNode, useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { Vm } from "@/api/types";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceList, PickerForm } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import { hasGpus, vmGpuText } from "@/gpu/use/gate";
import { useGpuPools } from "@/gpu/use/api";
import {
  ancestors,
  canUseGpu,
  type GpuPool,
  MAX_COUNT,
  poolAllowed,
  profilesOf,
} from "@/gpu/use/model";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { settled } from "@/networks/create/common";
import { choosablePoolsOn } from "@/storage/pools";
import { usePoolNodes } from "@/storage/usePoolNodes";
import { trackTask } from "@/tasks/tasks";
import {
  type DeployGpu,
  DEPLOY_VM,
  deployBase,
  deployProblems,
  deployRequests,
  type DeployValues,
  type DeployWorld,
  initialDeploy,
  linkableOf,
  namesOf,
  taskNode,
} from "@/templates/create/deploy";
import type { DeployMode } from "@/templates/templates";
import { vmPanels } from "@/vmBuilder/panelSet";

type CloneRequest = components["schemas"]["CloneRequest"];

/** 배포 작성기가 읽는 것: 배포 세상 + 배포 노드에서 고를 수 있는 풀 + GPU 칸(GPU 노드가 있고 `gpu.use`면)과 쓸 수 있는 GPU 풀 */
interface World extends DeployWorld {
  usablePools: readonly { id: string; name: string }[];
  gpuOn: boolean;
  gpuPools: readonly GpuPool[];
}
type Ctx = CreateCtx<World>;
type P = PickerProps<DeployValues, World>;

const MODES: DeployMode[] = ["auto", "linked", "full"];

/** 작은 폼: 값을 창 안에 들고 있다가 Enter·"적용"으로 넣는다(Esc로 닫으면 버림) */
function Draft({
  p,
  children,
}: {
  p: P;
  children(d: DeployValues, set: (patch: Partial<DeployValues>) => void): ReactNode;
}) {
  const [d, setD] = useState(p.v);
  return (
    <PickerForm onApply={() => p.choose(d)}>
      {children(d, (patch) => setD((x) => ({ ...x, ...patch })))}
    </PickerForm>
  );
}

/** `web-1, web-2, … web-9` */
function previewText(names: readonly string[]) {
  return names.length > 3 ? `${names.slice(0, 3).join(", ")}, … ${names.at(-1)}` : names.join(", ");
}

/** 옛 서랍의 칸 오류(이름 패널) */
function nameErrors(v: DeployValues, w: World, tried?: boolean) {
  const errors: Record<string, string> = {};
  for (const p of deployProblems(v, w)) {
    if (p.at === "name" && p.field) {
      errors[p.field] = p.key;
    }
  }
  if (!tried && v.name.trim() === "") {
    delete errors["deploy-name"];
  }
  return errors;
}

function NamePicker(p: P) {
  const { t } = useTranslation();
  return (
    <Draft p={p}>
      {(d, set) => {
        const errors = nameErrors(d, p.ctx.world, p.tried);
        const names = namesOf(d);
        return (
          <>
            <Field
              id="deploy-name"
              label={t("vmSideCreate.deploy.name")}
              error={errors["deploy-name"]}
              help={
                names.length > 1
                  ? t("vmSideCreate.deploy.preview", { names: previewText(names) })
                  : t("vmSideCreate.deploy.nameHint")
              }
            >
              {(a11y) => (
                <Input
                  id="deploy-name"
                  autoComplete="off"
                  value={d.name}
                  onChange={(e) => set({ name: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <div className="grid items-start gap-3 sm:grid-cols-2">
              <Field
                id="deploy-count"
                label={t("vmSideCreate.deploy.count")}
                error={errors["deploy-count"]}
                help={t("vmSideCreate.deploy.help.count")}
              >
                {(a11y) => (
                  <Input
                    id="deploy-count"
                    inputMode="numeric"
                    value={d.count}
                    onChange={(e) => set({ count: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              <Field
                id="deploy-first"
                label={t("vmSideCreate.deploy.first")}
                error={errors["deploy-first"]}
                help={t("vmSideCreate.deploy.help.first")}
              >
                {(a11y) => (
                  <Input
                    id="deploy-first"
                    inputMode="numeric"
                    value={d.first}
                    onChange={(e) => set({ first: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            </div>
          </>
        );
      }}
    </Draft>
  );
}

/** 디스크마다 연결 복제가 되는지 한 줄 */
function diskNote(t: TFunction, v: DeployValues, w: World, i: number) {
  return v.mode === "full"
    ? t("vmSideCreate.deploy.diskFull")
    : linkableOf(v, w)[i]
      ? t("vmSideCreate.deploy.diskLinked")
      : t("vmSideCreate.deploy.diskNotLinkable");
}

function CopyPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const w = ctx.world;
  const base = deployBase(w);
  return (
    <div id="deploy-mode" tabIndex={-1} className="flex flex-col gap-3 outline-none">
      <ChoiceList
        label={t("vmSideCreate.deploy.mode")}
        choices={MODES.map((mode) => ({
          id: mode,
          label: t(`vmSideCreate.deploy.modes.${mode}`),
          detail: t(`vmSideCreate.deploy.modeHint.${mode}`),
          current: v.mode === mode,
          onChoose: () => choose({ ...v, mode }),
        }))}
      />
      {base.disks.length > 0 && (
        <ul className="flex flex-col gap-1 text-sm">
          {base.disks.map((disk, i) => (
            <li key={i}>
              {t("vmBuilder.set.diskLine", {
                n: i,
                volume: disk.label,
                size: disk.bytes === null ? "—" : formatBytes(disk.bytes),
              })}
              <span className="block text-xs text-muted-foreground">{diskNote(t, v, w, i)}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function PlacePicker(p: P) {
  const { t } = useTranslation();
  const w = p.ctx.world;
  return (
    <Draft p={p}>
      {(d, set) => (
        <>
          <Field
            id="deploy-pool"
            label={t("vmSideCreate.clone.pool")}
            help={t("vmSideCreate.deploy.help.pool")}
          >
            {(a11y) => (
              <NativeSelect
                {...a11y}
                id="deploy-pool"
                className="w-full"
                value={d.pool}
                onChange={(e) => set({ pool: e.target.value })}
              >
                <NativeSelectOption value="">{t("vmSideCreate.clone.samePool")}</NativeSelectOption>
                {w.usablePools.map((pool) => (
                  <NativeSelectOption key={pool.id} value={pool.name}>
                    {pool.name}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
          <Field
            id="deploy-node"
            label={t("vmSideCreate.deploy.node")}
            help={t("vmSideCreate.deploy.nodeHint")}
          >
            {(a11y) => (
              <NativeSelect
                id="deploy-node"
                className="w-full"
                value={d.node}
                onChange={(e) => set({ node: e.target.value })}
                {...a11y}
              >
                <NativeSelectOption value="">{t("vmSideCreate.deploy.anyNode")}</NativeSelectOption>
                {w.nodes
                  .filter((n) => !n.spec.witness)
                  .map((n) => (
                    <NativeSelectOption key={n.id} value={n.name}>
                      {n.name}
                    </NativeSelectOption>
                  ))}
              </NativeSelect>
            )}
          </Field>
        </>
      )}
    </Draft>
  );
}

/** GPU 값의 짧은 글(`2× a100`·`L40S-4Q`·GPU 없음) */
function gpuText(t: TFunction, g: DeployGpu) {
  if (g.pool === "") {
    return t("vmSideCreate.deploy.gpu.none");
  }
  return `${g.count > 1 ? `${g.count}× ` : ""}${g.profile || g.pool}`;
}

/** GPU 풀(템플릿과 같게·없음·풀)·프로필(vgpu·mig)·개수 */
function GpuPicker(p: P) {
  const { t } = useTranslation();
  const pools = p.ctx.world.gpuPools;
  return (
    <Draft p={p}>
      {(d, set) => {
        const chosen = d.gpu ? pools.find((x) => x.name === d.gpu?.pool) : undefined;
        const profiles = chosen && chosen.spec.mode !== "passthrough" ? profilesOf(chosen) : [];
        const pick = (pool: string) => {
          if (pool === "keep") {
            set({ gpu: null });
            return;
          }
          const x = pools.find((q) => q.name === pool);
          const profile = x ? (profilesOf(x).find((r) => r.profile !== "")?.profile ?? "") : "";
          set({ gpu: { pool, profile, count: d.gpu?.count ?? 1 } });
        };
        return (
          <>
            <Field
              id="deploy-gpu-pool"
              label={t("vmSideCreate.deploy.gpu.pool")}
              help={t("vmSideCreate.deploy.gpu.hint")}
            >
              {(a11y) => (
                <NativeSelect
                  {...a11y}
                  id="deploy-gpu-pool"
                  className="w-full"
                  value={d.gpu === null ? "keep" : d.gpu.pool}
                  onChange={(e) => pick(e.target.value)}
                >
                  <NativeSelectOption value="keep">
                    {t("vmSideCreate.deploy.gpu.keep")}
                  </NativeSelectOption>
                  <NativeSelectOption value="">
                    {t("vmSideCreate.deploy.gpu.none")}
                  </NativeSelectOption>
                  {pools.map((x) => (
                    <NativeSelectOption key={x.id} value={x.name}>
                      {x.name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
            {d.gpu && d.gpu.pool !== "" && (
              <div className="grid items-start gap-3 sm:grid-cols-2">
                {profiles.length > 0 && (
                  <Field id="deploy-gpu-profile" label={t("vmSideCreate.deploy.gpu.profile")}>
                    {(a11y) => (
                      <NativeSelect
                        {...a11y}
                        id="deploy-gpu-profile"
                        className="w-full"
                        value={d.gpu?.profile ?? ""}
                        onChange={(e) =>
                          d.gpu && set({ gpu: { ...d.gpu, profile: e.target.value } })
                        }
                      >
                        {profiles.map((x) => (
                          <NativeSelectOption key={x.profile} value={x.profile}>
                            {x.profile}
                          </NativeSelectOption>
                        ))}
                      </NativeSelect>
                    )}
                  </Field>
                )}
                <Field id="deploy-gpu-count" label={t("vmSideCreate.deploy.gpu.count")}>
                  {(a11y) => (
                    <NativeSelect
                      {...a11y}
                      id="deploy-gpu-count"
                      className="w-full"
                      value={String(d.gpu?.count ?? 1)}
                      onChange={(e) =>
                        d.gpu && set({ gpu: { ...d.gpu, count: Number(e.target.value) } })
                      }
                    >
                      {Array.from({ length: MAX_COUNT }, (_, i) => i + 1).map((n) => (
                        <NativeSelectOption key={n} value={String(n)}>
                          {n}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  )}
                </Field>
              </div>
            )}
          </>
        );
      }}
    </Draft>
  );
}

function StartPicker({ v, choose }: P) {
  const { t } = useTranslation();
  return (
    <ChoiceList
      label={t("vmSideCreate.deploy.panel.start")}
      choices={[false, true].map((start) => ({
        id: String(start),
        label: t(start ? "vmSideCreate.deploy.start" : "vmSideCreate.deploy.stay"),
        current: v.start === start,
        onChoose: () => choose({ ...v, start }),
      }))}
    />
  );
}

export function deploySpec(
  t: TFunction,
  template: Vm,
  start: (ctx: Ctx) => DeployValues,
): ComposerSpec<DeployValues, CloneRequest[], World> {
  return {
    id: "deploy",
    title: () => t("vmSideCreate.deploy.title", { name: template.name }),
    initial: start,
    cols: 2,
    panels: [
      {
        id: "name",
        title: t("vmSideCreate.deploy.panel.name"),
        required: true,
        at: { col: 1, row: 1 },
        summary: (v) => {
          const names = namesOf(v);
          return names.length > 1
            ? t("vmSideCreate.deploy.many", { names: previewText(names), count: names.length })
            : (names[0] ?? v.name);
        },
        auto: (v, ctx) =>
          v.name === `${ctx.world.template.name}-{n}` ? t("vmSideCreate.deploy.why.name") : null,
        picker: (p) => <NamePicker {...p} />,
      },
      {
        id: "copy",
        title: t("vmSideCreate.deploy.mode"),
        wide: true,
        at: { col: 2, row: 1 },
        summary: (v) => t(`vmSideCreate.deploy.modes.${v.mode}`),
        auto: (v) => (v.mode === "auto" ? t("vmSideCreate.deploy.why.mode") : null),
        picker: (p) => <CopyPicker {...p} />,
      },
      {
        id: "place",
        title: t("vmSideCreate.deploy.panel.place"),
        at: { col: 1, row: 2 },
        summary: (v) =>
          `${v.pool || t("vmSideCreate.clone.samePool")} · ${v.node || t("vmSideCreate.deploy.anyNode")}`,
        auto: (v) => (v.pool === "" ? t("vmSideCreate.deploy.why.pool") : null),
        picker: (p) => <PlacePicker {...p} />,
      },
      ...vmPanels<DeployValues, World>({
        t,
        opts: DEPLOY_VM,
        get: (v) => v.vm,
        put: (v, vm) => ({ ...v, vm }),
        base: (ctx) => deployBase(ctx.world),
        networks: (ctx) => ctx.world.networks,
        at: {
          compute: { col: 2, row: 2 },
          disks: { col: 1, row: 3 },
          nics: { col: 2, row: 3 },
          cloudInit: { col: 1, row: 4 },
        },
        diskNote: (v, i, ctx) => diskNote(t, v, ctx.world, i),
        vmName: (v) => v.name.replaceAll("{n}", v.first),
        cloudInitNote: t("vmSideCreate.deploy.ciNote"),
      }),
      {
        id: "gpu",
        title: t("vmSideCreate.deploy.panel.gpu"),
        at: { col: 1, row: 5 },
        visible: (_v, ctx) => ctx.world.gpuOn,
        summary: (v, ctx) =>
          v.gpu
            ? gpuText(t, v.gpu)
            : vmGpuText(ctx.world.template)
              ? t("vmSideCreate.deploy.gpu.same", { gpus: vmGpuText(ctx.world.template) })
              : t("vmSideCreate.deploy.gpu.none"),
        filled: () => true,
        auto: (v) => (v.gpu === null ? t("vmSideCreate.deploy.why.gpu") : null),
        picker: (p) => <GpuPicker {...p} />,
      },
      {
        id: "start",
        title: t("vmSideCreate.deploy.panel.start"),
        at: { col: 2, row: 4 },
        summary: (v) => t(v.start ? "vmSideCreate.deploy.start" : "vmSideCreate.deploy.stay"),
        filled: () => true,
        picker: (p) => <StartPicker {...p} />,
      },
    ],
    problems: (v, ctx) => deployProblems(v, ctx.world),
    request: (v, ctx) => deployRequests(v, ctx.world),
    submit: async (bodies) => {
      let made = 0;
      for (const body of bodies) {
        try {
          const task = await call(
            api.POST("/vms/{key}/clone", { params: { path: { key: template.id } }, body }),
          );
          trackTask(task, t("templates.deployOp", { template: template.name, name: body.name }));
          made += 1;
        } catch (err) {
          // 같은 요청이라 다음 VM도 거의 늘 같은 이유로 거절된다 — 더 만들지 않는다(CLI와 같다).
          if (made === 0) {
            throw err;
          }
          toast.error(
            t("vmSideCreate.deploy.stopped", {
              name: body.name,
              error: errorMessage(t, err),
              rest: bodies.length - made - 1,
            }),
            { duration: Infinity, closeButton: true },
          );
          break;
        }
      }
      return { name: bodies[0]?.name ?? template.name };
    },
    sentence: (v, ctx) => {
      const names = namesOf(v);
      return t("vmSideCreate.deploy.sentence", {
        template: ctx.world.template.name,
        count: names.length,
        names: previewText(names) || "…",
        mode: t(`vmSideCreate.deploy.modes.${v.mode}`),
      });
    },
  };
}

/**
 * 템플릿 배포 서랍(템플릿 목록·VM 메뉴·빌더가 `templates/DeployDialog`로 늦게 받는다). 목록을 다 읽은 뒤 그린다(디스크와 연결
 * 복제가 되는지를 알려고).
 */
export function DeployCreate({ template, onClose }: { template: Vm; onClose(): void }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const vms = useList("vm");
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const networks = useList("network");
  const poolNodes = usePoolNodes();
  const folders = useList("folder");
  // GPU 칸(계획 94): GPU를 알린 노드가 있고 템플릿 폴더에 `gpu.use`가 있을 때만 — 없으면 GPU 풀을 묻지 않는다.
  const folder = template.spec.folder ?? "";
  const gpuOn = hasGpus(nodes.data) && canUseGpu(perms, folder);
  const gpuPools = useGpuPools(gpuOn);
  const serving = useOptionalPrincipal()?.node?.id;
  // 볼륨 목록을 읽어야 디스크와 연결 가능 여부를 안다.
  const ready =
    volumes.isSuccess && settled(vms) && settled(pools) && settled(nodes) && settled(networks);
  const base: DeployWorld = {
    template,
    vms: vms.data ?? [],
    volumes: volumes.data ?? [],
    pools: pools.data ?? [],
    nodes: nodes.data ?? [],
    networks: networks.data ?? [],
  };
  // 배포 Task는 서버가 정한 템플릿의 노드에서 돈다(`templateNode`). 그 노드에서 쓸 수 있는 풀만 고른다. 노드를 읽지 못하면
  // 거르지 않는다.
  const world: World = {
    ...base,
    usablePools: choosablePoolsOn(pools.data ?? [], poolNodes, taskNode(base, serving)),
    gpuOn,
    gpuPools: (gpuPools.data ?? []).filter((p) =>
      poolAllowed(p, folder, (f) => ancestors(folders.data ?? [], f)),
    ),
  };
  const ctx: Ctx = { world, perms, folder: "", ready };
  const spec = useMemo(
    () => deploySpec(t, template, (c) => initialDeploy(c.world)),
    // 문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language, template.id],
  );
  if (!ready) {
    return null;
  }
  return <Composer spec={spec} ctx={ctx} as="sheet" onClose={onClose} />;
}
