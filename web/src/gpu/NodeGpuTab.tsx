import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { putResource } from "@/api/optimistic";
import type { Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { RangePicker } from "@/charts/RangePicker";
import type { Range } from "@/charts/metrics";
import { useTimeRange } from "@/charts/useTimeRange";
import { CopyButton } from "@/components/CopyButton";
import { FormDialog } from "@/components/FormDialog";
import { ListPending } from "@/components/ListPending";
import { useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import {
  type CheckLine,
  GPUS_KEY,
  type GpuDevice,
  type GpuRow,
  type NodeGpuConfig,
  useGpuCheck,
  useGpuHistory,
  useGpus,
} from "@/gpu/api";
import { GPU_CHARTS, GpuCharts } from "@/gpu/GpuCharts";
import { MigLayout } from "@/gpu/MigLayout";
import { deviceName, isNpu, isPhysical } from "@/gpu/model";
import { formatMib } from "@/lib/format";

const TONE: Record<CheckLine["state"], StatusTone> = {
  ok: "success",
  warn: "warning",
  fail: "danger",
};

/**
 * 노드 상세 "GPU" 탭(설계 §10.5 — 노드가 GPU를 알릴 때만 탭이 있다): 호스트 준비(IOMMU·vfio·NVIDIA), 준비 점검 표(고칠 명령은
 * 복사), 장치마다 사실·MIG 배치 그림·vGPU 형식 자리·차트 넷(사용률·메모리·온도·전력). `cluster.admin`은 노드 GPU 설정
 * (제외 장치·SR-IOV VF 수)을 바꾼다.
 */
export function NodeGpuTab({ node }: { node: Node }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const admin = perms.has("cluster.admin");
  const [range, setRange] = useTimeRange();
  const gpus = useGpus();
  const opener = useOpener();
  const [editing, setEditing] = useState(false);
  const host = node.status.gpus;
  const devices = (host?.devices ?? []).filter(isPhysical);
  const [params, setParams] = useSearchParams();
  const device = devices.find((d) => d.address === params.get("gpu")) ?? devices[0];
  const pick = (address: string) =>
    setParams(
      (p) => {
        p.set("gpu", address);
        return p;
      },
      { replace: true },
    );
  const rowOf = (address: string) =>
    gpus.data?.find((r) => r.node === node.id && r.device.address === address);

  return (
    <div className="flex flex-col gap-6 pt-2">
      <section aria-labelledby="node-gpu" className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="node-gpu" className="font-medium">
            {t("gpu.node.title")}
          </h2>
          {admin && host && (
            <Button
              variant="outline"
              size="sm"
              onClick={(e) => opener.from(e.currentTarget, () => setEditing(true))}
            >
              {t("gpu.node.config")}
            </Button>
          )}
        </div>
        {host ? (
          <dl className="grid grid-cols-1 gap-x-6 gap-y-1.5 rounded-xl border bg-card px-4 py-3 text-sm sm:grid-cols-2">
            <Fact label={t("gpu.node.iommu")}>
              {host.iommu.enabled ? t("gpu.on") : t("gpu.off")}
              {host.iommu.enabled && !host.iommu.interrupt_remapping && (
                <span className="text-warning-fg"> · {t("gpu.node.noRemapping")}</span>
              )}
            </Fact>
            <Fact label={t("gpu.node.vfio")}>{host.vfio ? t("gpu.on") : t("gpu.off")}</Fact>
            {host.nvidia && (
              <>
                <Fact label={t("gpu.node.nvidia")}>{host.nvidia.driver}</Fact>
                <Fact label={t("gpu.node.vgpuManager")}>
                  {host.nvidia.vgpu_manager ? t("gpu.on") : t("gpu.off")}
                  {" · "}
                  {t("gpu.node.nvml")} {host.nvidia.nvml ? t("gpu.on") : t("gpu.off")}
                </Fact>
              </>
            )}
            {(host.nvswitches?.length ?? 0) > 0 && (
              <Fact label={t("gpu.node.nvswitches")}>
                {t("gpu.node.nvswitchCount", { count: host.nvswitches?.length ?? 0 })}
              </Fact>
            )}
            {host.error && <p className="break-words text-danger-fg sm:col-span-2">{host.error}</p>}
          </dl>
        ) : (
          <p className="text-sm text-muted-foreground">{t("gpu.node.none")}</p>
        )}
      </section>
      <CheckTable node={node} />
      {devices.length > 0 && (
        <section aria-labelledby="node-gpu-devices" className="flex flex-col gap-4">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h2 id="node-gpu-devices" className="font-medium">
              {t("gpu.node.devices")}
            </h2>
            <RangePicker value={range} onChange={setRange} />
          </div>
          {devices.length > 1 && (
            // 장치는 하나씩 본다(GPU 여덟 장이면 차트가 서른둘 — 고른 장치만 기록을 묻는다)
            <div className="flex min-w-0 flex-col gap-1.5 sm:max-w-md">
              <Label htmlFor="node-gpu-device">{t("gpu.node.device")}</Label>
              <NativeSelect
                id="node-gpu-device"
                value={device!.address}
                onChange={(e) => pick(e.target.value)}
              >
                {devices.map((d) => (
                  <NativeSelectOption key={d.address} value={d.address}>
                    {`${d.address} · ${deviceName(d)}`}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </div>
          )}
          <DeviceSection
            key={device!.address}
            node={node}
            device={device!}
            row={rowOf(device!.address)}
            vfs={(host?.devices ?? []).filter((d) => d.vf_of === device!.address).length}
            range={range}
          />
        </section>
      )}
      {editing && host && (
        <GpuConfigDialog node={node} onClose={() => setEditing(false)} opener={opener.ref} />
      )}
    </div>
  );
}

function Fact({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex min-w-0 flex-wrap gap-x-2">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0 break-words">{children}</dd>
    </div>
  );
}

/** 준비 점검 표(`GET /nodes/{key}/gpu-check`): 줄마다 상태·항목·까닭, 고칠 명령은 복사 단추와 함께 */
function CheckTable({ node }: { node: Node }) {
  const { t } = useTranslation();
  const check = useGpuCheck(node.id);
  return (
    <Section title={t("gpu.check.title")} description={t("gpu.check.hint")}>
      {!check.data ? (
        <ListPending error={check.error} />
      ) : check.data.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("gpu.check.empty")}</p>
      ) : (
        <ul aria-label={t("gpu.check.title")} className="flex flex-col divide-y rounded-lg border">
          {check.data.map((line, i) => (
            <li key={`${line.item}-${i}`} className="flex min-w-0 flex-col gap-1.5 px-4 py-2.5">
              <div className="flex min-w-0 flex-wrap items-center gap-2 text-sm">
                <StatusChip tone={TONE[line.state]}>
                  {t(`gpu.check.state.${line.state}`)}
                </StatusChip>
                <span className="font-medium break-all">{line.item}</span>
                <span className="min-w-0 break-words text-muted-foreground">{line.detail}</span>
              </div>
              {line.fix && (
                <div className="flex min-w-0 items-center gap-2">
                  <code className="min-w-0 flex-1 rounded bg-muted px-2 py-1 font-mono text-xs break-all">
                    {line.fix}
                  </code>
                  <CopyButton text={line.fix} label={t("gpu.check.copyFix", { item: line.item })} />
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
    </Section>
  );
}

/** 장치 하나: 사실 한 줄, MIG 배치·vGPU 형식 자리, 차트 넷 */
function DeviceSection({
  node,
  device,
  row,
  vfs,
  range,
}: {
  node: Node;
  device: GpuDevice;
  row: GpuRow | undefined;
  vfs: number;
  range: Range;
}) {
  const { t } = useTranslation();
  const history = useGpuHistory(node.id, device.address, range);
  const facts = [
    isNpu(device) && t("gpu.kind.npu"),
    device.driver && t("gpu.device.driver", { driver: device.driver }),
    row?.pool ? t("gpu.device.pool", { pool: row.pool }) : t("gpu.device.noPool"),
    device.memory_mib !== undefined && formatMib(device.memory_mib),
    device.numa_node !== undefined && t("gpu.device.numa", { n: device.numa_node }),
    t(`gpu.isolation.${device.isolation.state}`),
    device.vfs &&
      device.vfs.total > 0 &&
      t("gpu.device.vfs", { enabled: vfs || device.vfs.enabled, total: device.vfs.total }),
    device.boot_vga && t("gpu.device.bootVga"),
  ].filter(Boolean);
  const usedByType = (typeId: string, name: string) =>
    (row?.uses ?? []).filter(
      (u) => u.assignment.vgpu?.type_id === typeId || u.assignment.vgpu?.type_id === name,
    ).length;
  return (
    <Section
      level={3}
      title={`${deviceName(device)} · ${device.address}`}
      description={facts.join(" · ")}
    >
      <div className="flex flex-col gap-4">
        {device.isolation.state === "shared" && (
          <p className="text-sm break-words text-warning-fg">
            {t("gpu.isolation.sharedWith", { others: device.isolation.others.join(", ") })}
          </p>
        )}
        {device.mig?.enabled && (
          <div className="flex flex-col gap-1.5">
            <span className="text-sm font-medium">{t("gpu.mig.title")}</span>
            <MigLayout
              layout={device.mig.instances ?? []}
              label={`${deviceName(device)} ${device.address}`}
            />
            {(device.mig.layout_pending || device.mig.reset_required) && (
              <p className="text-xs text-warning-fg">
                {device.mig.reset_required
                  ? t("gpu.mig.resetRequired")
                  : t("gpu.mig.layoutPending")}
              </p>
            )}
          </div>
        )}
        {(device.vgpu_types?.length ?? 0) > 0 && (
          <div className="flex flex-col gap-1.5">
            <span className="text-sm font-medium">{t("gpu.vgpu.title")}</span>
            <ul className="grid grid-cols-1 gap-1.5 sm:grid-cols-2 xl:grid-cols-3">
              {device.vgpu_types!.map((type) => (
                <li
                  key={type.id}
                  className="flex min-w-0 items-center justify-between gap-2 rounded-md border px-3 py-1.5 text-sm"
                >
                  <span className="min-w-0 truncate font-mono text-xs">
                    {type.name}
                    {device.current_vgpu_type === type.name && ` · ${t("gpu.vgpu.current")}`}
                  </span>
                  <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                    {t("gpu.vgpu.slots", {
                      used: usedByType(type.id, type.name),
                      total: type.max_instances,
                      memory: formatMib(type.framebuffer_mib),
                    })}
                  </span>
                </li>
              ))}
            </ul>
          </div>
        )}
        <GpuCharts specs={GPU_CHARTS} series={history.data} range={range} query={history} />
      </div>
    </Section>
  );
}

/**
 * 노드 GPU 설정(`PUT /nodes/{key}`의 `spec.gpu` — 설계 §5.4): GPU로 쓰지 않을 장치(호스트 화면 `boot_vga` 따위)와 SR-IOV
 * VF 수. 모두 비우면 `{}`(지움)를 보낸다.
 */
function GpuConfigDialog({
  node,
  opener,
  onClose,
}: {
  node: Node;
  opener: React.RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const devices = (node.status.gpus?.devices ?? []).filter(isPhysical);
  const [exclude, setExclude] = useState<string[]>(node.spec.gpu?.exclude ?? []);
  const [vfs, setVfs] = useState<Record<string, string>>(() =>
    Object.fromEntries(
      Object.entries(node.spec.gpu?.vfs ?? {}).map(([address, n]) => [address, String(n)]),
    ),
  );
  const [error, setError] = useState<string | null>(null);

  async function submit() {
    const counts: Record<string, number> = {};
    for (const [address, text] of Object.entries(vfs)) {
      if (text.trim() === "") continue;
      const n = Number(text);
      const total = devices.find((d) => d.address === address)?.vfs?.total ?? 0;
      if (!Number.isInteger(n) || n < 0 || n > total) {
        setError(t("gpu.config.vfsInvalid", { address, total }));
        return false;
      }
      counts[address] = n;
    }
    setError(null);
    const gpu: NodeGpuConfig = {
      ...(exclude.length > 0 && { exclude }),
      ...(Object.keys(counts).length > 0 && { vfs: counts }),
    };
    const updated = await call(
      api.PUT("/nodes/{key}", {
        params: { path: { key: node.id }, header: { "If-Match": node.revision } },
        body: { labels: node.labels, spec: { ...node.spec, gpu } },
      }),
    );
    putResource(queryClient, "node", updated);
    await queryClient.invalidateQueries({ queryKey: GPUS_KEY });
    toast.success(t("gpu.config.saved", { name: node.name }));
  }

  return (
    <FormDialog
      size="lg"
      title={t("gpu.config.title", { name: node.name })}
      description={t("gpu.config.hint")}
      submitLabel={t("common.save")}
      returnFocus={opener}
      onClose={onClose}
      onSubmit={submit}
    >
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
      <fieldset className="flex min-w-0 flex-col gap-2">
        <legend className="text-sm font-medium">{t("gpu.config.exclude")}</legend>
        <p className="text-xs text-muted-foreground">{t("gpu.config.excludeHint")}</p>
        <ul className="flex flex-col gap-1.5">
          {devices.map((d) => (
            <li key={d.address}>
              <label className="flex items-center gap-2 text-sm">
                <Checkbox
                  checked={exclude.includes(d.address)}
                  onCheckedChange={(on) =>
                    setExclude(
                      on === true
                        ? [...exclude, d.address].sort()
                        : exclude.filter((a) => a !== d.address),
                    )
                  }
                />
                <span className="min-w-0 break-words">
                  {deviceName(d)} <span className="font-mono text-xs">{d.address}</span>
                  {d.boot_vga && ` · ${t("gpu.device.bootVga")}`}
                </span>
              </label>
            </li>
          ))}
        </ul>
      </fieldset>
      {devices.some((d) => (d.vfs?.total ?? 0) > 0) && (
        <fieldset className="flex min-w-0 flex-col gap-2">
          <legend className="text-sm font-medium">{t("gpu.config.vfs")}</legend>
          <p className="text-xs text-muted-foreground">{t("gpu.config.vfsHint")}</p>
          {devices
            .filter((d) => (d.vfs?.total ?? 0) > 0)
            .map((d) => (
              <label key={d.address} className="flex flex-wrap items-center gap-2 text-sm">
                <span className="min-w-0 flex-1 break-words">
                  {deviceName(d)} <span className="font-mono text-xs">{d.address}</span>
                </span>
                <Input
                  type="number"
                  min={0}
                  max={d.vfs!.total}
                  className="w-24"
                  aria-label={t("gpu.config.vfsOf", { address: d.address, total: d.vfs!.total })}
                  value={vfs[d.address] ?? ""}
                  placeholder="0"
                  onChange={(e) => setVfs({ ...vfs, [d.address]: e.target.value })}
                />
              </label>
            ))}
        </fieldset>
      )}
    </FormDialog>
  );
}
