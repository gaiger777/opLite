// VM GPU 청구 고치기(계획 94 남은 것 — VM 상세 GPU 탭의 "고치기"): 풀·프로필·개수·이동 정책을 바꾸거나 GPU를 뺀다. VM spec
// 전체를 `PUT /vms/{key}`로 보낸다. 같은 풀이면 수동 고정 장치는 그대로 두고, 풀을 바꾸면 자동(배치기가 고름)이다. 켜진 VM은
// 다음에 켤 때 새 GPU를 받는다(서버 — GPU 핫플러그 없음).
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { useGpuPools } from "@/gpu/api";
import {
  ancestors,
  type GpuMovePolicy,
  type GpuRequest,
  MAX_COUNT,
  POLICIES,
  poolAllowed,
  profilesOf,
} from "@/gpu/use/model";
import { errorMessage } from "@/i18n/errors";

export function GpuRequestDialog({ vm, onClose }: { vm: Vm; onClose(): void }) {
  const { t } = useTranslation();
  const id = useId();
  const was = vm.spec.gpus?.[0];
  const [pool, setPool] = useState(was?.pool ?? "");
  const [profile, setProfile] = useState(was?.profile ?? "");
  const [count, setCount] = useState(was?.count ?? 1);
  const [policy, setPolicy] = useState<GpuMovePolicy>(vm.spec.gpu_policy ?? "block");
  const [busy, setBusy] = useState(false);
  const pools = useGpuPools();
  const folders = useList("folder");
  const folder = vm.spec.folder ?? "";
  // 이 VM 폴더가 쓸 수 있는 풀, 그리고 지금 청한 풀(허용이 바뀌었어도 보이게)
  const list = (pools.data ?? []).filter(
    (p) => p.name === was?.pool || poolAllowed(p, folder, (f) => ancestors(folders.data ?? [], f)),
  );
  const chosen = list.find((p) => p.name === pool);
  const profiles = chosen && chosen.spec.mode !== "passthrough" ? profilesOf(chosen) : [];

  function pickPool(name: string) {
    setPool(name);
    const p = list.find((x) => x.name === name);
    setProfile(p ? (profilesOf(p).find((x) => x.profile !== "")?.profile ?? "") : "");
  }

  async function save() {
    const request: GpuRequest = {
      pool,
      ...(profile !== "" && { profile }),
      count,
      ...(was?.device && pool === was.pool && { device: was.device }),
    };
    setBusy(true);
    try {
      await call(
        api.PUT("/vms/{key}", {
          params: { path: { key: vm.id }, header: { "If-Match": vm.revision } },
          body: {
            labels: vm.labels,
            spec: { ...vm.spec, gpus: pool === "" ? [] : [request], gpu_policy: policy },
          },
        }),
      );
      toast.success(t("gpu.vm.edit.saved", { name: vm.name }));
      onClose();
    } catch (err) {
      toast.error(errorMessage(t, err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("gpu.vm.edit.title")}</DialogTitle>
          <DialogDescription>
            {vm.status.phase === "stopped" ? t("gpu.vm.edit.hint") : t("gpu.vm.edit.hintRunning")}
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-3">
          <Field id={`${id}-pool`} label={t("gpu.vm.edit.pool")}>
            <NativeSelect id={`${id}-pool`} value={pool} onChange={(e) => pickPool(e.target.value)}>
              <NativeSelectOption value="">{t("gpu.vm.edit.noGpu")}</NativeSelectOption>
              {list.map((p) => (
                <NativeSelectOption key={p.id} value={p.name}>
                  {p.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Field>
          {pool !== "" && profiles.length > 0 && (
            <Field id={`${id}-profile`} label={t("gpu.vm.edit.profile")}>
              <NativeSelect
                id={`${id}-profile`}
                value={profile}
                onChange={(e) => setProfile(e.target.value)}
              >
                {profiles.map((p) => (
                  <NativeSelectOption key={p.profile} value={p.profile}>
                    {p.profile}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
          )}
          {pool !== "" && (
            <>
              <Field id={`${id}-count`} label={t("gpu.vm.edit.count")}>
                <NativeSelect
                  id={`${id}-count`}
                  value={String(count)}
                  onChange={(e) => setCount(Number(e.target.value))}
                >
                  {Array.from({ length: MAX_COUNT }, (_, i) => i + 1).map((n) => (
                    <NativeSelectOption key={n} value={String(n)}>
                      {String(n)}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              </Field>
              <Field id={`${id}-policy`} label={t("gpu.vm.edit.policy")}>
                <NativeSelect
                  id={`${id}-policy`}
                  value={policy}
                  aria-describedby={`${id}-policy-hint`}
                  onChange={(e) => setPolicy(e.target.value as GpuMovePolicy)}
                >
                  {POLICIES.map((p) => (
                    <NativeSelectOption key={p} value={p}>
                      {t(`gpu.vm.edit.policies.${p}`)}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
                <p id={`${id}-policy-hint`} className="text-xs text-muted-foreground">
                  {t(`gpu.vm.policy.${policy}`)}
                </p>
              </Field>
            </>
          )}
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button disabled={busy || !pools.data} onClick={() => void save()}>
            {t("common.save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function Field({ id, label, children }: { id: string; label: string; children: React.ReactNode }) {
  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      {children}
    </div>
  );
}
