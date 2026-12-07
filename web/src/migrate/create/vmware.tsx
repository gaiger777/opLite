// VMware 원본(새 이전 작성기 — CX-10, 옛 `VmwareFlow` 다섯 단계 대신): [원본] · [연결] · [VM](인벤토리 나무 + 표 — 아주 넓은 창) ·
// [네트워크 맵] · [저장소 맵](데이터스토어 → 풀, 기본 풀) · [대상 기본값](폴더·노드·장치·드라이버 ISO·MAC·주소·켜기) · [계획 이름] ·
// [방식·일정] · [미리 확인]. 값 꼴은 옛 마법사의 `WizardForm` 그대로이고 요청은 그 함수(`createRequestOf`·`rulesOf`) 그대로다.
// 미리 확인은 rail의 서버 확인이다 — 지금처럼 초안을 만들고(처음 `POST`, 그 뒤 바뀌면 `PATCH`) `preflight`를 묻는다(rail에
// "초안이 생김" 경고). 시작은 막힌 VM을 계획에서 빼고(`PATCH remove_vms`) `actions/start`.
import type { TFunction } from "i18next";
import { Plus, RefreshCw } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import type { Node } from "@/api/types";
import type { Permissions } from "@/auth/permissions";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceList, PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import type { ComposerSpec, Created, PickerProps } from "@/composer/types";
import { FIELDS, type FlowHost, sourcePanel } from "@/migrate/create/common";
import { sourceOf } from "@/migrate/sources";
import type {
  CreateMigrationRequest,
  InvVm,
  PreflightVm,
  SourceInventory,
  VmwareSource,
} from "@/vmware/api";
import {
  checkWizardStep,
  createRequestOf,
  emptyWizard,
  proposeNetworks,
  usedDatastores,
  usedNetworks,
  type WizardForm,
} from "@/vmware/inventory";
import { levelCounts, PreflightTable } from "@/vmware/PreflightTable";
import { VmPicker } from "@/vmware/VmPicker";

/** 미리 확인이 만든 초안(뒤에 바뀌면 `PATCH`) */
export interface VmwareDraft {
  id: string;
  name: string;
  /** 초안에 든 VM moref → 항목 이름 */
  items: Map<string, string>;
}

/** 미리 확인 한 번(보낸 본문의 열쇠·초안·판정) */
export interface VmwareCheck {
  key: string;
  draft: VmwareDraft;
  vms: PreflightVm[];
}

export interface VmwareWorld {
  sources: readonly VmwareSource[];
  sourcesRead: boolean;
  /** 이미 있는 계획 이름(이 작성기의 초안은 뺀다) */
  taken: readonly string[];
  inventory: SourceInventory | undefined;
  inventoryError: unknown;
  inventoryBusy: boolean;
  networks: readonly string[];
  pools: readonly string[];
  nodes: readonly Node[];
  folders: readonly { id: string; path: string }[];
  isos: readonly string[];
  draft: VmwareDraft | null;
  preflight: PreflightVm[] | null;
  admin: boolean;
}

type P = PickerProps<WizardForm, VmwareWorld>;

/** 그릇(화면)이 하는 일 */
export interface VmwareDeps {
  /** 새 연결 대화상자(만든 연결을 고른다) */
  addSource(onSaved: (id: string) => void): void;
  /** 인벤토리를 다시 읽는다(있는 VM의 moref — 읽지 못하면 null) */
  reload(source: string): Promise<ReadonlySet<string> | null>;
  /** 초안을 맞추고 미리 확인(rail의 서버 확인, "다시 확인") */
  check(body: CreateMigrationRequest, refresh?: boolean): Promise<VmwareCheck>;
  /** 막힌 VM을 빼고 시작 */
  start(body: CreateMigrationRequest): Promise<Created>;
}

const vmsOf = (w: VmwareWorld): readonly InvVm[] => w.inventory?.inventory.vms ?? [];
const chosenOf = (v: WizardForm, w: VmwareWorld) =>
  vmsOf(w).filter((vm) => v.selected.includes(vm.moref));

/** 계획 이름: 비우면 `<연결 이름>-<월일>`(겹치면 -2, -3 …) — 옛 마법사의 기본값 */
export function planNameOf(v: WizardForm, w: VmwareWorld, now = new Date()): string {
  if (v.name !== "") {
    return v.name;
  }
  const source = w.sources.find((s) => s.id === v.source)?.name;
  if (!source) {
    return "";
  }
  const day = `${String(now.getMonth() + 1).padStart(2, "0")}${String(now.getDate()).padStart(2, "0")}`;
  const base = `${source}-${day}`.slice(0, 58);
  let name = base;
  for (let n = 2; w.taken.includes(name); n += 1) name = `${base}-${n}`;
  return name;
}

/** 요청에 쓰는 값(이름은 기본값을 채운 것) */
const resolved = (v: WizardForm, w: VmwareWorld): WizardForm => ({ ...v, name: planNameOf(v, w) });

export function vmwareRequest(v: WizardForm, w: VmwareWorld): CreateMigrationRequest {
  return createRequestOf(resolved(v, w), vmsOf(w));
}

/** 옛 단계 검사를 패널 문제로 */
export function vmwareProblems(v: WizardForm, w: VmwareWorld): Problem[] {
  const form = resolved(v, w);
  const vms = vmsOf(w);
  const out: Problem[] = [];
  const steps = ["source", "vms", "mapping", "policy"] as const;
  for (const step of steps) {
    // VM을 고르기 전에는 매핑을 묻지 않는다
    if (step === "mapping" && v.selected.length === 0) {
      continue;
    }
    const datastores = usedDatastores(chosenOf(v, w));
    for (const [field, key] of Object.entries(checkWizardStep(step, form, vms, w.taken))) {
      const ds = /^ds:(.+)$/.exec(field)?.[1];
      const [at, id] =
        field === "source"
          ? ["connection", undefined]
          : field === "vms"
            ? ["vms", undefined]
            : ds !== undefined
              ? ["storage", `vmware-ds-${datastores.indexOf(ds)}`]
              : field === "name"
                ? ["name", "vmware-wizard-name"]
                : ["policy", `vmware-${field}`];
      out.push({ at, key, level: "error", source: "browser", field: id });
    }
  }
  return out;
}

/** 작은 폼(값을 창 안에 들고 있다가 적용) */
function Draft({
  p,
  children,
}: {
  p: P;
  children(d: WizardForm, set: (patch: Partial<WizardForm>) => void): ReactNode;
}) {
  const [d, setD] = useState(p.v);
  return (
    <PickerForm onApply={() => p.choose(d)}>
      {children(d, (patch) => setD((x) => ({ ...x, ...patch })))}
    </PickerForm>
  );
}

function ConnectionPicker({ v, ctx, choose, close, deps }: P & { deps: VmwareDeps }) {
  const { t } = useTranslation();
  const w = ctx.world;
  const pick = (id: string) =>
    choose({ ...v, source: id, selected: id === v.source ? v.selected : [] });
  return (
    <div className="flex flex-col gap-3">
      {w.sourcesRead && w.sources.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("vmware.wizard.noSources")}</p>
      ) : (
        <ChoiceList
          label={t("vmware.wizard.connection")}
          choices={w.sources.map((s) => ({
            id: s.id,
            label: s.name,
            detail: [s.spec.host, s.status.version && `vSphere ${s.status.version}`]
              .filter(Boolean)
              .join(" · "),
            warn: s.status.error ?? undefined,
            // 초안을 만든 뒤에는 연결을 바꾸지 않는다(옛 마법사 그대로)
            reason:
              w.draft && s.id !== v.source
                ? t("vmware.wizard.draftLocked", { name: w.draft.name })
                : undefined,
            current: v.source === s.id,
            onChoose: () => pick(s.id),
          }))}
        />
      )}
      {w.admin && !w.draft && (
        <Button
          type="button"
          variant="outline"
          size="sm"
          className="self-start"
          onClick={() => {
            close();
            deps.addSource(pick);
          }}
        >
          <Plus />
          {t("vmware.wizard.addConnection")}
        </Button>
      )}
    </div>
  );
}

function VmsPicker({ v, ctx, set, deps }: P & { deps: VmwareDeps }) {
  const { t } = useTranslation();
  const w = ctx.world;
  const pick = (selected: string[]) => {
    const chosen = vmsOf(w).filter((vm) => selected.includes(vm.moref));
    // 같은 이름의 우리 네트워크를 미리 고른다(서버 제안과 같다 — 사용자가 바꿀 수 있다)
    set({
      ...v,
      selected,
      networks: proposeNetworks(usedNetworks(chosen), w.networks, v.networks),
    });
  };
  return (
    <div className="flex min-w-0 flex-col gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={w.inventoryBusy}
          onClick={() =>
            void deps.reload(v.source).then((there) => {
              // 원본에서 사라진 VM은 표에 없어 풀 수 없다 — 고른 것에서 빼고 알린다.
              const gone = there ? v.selected.filter((ref) => !there.has(ref)) : [];
              if (gone.length > 0) {
                set({ ...v, selected: v.selected.filter((ref) => !gone.includes(ref)) });
                toast.info(t("vmware.wizard.vanished", { count: gone.length }));
              }
            })
          }
        >
          <RefreshCw />
          {t("vmware.wizard.reload")}
        </Button>
        {w.inventory && (
          <span className="text-xs text-muted-foreground">
            {t("vmware.wizard.fetched", {
              time: new Date(w.inventory.fetched_at * 1000).toLocaleTimeString(),
            })}
          </span>
        )}
      </div>
      {w.inventoryError ? (
        <p role="alert" className="text-sm text-destructive">
          {String(w.inventoryError)}
        </p>
      ) : !w.inventory ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t("vmware.wizard.loadingInventory")}
        </p>
      ) : (
        <VmPicker
          inventory={w.inventory}
          draft={w.draft?.name}
          selected={v.selected}
          onChange={pick}
        />
      )}
    </div>
  );
}

function NetworksPicker(p: P) {
  const { t } = useTranslation();
  const w = p.ctx.world;
  const used = usedNetworks(chosenOf(p.v, w));
  return (
    <Draft p={p}>
      {(d, set) => (
        <>
          <p className="text-xs text-muted-foreground">{t("vmware.mapping.networksHint")}</p>
          <div className={FIELDS}>
            {used.map((from, i) => (
              <Field key={from} id={`vmware-net-${i}`} label={from}>
                {(a11y) => (
                  <NativeSelect
                    id={`vmware-net-${i}`}
                    className="w-full"
                    value={d.networks[from] ?? ""}
                    onChange={(e) => set({ networks: { ...d.networks, [from]: e.target.value } })}
                    {...a11y}
                  >
                    <NativeSelectOption value="">{t("vmware.mapping.unmapped")}</NativeSelectOption>
                    {w.networks.map((n) => (
                      <NativeSelectOption key={n} value={n}>
                        {n}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
            ))}
          </div>
        </>
      )}
    </Draft>
  );
}

function StoragePicker(p: P) {
  const { t } = useTranslation();
  const w = p.ctx.world;
  const used = usedDatastores(chosenOf(p.v, w));
  return (
    <Draft p={p}>
      {(d, set) => {
        const errors = checkWizardStep("mapping", d, vmsOf(w), w.taken);
        return (
          <>
            <Field
              id="vmware-default-pool"
              label={t("vmware.mapping.defaultPool")}
              help={t("vmware.help.defaultPool")}
            >
              {(a11y) => (
                <NativeSelect
                  id="vmware-default-pool"
                  className="w-full"
                  value={d.defaultPool}
                  onChange={(e) => set({ defaultPool: e.target.value })}
                  {...a11y}
                >
                  <NativeSelectOption value="">{t("vmware.mapping.none")}</NativeSelectOption>
                  {w.pools.map((pool) => (
                    <NativeSelectOption key={pool} value={pool}>
                      {pool}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
            <div className={FIELDS}>
              {used.map((ds, i) => (
                <Field
                  key={ds}
                  id={`vmware-ds-${i}`}
                  label={ds}
                  error={
                    (p.tried || d.defaultPool !== "") && errors[`ds:${ds}`]
                      ? errors[`ds:${ds}`]
                      : undefined
                  }
                >
                  {(a11y) => (
                    <NativeSelect
                      id={`vmware-ds-${i}`}
                      className="w-full"
                      value={d.datastores[ds] ?? ""}
                      onChange={(e) =>
                        set({ datastores: { ...d.datastores, [ds]: e.target.value } })
                      }
                      {...a11y}
                    >
                      <NativeSelectOption value="">
                        {t("vmware.mapping.useDefault")}
                      </NativeSelectOption>
                      {w.pools.map((pool) => (
                        <NativeSelectOption key={pool} value={pool}>
                          {pool}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  )}
                </Field>
              ))}
            </div>
          </>
        );
      }}
    </Draft>
  );
}

function Check({
  id,
  label,
  help,
  checked,
  onChange,
}: {
  id: string;
  label: string;
  help?: string;
  checked: boolean;
  onChange(on: boolean): void;
}) {
  return (
    <label htmlFor={id} className="flex items-start gap-2 text-sm">
      <input
        id={id}
        type="checkbox"
        className="mt-1"
        checked={checked}
        aria-describedby={help ? `${id}-hint` : undefined}
        onChange={(e) => onChange(e.target.checked)}
      />
      <span className="flex flex-col gap-0.5">
        <span className="font-medium">{label}</span>
        {help && (
          <span id={`${id}-hint`} className="text-xs text-muted-foreground">
            {help}
          </span>
        )}
      </span>
    </label>
  );
}

function OptionsPicker(p: P) {
  const { t } = useTranslation();
  const w = p.ctx.world;
  const select = (
    id: string,
    label: string,
    help: string,
    value: string,
    onChange: (x: string) => void,
    options: readonly (readonly [string, string])[],
    info?: string,
  ) => (
    <Field id={id} label={label} help={help} info={info}>
      {(a11y) => (
        <NativeSelect
          id={id}
          className="w-full"
          value={value}
          onChange={(e) => onChange(e.target.value)}
          {...a11y}
        >
          {options.map(([value, text]) => (
            <NativeSelectOption key={value} value={value}>
              {text}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      )}
    </Field>
  );
  return (
    <Draft p={p}>
      {(d, set) => (
        <>
          <div className={FIELDS}>
            {select(
              "vmware-folder-kind",
              t("vmware.mapping.folders"),
              t("vmware.help.folderKind"),
              d.folderKind,
              (x) => set({ folderKind: x as WizardForm["folderKind"] }),
              [
                ["flat", t("vmware.mapping.flat")],
                ["mirror", t("vmware.mapping.mirror")],
              ],
              "vmwareMigrations.folders",
            )}
            {select(
              "vmware-folder",
              d.folderKind === "flat" ? t("vmware.mapping.into") : t("vmware.mapping.under"),
              t("vmware.help.folder"),
              d.folder,
              (folder) => set({ folder }),
              [["", t("folders.root")], ...w.folders.map((f) => [f.id, f.path] as const)],
            )}
            {select(
              "vmware-node",
              t("common.node"),
              t("vmware.help.node"),
              d.node,
              (node) => set({ node }),
              [["", t("vmware.mapping.autoNode")], ...w.nodes.map((n) => [n.id, n.name] as const)],
            )}
            {select(
              "vmware-driver-iso",
              t("vmware.mapping.driverIso"),
              t("vmware.help.driverIso"),
              d.driverIso,
              (driverIso) => set({ driverIso }),
              [["", t("vmware.mapping.none")], ...w.isos.map((iso) => [iso, iso] as const)],
            )}
            {select(
              "vmware-devices",
              t("vmware.mapping.devices"),
              t("vmware.help.devices"),
              d.devices,
              (x) => set({ devices: x as WizardForm["devices"] }),
              [
                ["auto", t("vmware.mapping.devicesAuto")],
                ["fixed", t("vmware.mapping.devicesFixed")],
              ],
              "vmwareMigrations.devices",
            )}
            {d.devices === "fixed" && (
              <>
                {select(
                  "vmware-disk-bus",
                  t("vmware.mapping.diskBus"),
                  t("vmware.help.diskBus"),
                  d.diskBus,
                  (x) => set({ diskBus: x as WizardForm["diskBus"] }),
                  [
                    ["virtio-blk", "virtio-blk"],
                    ["sata", "SATA"],
                  ],
                )}
                {select(
                  "vmware-nic-model",
                  t("vmware.mapping.nicModel"),
                  t("vmware.help.nicModel"),
                  d.nicModel,
                  (x) => set({ nicModel: x as WizardForm["nicModel"] }),
                  [
                    ["virtio", "virtio"],
                    ["e1000e", "e1000e"],
                  ],
                )}
              </>
            )}
          </div>
          <div className="flex flex-col gap-2">
            <Check
              id="vmware-keep-macs"
              label={t("vmware.mapping.keepMacs")}
              help={t("vmware.mapping.keepMacsHint")}
              checked={d.keepMacs}
              onChange={(keepMacs) => set({ keepMacs })}
            />
            <Check
              id="vmware-reserve-ips"
              label={t("vmware.mapping.reserveIps")}
              help={t("vmware.mapping.reserveIpsHint")}
              checked={d.reserveIps}
              onChange={(reserveIps) => set({ reserveIps })}
            />
            <Check
              id="vmware-start-after"
              label={t("vmware.mapping.startAfter")}
              help={t("vmware.help.startAfter")}
              checked={d.startAfter}
              onChange={(startAfter) => set({ startAfter })}
            />
          </div>
        </>
      )}
    </Draft>
  );
}

function NamePicker(p: P) {
  const { t } = useTranslation();
  const w = p.ctx.world;
  const auto = planNameOf({ ...p.v, name: "" }, w);
  const [name, setName] = useState(planNameOf(p.v, w));
  const errors = checkWizardStep("policy", { ...p.v, name }, vmsOf(w), w.taken);
  return (
    <PickerForm onApply={() => p.choose({ ...p.v, name: name === auto ? "" : name })}>
      <Field
        id="vmware-wizard-name"
        label={t("vmware.wizard.planName")}
        error={name !== "" || p.tried ? errors.name : undefined}
        help={
          w.draft
            ? t("vmware.wizard.draftLocked", { name: w.draft.name })
            : t("vmware.help.planName")
        }
      >
        {(a11y) => (
          <Input
            id="vmware-wizard-name"
            autoComplete="off"
            value={name}
            disabled={w.draft !== null}
            onChange={(e) => setName(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </PickerForm>
  );
}

const LIMITS = [
  ["maxParallel", "vmware.policy.maxParallel"],
  ["maxPerHost", "vmware.policy.maxPerHost"],
  ["maxPerNode", "vmware.policy.maxPerNode"],
  ["bandwidth", "vmware.policy.bandwidth"],
  ["intervalMin", "vmware.policy.interval"],
  ["stopAfterDays", "vmware.policy.stopAfter"],
  ["shutdownTimeout", "vmware.policy.shutdownTimeout"],
  ["maxFinalDelta", "vmware.policy.maxFinalDelta"],
] as const;

function PolicyPicker(p: P) {
  const { t } = useTranslation();
  const w = p.ctx.world;
  return (
    <Draft p={p}>
      {(d, set) => {
        const errors = checkWizardStep("policy", resolved(d, w), vmsOf(w), w.taken);
        return (
          <>
            <fieldset className="flex flex-col gap-2">
              <legend className="mb-1 flex items-center gap-1 text-sm font-medium">
                {t("vmware.migration.mode")}
                <InfoButton topic="vmwareMigrations.mode" label={t("vmware.migration.mode")} />
              </legend>
              {(["warm", "cold"] as const).map((mode) => (
                <label key={mode} className="flex items-start gap-2 text-sm">
                  <input
                    type="radio"
                    name="vmware-wizard-mode"
                    className="mt-1"
                    checked={d.mode === mode}
                    disabled={w.draft !== null}
                    onChange={() => set({ mode })}
                  />
                  <span>
                    <span className="font-medium">{t(`vmware.mode.${mode}`)}</span>
                    <span className="block text-xs text-muted-foreground">
                      {t(`vmware.mode.${mode}Hint`)}
                    </span>
                  </span>
                </label>
              ))}
            </fieldset>
            <div className={FIELDS}>
              {LIMITS.filter(
                ([key]) => d.mode === "warm" || (key !== "intervalMin" && key !== "stopAfterDays"),
              ).map(([key, label]) => (
                <Field
                  key={key}
                  id={`vmware-${key}`}
                  label={t(label)}
                  error={errors[key]}
                  help={t(`${label}Hint`)}
                  info={key === "maxFinalDelta" ? "vmwareMigrations.maxFinalDelta" : undefined}
                >
                  {(a11y) => (
                    <Input
                      id={`vmware-${key}`}
                      inputMode="numeric"
                      value={d[key]}
                      onChange={(e) => set({ [key]: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
              ))}
              <Field
                id="vmware-shutdown"
                label={t("vmware.policy.shutdown")}
                help={t("vmware.help.shutdown")}
              >
                {(a11y) => (
                  <NativeSelect
                    id="vmware-shutdown"
                    className="w-full"
                    value={d.shutdown}
                    onChange={(e) => set({ shutdown: e.target.value as WizardForm["shutdown"] })}
                    {...a11y}
                  >
                    <NativeSelectOption value="guest">
                      {t("vmware.shutdown.guest")}
                    </NativeSelectOption>
                    <NativeSelectOption value="power-off">
                      {t("vmware.shutdown.power-off")}
                    </NativeSelectOption>
                  </NativeSelect>
                )}
              </Field>
              <Field
                id="vmware-cutoverAt"
                label={t("vmware.policy.cutoverAt")}
                error={errors.cutoverAt}
                help={t("vmware.policy.cutoverAtHint")}
              >
                {(a11y) => (
                  <Input
                    id="vmware-cutoverAt"
                    type="datetime-local"
                    value={d.cutoverAt}
                    onChange={(e) => set({ cutoverAt: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            </div>
            <Check
              id="vmware-protect-source"
              label={t("vmware.policy.protectSource")}
              help={t("vmware.policy.protectSourceHint")}
              checked={d.protectSource}
              onChange={(protectSource) => set({ protectSource })}
            />
          </>
        );
      }}
    </Draft>
  );
}

function CheckPicker({ v, ctx, deps }: P & { deps: VmwareDeps }) {
  const { t } = useTranslation();
  const w = ctx.world;
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const counts = w.preflight ? levelCounts(w.preflight) : null;
  return (
    <div className="flex min-w-0 flex-col gap-3">
      {!w.preflight ? (
        <p className="text-sm text-muted-foreground">{t("migrateCreate.vmware.notChecked")}</p>
      ) : (
        <PreflightTable vms={w.preflight} />
      )}
      {counts && counts.blocked > 0 && (
        <p className="text-sm text-muted-foreground">
          {t("vmware.wizard.blockedLeftOut", { count: counts.blocked })}
        </p>
      )}
      {failure && (
        <p role="alert" className="text-sm text-destructive">
          {failure}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        {w.draft && (
          <Button type="button" variant="ghost" size="sm" asChild>
            <Link to={`/vmware-migrations/${encodeURIComponent(w.draft.name)}`}>
              {t("vmware.wizard.keepDraft")}
            </Link>
          </Button>
        )}
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={busy || vmwareProblems(v, w).some((x) => x.level === "error")}
          onClick={() => {
            setBusy(true);
            setFailure(null);
            deps
              .check(vmwareRequest(v, w), true)
              .catch((err: unknown) => setFailure(err instanceof Error ? err.message : String(err)))
              .finally(() => setBusy(false));
          }}
        >
          <RefreshCw />
          {t("vmware.wizard.recheck")}
        </Button>
      </div>
    </div>
  );
}

const sentencePart = (t: TFunction, v: WizardForm, w: VmwareWorld) => {
  const source = w.sources.find((s) => s.id === v.source);
  return {
    count: v.selected.length,
    source: source?.name ?? "…",
    name: planNameOf(v, w) || "…",
    mode: t(`vmware.mode.${v.mode}`),
  };
};

export function vmwareSpec(
  t: TFunction,
  host: FlowHost,
  perms: Pick<Permissions, "has" | "reads">,
  deps: VmwareDeps,
): ComposerSpec<
  WizardForm,
  CreateMigrationRequest,
  VmwareWorld,
  CreateMigrationRequest,
  VmwareCheck
> {
  return {
    id: "migration-vmware",
    opens: true,
    title: () => t("migrations.wizard.title"),
    initial: () => (host.kept as WizardForm | undefined) ?? emptyWizard(),
    cols: 2,
    panels: [
      sourcePanel(t, sourceOf("vmware")!, host, perms),
      {
        id: "connection",
        title: t("vmware.wizard.connection"),
        required: true,
        wide: true,
        at: { col: 1, row: 2 },
        summary: (v, ctx) => {
          const s = ctx.world.sources.find((x) => x.id === v.source);
          return s ? `${s.name} · ${s.spec.host}` : "";
        },
        auto: (v, ctx) =>
          ctx.world.sources.length === 1 && v.source === ctx.world.sources[0]!.id
            ? t("composer.why.onlyOne")
            : null,
        picker: (p) => <ConnectionPicker {...p} deps={deps} />,
      },
      {
        id: "vms",
        title: t("vmware.wizard.step.vms"),
        required: true,
        wide: "xl",
        at: { col: 2, row: 2 },
        visible: (v) => v.source !== "",
        summary: (v, ctx) => {
          const names = chosenOf(v, ctx.world).map((vm) => vm.name);
          return v.selected.length === 0
            ? ""
            : t("migrateCreate.vmware.vms", {
                count: v.selected.length,
                names: names.slice(0, 3).join(", ") + (names.length > 3 ? ", …" : ""),
              });
        },
        picker: (p) => <VmsPicker {...p} deps={deps} />,
      },
      {
        id: "networks",
        title: t("vmware.mapping.networks"),
        wide: true,
        at: { col: 1, row: 3 },
        visible: (v, ctx) => usedNetworks(chosenOf(v, ctx.world)).length > 0,
        summary: (v, ctx) => {
          const used = usedNetworks(chosenOf(v, ctx.world));
          const mapped = used.filter((n) => v.networks[n]);
          return t("migrateCreate.vmware.networks", { count: mapped.length, total: used.length });
        },
        filled: () => true,
        picker: (p) => <NetworksPicker {...p} />,
      },
      {
        id: "storage",
        title: t("vmware.mapping.datastores"),
        required: true,
        wide: true,
        at: { col: 2, row: 3 },
        visible: (v, ctx) => usedDatastores(chosenOf(v, ctx.world)).length > 0,
        summary: (v, ctx) => {
          const used = usedDatastores(chosenOf(v, ctx.world));
          if (used.some((ds) => !v.datastores[ds]) && !v.defaultPool) {
            return "";
          }
          const pools = [...new Set(used.map((ds) => v.datastores[ds] || v.defaultPool))];
          return pools.join(", ");
        },
        picker: (p) => <StoragePicker {...p} />,
      },
      {
        id: "options",
        title: t("migrateCreate.vmware.options"),
        wide: true,
        at: { col: 1, row: 4 },
        summary: (v, ctx) =>
          [
            v.folder
              ? (ctx.world.folders.find((f) => f.id === v.folder)?.path ?? v.folder)
              : t("folders.root"),
            v.node
              ? (ctx.world.nodes.find((n) => n.id === v.node)?.name ?? v.node)
              : t("vmware.mapping.autoNode"),
            t(v.devices === "auto" ? "vmware.mapping.devicesAuto" : "vmware.mapping.devicesFixed"),
          ].join(" · "),
        filled: () => true,
        picker: (p) => <OptionsPicker {...p} />,
      },
      {
        id: "name",
        title: t("vmware.wizard.planName"),
        required: true,
        at: { col: 2, row: 4 },
        summary: (v, ctx) => planNameOf(v, ctx.world),
        auto: (v, ctx) =>
          v.name === "" && planNameOf(v, ctx.world) ? t("migrateCreate.vmware.why.name") : null,
        picker: (p) => <NamePicker {...p} />,
      },
      {
        id: "policy",
        title: t("vmware.wizard.step.policy"),
        wide: true,
        at: { col: 1, row: 5 },
        summary: (v) =>
          [
            t(`vmware.mode.${v.mode}`),
            t("migrateCreate.vmware.parallel", { count: Number(v.maxParallel) || 0 }),
            v.cutoverAt
              ? new Date(v.cutoverAt).toLocaleString()
              : t("migrateCreate.vmware.manualCutover"),
          ].join(" · "),
        filled: () => true,
        picker: (p) => <PolicyPicker {...p} />,
      },
      {
        id: "check",
        title: t("vmware.wizard.step.check"),
        wide: "xl",
        at: { col: 2, row: 5 },
        visible: (v) => v.selected.length > 0,
        summary: (_v, ctx) =>
          ctx.world.preflight
            ? t("vmware.preflight.summary", levelCounts(ctx.world.preflight))
            : "",
        filled: () => true,
        picker: (p) => <CheckPicker {...p} deps={deps} />,
      },
    ],
    problems: (v, ctx) => vmwareProblems(v, ctx.world),
    request: (v, ctx) => vmwareRequest(v, ctx.world),
    serverCheck: {
      body: (v, ctx) => (v.source && v.selected.length > 0 ? vmwareRequest(v, ctx.world) : null),
      run: (body) => deps.check(body),
      problems: (r) => [
        {
          at: "check",
          key: "migrateCreate.vmware.draftMade",
          values: { name: r.draft.name },
          level: "warn",
          source: "server",
        },
        ...r.vms
          .filter((vm) => vm.level !== "ok")
          .map((vm): Problem => ({
            at: "check",
            key:
              vm.level === "blocked"
                ? "migrateCreate.vmware.blocked"
                : "migrateCreate.vmware.warned",
            values: {
              name: vm.name,
              why: vm.problems.map((x) => x.message).join(" ") || "—",
            },
            level: "warn",
            source: "server",
          })),
      ],
    },
    submit: (body) => deps.start(body),
    sentence: (v, ctx) => t("migrateCreate.vmware.sentence", sentencePart(t, v, ctx.world)),
  };
}
