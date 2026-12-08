// VM 만들기의 GPU 칸(계획 94-8b, 설계 §6·§7·§8.3·§9 — 마법사 GPU 단계와 빌더 GPU 부품을 한 칸으로): 구성도 선 아래 칸을 누르면
// 고르기 창이 풀 → 프로필 → 개수 → 자동/수동(노드·장치) 차례로 묻고, 노드 그룹·이동 정책·게스트 지표를 덧붙이며, 끝에 자리
// 미리 보기 한 줄(`POST /simulate` — 이 VM 하나를 놓아 봄)을 보인다. GPU를 알린 노드가 있는 클러스터에서만 이 조각을 받고
// (`Chassis`), 풀이 없거나 이 폴더에 `gpu.use`가 없으면 칸을 그리지 않는다.
import { useQuery } from "@tanstack/react-query";
import { Microchip } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { Folder } from "@/api/types";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Panel, ValueButton } from "@/composer/Panel";
import { useGpuPools, useGpuRows, useNodeGroups } from "@/gpu/use/api";
import {
  canUseGpu,
  type GpuDraft,
  type GpuPool,
  MAX_COUNT,
  NO_GPU,
  POLICIES,
  poolAllowed,
  poolDevices,
  previewOf,
  profilesOf,
  simulateBody,
  wantsGpu,
} from "@/gpu/use/model";
import { useDebounced } from "@/lib/useDebounced";
import { errorMessage } from "@/i18n/errors";
import { cn } from "@/lib/utils";
import { useBuilder } from "@/vmBuilder/context";
import { Picker } from "@/vmBuilder/Picker";

/** 칸 id(고르기 창 열림·초점 제목 `vb-gpu`) */
const SLOT = "gpu";
/** 자리 미리 보기를 묻기 전 기다리는 시간(ms) — 고르는 동안 묻지 않게 */
const PREVIEW_DELAY_MS = 400;

/** 폴더와 그 조상 id(풀 `allowed_folders`는 조상도 담는다 — 서버 `check_gpu_use`) */
function ancestors(folders: readonly Folder[], id: string): string[] {
  const byId = new Map(folders.map((f) => [f.id, f]));
  const out: string[] = [];
  for (
    let at = byId.get(id);
    at && !out.includes(at.id);
    at = at.spec.parent ? byId.get(at.spec.parent) : undefined
  ) {
    out.push(at.id);
  }
  return out;
}

/** 이 VM이 쓸 수 있는 풀(켜졌고 폴더가 허용됨) */
function usePools() {
  const b = useBuilder();
  const folder = b.s.values.folder;
  const allowed = canUseGpu(b.ctx.perms, folder);
  const pools = useGpuPools(allowed);
  const list = (pools.data ?? []).filter((p) =>
    poolAllowed(p, folder, (f) => ancestors(b.ctx.folders, f)),
  );
  return { allowed, pools, list };
}

/** 구성도의 GPU 칸. 쓸 풀이 없거나 권한이 없으면 그리지 않는다. */
export function GpuSlot() {
  const { t } = useTranslation();
  const b = useBuilder();
  const { allowed, pools, list } = usePools();
  const d = b.s.gpu;
  // 고른 풀이 사라졌거나(지움·폴더를 바꿈) 권한이 없어도 칸은 남긴다 — 고른 것을 뺄 수 있게
  if (!wantsGpu(d) && (!allowed || !pools.data || list.length === 0)) {
    return null;
  }
  const label = t("gpuUse.slot");
  const node = b.ctx.nodes?.find((n) => n.id === b.s.values.node)?.name ?? b.s.values.node;
  const value = wantsGpu(d)
    ? `${d.profile || d.pool}${d.count > 1 ? ` × ${d.count}` : ""}`
    : t("gpuUse.none");
  const sub = wantsGpu(d)
    ? d.device
      ? t("gpuUse.pinned", { node, device: d.device })
      : d.nodeGroup
        ? t("gpuUse.inGroup", { group: d.nodeGroup })
        : t("gpuUse.autoShort")
    : t("gpuUse.emptyHint");
  const open = b.selected === SLOT;
  return (
    <Panel
      label={label}
      headingId={`vb-${SLOT}`}
      icon={<Microchip aria-hidden className="size-3.5" />}
      problems={[]}
      text={() => ""}
      open={open}
      flash={b.flashing === SLOT}
      data-vb={SLOT}
    >
      <Picker
        id={SLOT}
        title={label}
        wide
        trigger={
          <ValueButton label={`${label}: ${value} · ${sub}`} empty={!wantsGpu(d)} disabled={b.busy}>
            <span
              className={cn(
                "truncate text-sm",
                wantsGpu(d) ? "font-medium" : "text-muted-foreground",
              )}
            >
              {value}
            </span>
            <span className="truncate text-xs text-muted-foreground">{sub}</span>
          </ValueButton>
        }
      >
        <GpuPicker pools={list} />
      </Picker>
    </Panel>
  );
}

/** 고르기 창: 풀 → 프로필 → 개수 → 자동/수동 → 그룹·정책·게스트 지표 → 자리 미리 보기 */
function GpuPicker({ pools }: { pools: GpuPool[] }) {
  const { t } = useTranslation();
  const b = useBuilder();
  const id = useId();
  const d = b.s.gpu ?? NO_GPU;
  const pool = pools.find((p) => p.name === d.pool);
  const readsCluster = b.ctx.perms.has("cluster.read");
  const groups = useNodeGroups(readsCluster);
  // 수동 고르기는 GPU 표(`GET /gpus`, 루트 `cluster.read`)를 읽을 수 있을 때만. 장치를 고르기 전에도 수동 쪽을 보인다.
  const [manual, setManual] = useState(d.device !== "");
  const rows = useGpuRows(readsCluster && manual);
  const put = (patch: Partial<GpuDraft>, node?: string) => {
    const next = { ...d, ...patch };
    b.set({
      ...b.s,
      gpu: next.pool === "" ? undefined : next,
      ...(node !== undefined && { values: { ...b.s.values, node } }),
    });
    b.flash(SLOT);
  };
  const pickPool = (name: string) => {
    const p = pools.find((x) => x.name === name);
    const first = p ? profilesOf(p).find((x) => x.profile !== "") : undefined;
    // 풀을 바꾸면 그 풀에 맞지 않는 프로필·장치를 비운다(다른 칸은 그대로)
    put({ pool: name, profile: first?.profile ?? "", device: "", count: 1 });
  };
  const profiles = pool ? profilesOf(pool) : [];
  const devices = poolDevices(rows.data ?? [], d.pool);
  const policyHint = d.policy === "" ? "" : t(`gpuUse.policyHint.${d.policy}`);
  return (
    <div className="flex flex-col gap-3" data-autofocus-first="">
      <Field id={`${id}-pool`} label={t("gpuUse.pool")}>
        <NativeSelect id={`${id}-pool`} value={d.pool} onChange={(e) => pickPool(e.target.value)}>
          <NativeSelectOption value="">{t("gpuUse.noPool")}</NativeSelectOption>
          {pools.map((p) => (
            <NativeSelectOption key={p.id} value={p.name}>
              {`${p.name} (${t(`gpuUse.mode.${p.spec.mode}`)})`}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </Field>
      {pool && (
        <>
          {pool.spec.mode !== "passthrough" && (
            <Field id={`${id}-profile`} label={t("gpuUse.profile")}>
              <NativeSelect
                id={`${id}-profile`}
                value={d.profile}
                onChange={(e) => put({ profile: e.target.value })}
              >
                {profiles.map((p) => (
                  <NativeSelectOption key={p.profile} value={p.profile}>
                    {p.total === undefined
                      ? p.profile
                      : t("gpuUse.profileFree", {
                          name: p.profile,
                          free: Math.max(0, p.total - (p.used ?? 0)),
                          total: p.total,
                        })}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
          )}
          {pool.spec.mode === "passthrough" && profiles[0]?.total !== undefined && (
            <p className="vb-hint">
              {t("gpuUse.devicesFree", {
                free: Math.max(0, profiles[0].total - (profiles[0].used ?? 0)),
                total: profiles[0].total,
              })}
            </p>
          )}
          <Field id={`${id}-count`} label={t("gpuUse.count")}>
            <NativeSelect
              id={`${id}-count`}
              value={String(d.count)}
              onChange={(e) => put({ count: Number(e.target.value) })}
            >
              {Array.from({ length: MAX_COUNT }, (_, i) => i + 1).map((n) => (
                <NativeSelectOption key={n} value={String(n)}>
                  {String(n)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Field>
          <fieldset className="flex flex-col gap-1.5">
            <legend className="mb-1.5 text-sm font-medium">{t("gpuUse.where")}</legend>
            <Radio
              name={`${id}-where`}
              label={t("gpuUse.auto")}
              checked={!manual}
              onChange={() => {
                setManual(false);
                put({ device: "" });
              }}
            />
            {readsCluster && (
              <Radio
                name={`${id}-where`}
                label={t("gpuUse.manual")}
                checked={manual}
                onChange={() => {
                  // 표가 이미 있으면 첫 빈 장치를 고른다(없으면 표가 온 뒤 고른다)
                  setManual(true);
                  const first = devices.find((r) => r.free);
                  if (first) {
                    put({ device: first.device.address }, first.node);
                  }
                }}
              />
            )}
          </fieldset>
          {manual && (
            <Field id={`${id}-device`} label={t("gpuUse.device")}>
              {rows.isError ? (
                <p className="text-sm text-destructive">{errorMessage(t, rows.error)}</p>
              ) : !rows.data ? (
                <p className="vb-hint">{t("common.loading")}</p>
              ) : devices.length === 0 ? (
                <p className="vb-hint">{t("gpuUse.noDevices")}</p>
              ) : (
                <NativeSelect
                  id={`${id}-device`}
                  value={d.device === "" ? "/" : `${b.s.values.node}/${d.device}`}
                  onChange={(e) => {
                    const [node = "", device = ""] = e.target.value.split("/");
                    put({ device }, device === "" ? undefined : node);
                  }}
                >
                  {d.device === "" && (
                    <NativeSelectOption value="/">{t("gpuUse.pickDevice")}</NativeSelectOption>
                  )}
                  {devices.map((r) => (
                    <NativeSelectOption
                      key={`${r.node}/${r.device.address}`}
                      value={`${r.node}/${r.device.address}`}
                    >
                      {[
                        r.node_name,
                        r.device.address,
                        r.device.model || r.device.device_id,
                        r.free
                          ? t("gpuUse.deviceFree")
                          : t("gpuUse.deviceUsed", {
                              vms: (r.uses ?? []).map((u) => u.vm_name).join(", "),
                            }),
                      ].join(" · ")}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          )}
          {readsCluster && (groups.data?.length ?? 0) > 0 && (
            <Field id={`${id}-group`} label={t("gpuUse.group")}>
              <NativeSelect
                id={`${id}-group`}
                value={d.nodeGroup}
                onChange={(e) => put({ nodeGroup: e.target.value })}
              >
                <NativeSelectOption value="">{t("gpuUse.anyGroup")}</NativeSelectOption>
                {(groups.data ?? []).map((g) => (
                  <NativeSelectOption key={g.id} value={g.name}>
                    {g.name}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
              {d.nodeGroup !== "" && (
                <Check
                  id={`${id}-soft`}
                  label={t("gpuUse.soft")}
                  checked={d.groupMode === "soft"}
                  onChange={(on) => put({ groupMode: on ? "soft" : "hard" })}
                />
              )}
            </Field>
          )}
          <Field id={`${id}-policy`} label={t("gpuUse.policy")} hint={policyHint}>
            <NativeSelect
              id={`${id}-policy`}
              value={d.policy}
              aria-describedby={policyHint ? `${id}-policy-hint` : undefined}
              onChange={(e) => put({ policy: e.target.value as GpuDraft["policy"] })}
            >
              <NativeSelectOption value="">{t("gpuUse.policyDefault")}</NativeSelectOption>
              {POLICIES.map((p) => (
                <NativeSelectOption key={p} value={p}>
                  {t(`gpuUse.policyName.${p}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Field>
          {pool.spec.mode === "passthrough" && (
            <Check
              id={`${id}-guest`}
              label={t("gpuUse.guestMetrics")}
              checked={d.guestMetrics}
              onChange={(on) => put({ guestMetrics: on })}
            />
          )}
          <p className="vb-hint">{t("gpuUse.memoryPinned")}</p>
          {!manual && readsCluster && <PreviewLine draft={d} />}
        </>
      )}
      <Button type="button" size="sm" className="self-end" onClick={() => b.select(null)}>
        {t("gpuUse.done")}
      </Button>
    </div>
  );
}

/** 자리 미리 보기 한 줄: 이 VM 하나를 놓아 본다(`POST /simulate`, 루트 `cluster.read`) */
function PreviewLine({ draft }: { draft: GpuDraft }) {
  const { t } = useTranslation();
  const b = useBuilder();
  const v = b.s.values;
  const vcpus = v.sockets * (Number(v.cores) || 1);
  const memory = Number(v.memory) || 1;
  const body = useDebounced(JSON.stringify(simulateBody(draft, vcpus, memory)), PREVIEW_DELAY_MS);
  const preview = useQuery({
    queryKey: ["gpu-simulate", body],
    queryFn: () =>
      call(api.POST("/simulate", { body: JSON.parse(body) as ReturnType<typeof simulateBody> })),
    select: previewOf,
    retry: false,
    staleTime: 10_000,
  });
  const p = preview.data;
  return (
    <p role="status" className="text-sm" data-level={p && "refused" in p ? "warn" : undefined}>
      {preview.isError
        ? t("gpuUse.preview.failed", { error: errorMessage(t, preview.error) })
        : !preview.isSuccess
          ? t("gpuUse.preview.checking")
          : !p
            ? t("gpuUse.preview.unknown")
            : "node" in p
              ? t("gpuUse.preview.fits", { node: p.node })
              : t("gpuUse.preview.refused", { reason: p.refused })}
    </p>
  );
}

function Field({
  id,
  label,
  hint,
  children,
}: {
  id: string;
  label: string;
  hint?: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      {children}
      {hint && (
        <p id={`${id}-hint`} className="vb-hint">
          {hint}
        </p>
      )}
    </div>
  );
}

function Radio({
  name,
  label,
  checked,
  onChange,
}: {
  name: string;
  label: string;
  checked: boolean;
  onChange(): void;
}) {
  return (
    <label className="flex items-start gap-2 text-sm">
      <input
        type="radio"
        name={name}
        checked={checked}
        onChange={onChange}
        className="mt-0.5 size-4 accent-[var(--brand)]"
      />
      <span>{label}</span>
    </label>
  );
}

function Check({
  id,
  label,
  checked,
  onChange,
}: {
  id: string;
  label: string;
  checked: boolean;
  onChange(on: boolean): void;
}) {
  return (
    <div className="flex items-start gap-2">
      <Checkbox id={id} checked={checked} onCheckedChange={(c) => onChange(c === true)} />
      <Label htmlFor={id} className="leading-snug">
        {label}
      </Label>
    </div>
  );
}
