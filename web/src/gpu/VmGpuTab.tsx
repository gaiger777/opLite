import { useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { useVmCan } from "@/auth/usePermissions";
import { RangePicker } from "@/charts/RangePicker";
import { useTimeRange } from "@/charts/useTimeRange";
import { Section } from "@/components/Section";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useVmGpuHistory } from "@/gpu/api";
import { GpuCharts, VM_GPU_CHARTS } from "@/gpu/GpuCharts";
import { GpuRequestDialog } from "@/gpu/GpuRequestDialog";
import { instanceText, isPassthrough } from "@/gpu/model";
import { errorMessage } from "@/i18n/errors";

/**
 * VM 상세 "GPU" 탭(설계 §10.5 — VM이 GPU를 청하거나 쓸 때만 탭이 있다): 청구(풀·프로필·개수·고정 장치), 켠 노드의 할당
 * (풀·프로필·노드·장치·인스턴스), 차트(vGPU·MIG는 호스트 NVML). passthrough는 호스트가 보지 못하므로 게스트 지표가 꺼져 있으면
 * "호스트에서 보이지 않음 — 게스트 지표 켜기"와 스위치(VM 설정 권한이 있을 때만)를 보인다. 청구가 하나 이하이고 VM 설정·
 * `gpu.use` 권한이 있으면 청구를 고친다(CLI로 만든 여러 청구는 잃지 않게 고치지 않는다).
 */
export function VmGpuTab({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const can = useVmCan(vm);
  const nodes = useList("node");
  const [range, setRange] = useTimeRange();
  const [editing, setEditing] = useState(false);
  const requests = vm.spec.gpus ?? [];
  const assignments = vm.status.gpus ?? [];
  const passthrough = assignments.length > 0 && assignments.every(isPassthrough);
  const guest = !!vm.spec.gpu_guest_metrics;
  // passthrough만 쓰고 게스트 지표가 꺼져 있으면 보일 값이 없다(묻지 않는다)
  const charts = assignments.length > 0 && (!passthrough || guest);
  const history = useVmGpuHistory(vm.id, range, charts);
  const nodeName = (id: string) =>
    nodes.data?.find((n) => n.id === id || n.name === id)?.name ?? id;

  return (
    <div className="flex flex-col gap-6 pt-2">
      <Section
        title={t("gpu.vm.requests")}
        description={t(`gpu.vm.policy.${vm.spec.gpu_policy ?? "block"}`)}
        actions={
          requests.length <= 1 &&
          can("vm.config") &&
          can("gpu.use") && (
            <Button
              variant="outline"
              size="sm"
              aria-label={t("gpu.vm.edit.title")}
              onClick={() => setEditing(true)}
            >
              {t("gpu.vm.edit.button")}
            </Button>
          )
        }
      >
        {requests.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("gpu.vm.noRequests")}</p>
        ) : (
          <ul
            aria-label={t("gpu.vm.requests")}
            className="flex flex-col divide-y rounded-lg border"
          >
            {requests.map((r, n) => (
              <li
                key={`${r.pool}-${r.profile ?? ""}-${n}`}
                className="flex min-w-0 flex-col gap-0.5 px-4 py-2.5 text-sm"
              >
                <span className="font-medium break-words">
                  {t("gpu.vm.request", {
                    pool: r.pool,
                    profile: r.profile ?? t("gpu.pool.wholeDevice"),
                    count: r.count,
                  })}
                </span>
                <span className="text-xs break-all text-muted-foreground">
                  {t("gpu.vm.device")}: {r.device ?? t("gpu.vm.auto")}
                </span>
              </li>
            ))}
          </ul>
        )}
        {editing && <GpuRequestDialog vm={vm} onClose={() => setEditing(false)} />}
      </Section>
      <Section title={t("gpu.vm.assignments")}>
        {assignments.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("gpu.vm.noAssignments")}</p>
        ) : (
          <ul
            aria-label={t("gpu.vm.assignments")}
            className="flex flex-col divide-y rounded-lg border"
          >
            {assignments.map((a, n) => (
              <li
                key={`${a.node}-${a.address}-${n}`}
                className="flex min-w-0 flex-col gap-0.5 px-4 py-2.5 text-sm"
              >
                <span className="font-medium break-words">
                  {a.pool} · {a.profile ?? t("gpu.pool.wholeDevice")}
                </span>
                <span className="text-xs break-all text-muted-foreground">
                  {t("gpu.vm.where", { node: nodeName(a.node), address: a.address })}
                  {(a.vgpu || a.mig) && ` · ${instanceText(a)}`}
                </span>
              </li>
            ))}
          </ul>
        )}
      </Section>
      <section aria-labelledby="vm-gpu-metrics" className="flex flex-col gap-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 id="vm-gpu-metrics" className="font-medium">
            {t("gpu.vm.metrics")}
          </h2>
          {charts && <RangePicker value={range} onChange={setRange} />}
        </div>
        {passthrough && <GuestMetrics vm={vm} on={guest} canEdit={can("vm.config")} />}
        {charts ? (
          <GpuCharts specs={VM_GPU_CHARTS} series={history.data} range={range} query={history} />
        ) : (
          !passthrough && <p className="text-sm text-muted-foreground">{t("gpu.vm.noMetrics")}</p>
        )}
      </section>
    </div>
  );
}

/** passthrough의 게스트 지표 줄: 꺼져 있으면 "호스트에서 보이지 않음", 고칠 수 있으면 켜고 끄는 스위치 */
function GuestMetrics({ vm, on, canEdit }: { vm: Vm; on: boolean; canEdit: boolean }) {
  const { t } = useTranslation();
  const [busy, setBusy] = useState(false);
  async function toggle(next: boolean) {
    setBusy(true);
    try {
      await call(
        api.PUT("/vms/{key}", {
          params: { path: { key: vm.id }, header: { "If-Match": vm.revision } },
          body: { labels: vm.labels, spec: { ...vm.spec, gpu_guest_metrics: next } },
        }),
      );
      toast.success(t(next ? "gpu.vm.guestOn" : "gpu.vm.guestOff", { name: vm.name }));
    } catch (err) {
      toast.error(errorMessage(t, err));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="flex flex-col gap-2 rounded-lg border px-4 py-3 text-sm">
      {!on && <p className="font-medium">{t("gpu.vm.hostBlind")}</p>}
      <p className="text-muted-foreground">{t("gpu.vm.guestHint")}</p>
      {canEdit && (
        <label className="flex items-center gap-2">
          <Switch checked={on} disabled={busy} onCheckedChange={(next) => void toggle(next)} />
          {t("gpu.vm.guestMetrics")}
        </label>
      )}
    </div>
  );
}
