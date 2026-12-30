// VM 하드웨어 탭의 USB 장치(계획 187): 붙인 장치와 연결 상태, 추가 서랍(모든 노드의 장치를 한 목록에서), 삭제. 붙이기는 `usb.use`,
// 떼기는 `vm.config`면 된다. `usb.use`는 서버처럼 VM의 폴더에서 본다(VM 하나에 준 것은 세지 않는다).
import { Plus, Trash2 } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Node, Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions, useVmCan } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { CreateSheet } from "@/components/CreateSheet";
import { useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { useClusterFeature } from "@/flows/feature";
import { stateHint } from "@/stateHints/stateHint";
import {
  deviceName,
  findDevice,
  MAX_PER_VM,
  mediaOf,
  REASONS,
  refTo,
  sameRef,
  USB_FEATURE,
  type UsbDevice,
  userOf,
  type VmUsb,
} from "@/usb/usb";

const TONES: Record<string, StatusTone> = {
  connected: "success",
  waiting: "info",
  missing: "warning",
  off: "neutral",
};

export default function VmUsbSection({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const api = useApi();
  const can = useVmCan(vm);
  const perms = usePermissions();
  const nodes = useList("node");
  const known = useClusterFeature(USB_FEATURE);
  const opener = useOpener();
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<{ usb: VmUsb; name: string } | null>(null);
  const list = vm.spec.usb ?? [];
  // 옛 노드가 섞인 클러스터에서는 붙일 수 없다. 있던 장치는 보인다.
  if (known !== "yes" && list.length === 0) {
    return null;
  }
  const reasonText = (reason: string) => {
    const key = REASONS[reason];
    return key ? t(`usb.reasons.${key}`) : reason;
  };
  const save = (usb: VmUsb[]) =>
    call(
      api.PUT("/vms/{key}", {
        params: { path: { key: vm.id }, header: { "If-Match": vm.revision } },
        body: { labels: vm.labels, spec: { ...vm.spec, usb } },
      }),
    );
  const media = mediaOf(vm.spec);
  const room = Math.max(MAX_PER_VM - media, 0);
  const full = list.length >= room;
  return (
    <Section
      title={t("usb.title")}
      description={full ? t(media > 0 ? "usb.fullMedia" : "usb.full", { count: room }) : undefined}
      actions={
        can("vm.config") &&
        perms.has("usb.use", objectTarget("vm", null, vm.spec.folder)) &&
        known === "yes" && (
          <Button
            variant="outline"
            size="sm"
            aria-label={t("usb.addLabel")}
            disabled={full}
            onClick={(e) => opener.from(e.currentTarget, () => setAdding(true))}
          >
            <Plus />
            {t("usb.add")}
          </Button>
        )
      }
    >
      {list.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("usb.none")}</p>
      ) : (
        <Table aria-label={t("usb.title")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("usb.device")}</TableHead>
              <TableHead>{t("usb.node")}</TableHead>
              <TableHead>{t("usb.id")}</TableHead>
              <TableHead>{t("usb.state")}</TableHead>
              {can("vm.config") && (
                <TableHead>
                  <span className="sr-only">{t("vms.actions")}</span>
                </TableHead>
              )}
            </TableRow>
          </TableHeader>
          <TableBody>
            {list.map((u, i) => {
              const node = nodes.data?.find((n) => n.id === u.node);
              const at = u.serial ?? t("usb.portN", { port: u.port });
              const name = deviceName(findDevice(u, node?.status.usb ?? [])) ?? at;
              const status = vm.status.usb?.[i];
              const state = status?.state ?? (vm.status.phase === "running" ? "waiting" : "off");
              return (
                <TableRow key={`${u.node}/${at}`}>
                  <TableCell>
                    {name}
                    {name !== at && (
                      <span className="block font-mono text-xs text-muted-foreground">{at}</span>
                    )}
                  </TableCell>
                  <TableCell>
                    {node?.name ?? u.node}
                    {vm.status.node != null && vm.status.node !== u.node && <OverNetwork />}
                  </TableCell>
                  <TableCell className="font-mono text-xs">
                    {u.vendor_id}:{u.product_id}
                  </TableCell>
                  <TableCell>
                    <StatusChip
                      tone={TONES[state] ?? "neutral"}
                      hint={state !== "connected" && !status?.reason && stateHint(`usb.${state}`)}
                    >
                      {t(`usb.states.${state}`)}
                    </StatusChip>
                    {status?.reason && (
                      <span className="block text-xs text-muted-foreground">
                        {reasonText(status.reason)}
                      </span>
                    )}
                  </TableCell>
                  {can("vm.config") && (
                    <TableCell className="text-right">
                      <Button
                        variant="ghost"
                        size="icon-sm"
                        aria-label={t("usb.removeNamed", { name })}
                        onClick={(e) =>
                          opener.from(e.currentTarget, () => setRemoving({ usb: u, name }))
                        }
                      >
                        <Trash2 />
                      </Button>
                    </TableCell>
                  )}
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      )}
      {adding && (
        <AddUsb
          vm={vm}
          nodes={nodes.data ?? []}
          returnFocus={opener.ref}
          onClose={() => setAdding(false)}
          onAdd={async (usb) => {
            await save([...list, usb]);
            toast.success(t("usb.added"));
          }}
        />
      )}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        title={t("usb.removeTitle", { name: removing?.name })}
        description={t("usb.removeDescription")}
        confirmLabel={t("usb.remove")}
        returnFocus={opener.ref}
        onConfirm={async () => {
          await save(list.filter((u) => !removing || !sameRef(u, removing.usb)));
          toast.success(t("usb.removed"));
        }}
      />
    </Section>
  );
}

function OverNetwork() {
  const { t } = useTranslation();
  return (
    <Badge variant="outline" className="ml-2 whitespace-nowrap" title={t("usb.overNetworkHint")}>
      {t("usb.overNetwork")}
    </Badge>
  );
}

/** 모든 노드의 장치를 한 목록에서 고른다. 쓰는 중이거나 줄 수 없는 장치는 까닭과 함께 고를 수 없게 보인다. */
function AddUsb({
  vm,
  nodes,
  returnFocus,
  onClose,
  onAdd,
}: {
  vm: Vm;
  nodes: Node[];
  returnFocus: React.RefObject<HTMLElement | null>;
  onClose(): void;
  onAdd(usb: VmUsb): Promise<void>;
}) {
  const { t } = useTranslation();
  const vms = useList("vm");
  const name = useId();
  const [picked, setPicked] = useState<{ node: Node; device: UsbDevice } | null>(null);
  const rows = nodes.flatMap((node) => (node.status.usb ?? []).map((device) => ({ node, device })));
  return (
    <CreateSheet
      title={t("usb.sheetTitle", { name: vm.name })}
      description={t("usb.sheetDescription")}
      submitLabel={t("usb.submit")}
      submitDisabled={picked === null}
      dirty={picked !== null}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={async () => {
        if (picked) {
          await onAdd(refTo(picked.node, picked.device));
        }
      }}
    >
      {rows.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("usb.noDevices")}</p>
      ) : (
        <div role="radiogroup" aria-label={t("usb.pick")} className="flex flex-col gap-2">
          {rows.map(({ node, device }) => {
            const user = userOf(node, device, vms.data ?? []);
            const why = user
              ? t("usb.inUse", { name: user.name })
              : device.blocked && t(`usb.blocked.${device.blocked}`);
            return (
              <label
                key={`${node.id}/${device.port}`}
                className="flex items-start gap-3 rounded-md border px-3 py-2 has-checked:border-primary has-disabled:opacity-60"
              >
                <input
                  type="radio"
                  name={name}
                  className="mt-1"
                  disabled={!!why}
                  checked={picked?.node.id === node.id && picked.device.port === device.port}
                  onChange={() => setPicked({ node, device })}
                />
                <span className="flex min-w-0 flex-col gap-0.5">
                  <span className="text-sm font-medium">
                    {deviceName(device) ?? t("usb.unknown")}
                    {vm.status.node != null && vm.status.node !== node.id && <OverNetwork />}
                  </span>
                  <span className="text-xs text-muted-foreground">
                    {[
                      node.name,
                      t("usb.portN", { port: device.port }),
                      `${device.vendor_id}:${device.product_id}`,
                      device.serial,
                      why || t("usb.free"),
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </span>
                </span>
              </label>
            );
          })}
        </div>
      )}
    </CreateSheet>
  );
}
