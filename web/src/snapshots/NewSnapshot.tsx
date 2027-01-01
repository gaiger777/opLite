import { lazy, type ReactNode, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { snapshotBlocked } from "@/snapshots/blocked";
import { isBusy } from "@/vms/actions";

const SnapshotCard = lazy(() => import("@/backups/create/load").then((m) => m.loadSnapshotCard()));

/** 스냅샷 생성: VM을 고르면 VM 상세와 같은 빠른 카드가 나온다. */
export function NewSnapshot({
  vms,
  disabled,
  children,
}: {
  vms: readonly Vm[];
  disabled?: boolean;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [id, setId] = useState("");
  const vm = vms.find((v) => v.id === id);
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const reason = (v: Vm) =>
    isBusy(v) ? "vms.reason.busy" : snapshotBlocked(v, volumes.data, pools.data);
  const sorted = [...vms].sort((a, b) => a.name.localeCompare(b.name));
  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        setId("");
      }}
    >
      <PopoverTrigger asChild>
        <Button disabled={disabled}>{children}</Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        aria-label={t("snapshots.create")}
        className="flex w-[min(26rem,calc(100vw-2rem))] flex-col gap-3 p-3"
      >
        <Field
          id="new-snapshot-vm"
          label={t("snapshotPage.vm")}
          help={vms.length === 0 ? t("snapshotPage.noVms") : undefined}
        >
          {(a11y) => (
            <NativeSelect
              id="new-snapshot-vm"
              {...a11y}
              className="w-full"
              value={id}
              onChange={(e) => setId(e.target.value)}
            >
              <NativeSelectOption value="">{t("snapshotPage.chooseVm")}</NativeSelectOption>
              {sorted.map((v) => {
                const why = reason(v);
                return (
                  <NativeSelectOption key={v.id} value={v.id} disabled={why !== null}>
                    {why === null ? v.name : `${v.name} — ${t(why)}`}
                  </NativeSelectOption>
                );
              })}
            </NativeSelect>
          )}
        </Field>
        {vm && (
          <Suspense fallback={null}>
            <SnapshotCard key={vm.id} vm={vm} onClose={() => setOpen(false)} />
          </Suspense>
        )}
      </PopoverContent>
    </Popover>
  );
}
