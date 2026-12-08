// 비우기 대화상자의 GPU VM 칸(계획 94-8b, 설계 §9): GPU VM은 라이브로 옮기지 않으므로 VM마다 이동 정책(block·restart·stop —
// 없으면 기본 `block`)을 따른다. 이 노드의 GPU VM과 지금 정책을 보이고, 한 번에 같은 정책으로 바꾼다(VM마다 `PUT /vms/{key}`의
// `gpu_policy` — 읽은 revision으로). 이 노드에 GPU VM이 있을 때만 받는 조각이다(`NodeActions`).
import { useQueryClient } from "@tanstack/react-query";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { putResource } from "@/api/optimistic";
import type { Node, Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { vmGpuText, vmHasGpu } from "@/gpu/use/gate";
import { type GpuMovePolicy, POLICIES, policyOf } from "@/gpu/use/model";
import { errorMessage } from "@/i18n/errors";

/** 이 노드에서 도는(없으면 정한) GPU VM(이름 순) */
export function gpuVmsOn(node: Node, vms: readonly Vm[]): Vm[] {
  return vms
    .filter((vm) => (vm.status.node ?? vm.spec.node) === node.id && vmHasGpu(vm))
    .sort((a, b) => a.name.localeCompare(b.name));
}

export function DrainGpu({ node, vms }: { node: Node; vms: readonly Vm[] }) {
  const { t } = useTranslation();
  const id = useId();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const list = gpuVmsOn(node, vms);
  const [policy, setPolicy] = useState<GpuMovePolicy>("restart");
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState<{ ok: number; failed: string[] } | null>(null);
  if (list.length === 0) {
    return null;
  }
  const writable = list.filter((vm) => perms.has("vm.config", objectTarget("vm", vm)));
  const name = (p: GpuMovePolicy | null) =>
    p ? t(`gpuUse.policyName.${p}`) : t("gpuUse.drain.default");

  async function apply() {
    setBusy(true);
    setSaid(null);
    const failed: string[] = [];
    let ok = 0;
    // 한 VM씩(같은 노드의 VM 몇 대 — 동시에 보내 리더를 몰아치지 않게). 이미 그 정책이면 보내지 않는다.
    for (const vm of writable) {
      if (vm.spec.gpu_policy === policy) {
        ok++;
        continue;
      }
      try {
        const saved = await call(
          api.PUT("/vms/{key}", {
            params: { path: { key: vm.id }, header: { "If-Match": vm.revision } },
            body: { labels: vm.labels, spec: { ...vm.spec, gpu_policy: policy } },
          }),
        );
        putResource(queryClient, "vm", saved);
        ok++;
      } catch (err) {
        failed.push(t("gpuUse.drain.failed", { name: vm.name, error: errorMessage(t, err) }));
      }
    }
    setSaid({ ok, failed });
    setBusy(false);
  }

  return (
    <section aria-labelledby={`${id}-title`} className="flex flex-col gap-2 rounded-md border p-3">
      <h3 id={`${id}-title`} className="text-sm font-medium">
        {t("gpuUse.drain.title", { count: list.length })}
      </h3>
      <p className="text-xs text-muted-foreground">{t("gpuUse.drain.intro")}</p>
      <ul className="flex flex-col gap-1 text-sm">
        {list.map((vm) => (
          <li key={vm.id} className="flex flex-wrap items-baseline justify-between gap-x-3">
            <span className="min-w-0 truncate">
              <span className="font-medium">{vm.name}</span>
              {vmGpuText(vm) && <span className="text-muted-foreground"> · {vmGpuText(vm)}</span>}
            </span>
            <span className="text-muted-foreground">{name(policyOf(vm.spec))}</span>
          </li>
        ))}
      </ul>
      {writable.length > 0 && (
        <div className="flex flex-wrap items-end gap-2">
          <div className="flex min-w-0 flex-col gap-1.5">
            <Label htmlFor={`${id}-policy`}>{t("gpuUse.drain.setAll")}</Label>
            <NativeSelect
              id={`${id}-policy`}
              size="sm"
              value={policy}
              onChange={(e) => setPolicy(e.target.value as GpuMovePolicy)}
            >
              {POLICIES.map((p) => (
                <NativeSelectOption key={p} value={p}>
                  {t(`gpuUse.policyName.${p}`)}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </div>
          <Button type="button" size="sm" variant="outline" disabled={busy} onClick={apply}>
            {t("gpuUse.drain.apply", { count: writable.length })}
          </Button>
        </div>
      )}
      {writable.length > 0 && (
        <p className="text-xs text-muted-foreground">{t(`gpuUse.policyHint.${policy}`)}</p>
      )}
      <div role="status" className="text-sm">
        {said && said.ok > 0 && (
          <p>{t("gpuUse.drain.applied", { count: said.ok, policy: name(policy) })}</p>
        )}
        {said?.failed.map((f) => (
          <p key={f} className="text-destructive">
            {f}
          </p>
        ))}
      </div>
    </section>
  );
}
