// 유동 IP 빠른 카드(CX-4, 설계 §5): 목록 위 제자리. 보이는 칸은 주소(자동 — 외부 망 유동 범위에서 안 쓴 첫 주소)와 붙일 NIC,
// 외부 망(하나뿐이면 그것)·이름은 "자동" 칩. Enter 한 번이면 만든다. 요청은 옛 대화상자 그대로(주소를 채우면 그 주소를 보낸다).
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Network } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate, type QuickChip } from "@/composer/QuickCreate";
import { nextFreeIp } from "@/composer/suggest";
import { useNewFolder } from "@/folders/FolderSelect";
import { settled } from "@/networks/create/common";
import { NicSelect, targetOf, useNicChoices } from "@/routing/fipNics";
import {
  type FloatingIp,
  isProvider,
  refreshRouting,
  type Router,
  useFloatingIps,
  useRouters,
} from "@/routing/routing";
import { ipFamily } from "@/sdn/ips";
import { validName } from "@/vms/form";

export interface FipForm {
  network: string;
  address: string;
  /** 주소를 작성기가 골랐는지(사람이 고치면 거짓 — 망을 바꿔도 그대로) */
  addressAuto: boolean;
  name: string;
  /** `vmId/mac` 또는 "" */
  nic: string;
  folder: string;
}

export type FipRequest = {
  name?: string;
  spec: {
    network: string;
    address?: string;
    folder?: string;
    target?: { vm: string; mac: string };
  };
};

/** 외부 망의 유동 범위에서 안 쓴 첫 주소(쓰는 것: 읽을 수 있는 유동 IP·라우터 바깥 주소). 범위가 없으면 "" */
export function freeAddress(
  network: Network | undefined,
  fips: readonly FloatingIp[],
  routers: readonly Router[],
): string {
  if (!network) {
    return "";
  }
  const ranges = (network.spec.subnets ?? []).flatMap((s) => s.floating_pools ?? []);
  const used = [
    ...fips.flatMap((f) => (f.spec.address ? [f.spec.address] : [])),
    ...routers.flatMap((r) => r.spec.external?.ips ?? []),
  ];
  return nextFreeIp(ranges, used) ?? "";
}

/** 옛 대화상자의 검사 그대로(첫 오류의 번역 키) */
export function fipError(v: FipForm): string | null {
  if (v.network === "") {
    return "fip.errors.network";
  }
  if (v.address.trim() !== "" && ipFamily(v.address.trim()) !== 4) {
    return "fip.errors.address";
  }
  if (v.name !== "" && !validName(v.name)) {
    return "forms.name";
  }
  return null;
}

/** 옛 대화상자가 보내던 `POST /floating-ips` 본문 그대로 */
export function fipRequest(v: FipForm): FipRequest {
  const target = targetOf(v.nic);
  const address = v.address.trim();
  return {
    ...(v.name !== "" && { name: v.name }),
    spec: {
      network: v.network,
      ...(address !== "" && { address }),
      ...(v.folder && { folder: v.folder }),
      ...(target && { target }),
    },
  };
}

export function FipQuick({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const folder = useNewFolder("network", "network.config");
  const folders = useList("folder");
  const networks = useList("network");
  const fips = useFloatingIps();
  const routers = useRouters();
  // 기본값을 셈하려고 목록을 다 읽은 뒤 카드를 그린다
  const ready = settled(folders) && settled(networks) && settled(fips) && settled(routers);
  const providers = (networks.data ?? []).filter(
    (n) => isProvider(n) && perms.has("network.assign", objectTarget("network", n)),
  );
  const byName = (name: string) => providers.find((n) => n.name === name);
  const free = (name: string) => freeAddress(byName(name), fips.data ?? [], routers.data ?? []);
  const initial = (): FipForm => {
    const network = providers[0]?.name ?? "";
    return {
      network,
      address: free(network),
      addressAuto: true,
      name: "",
      nic: "",
      folder: folder.value,
    };
  };
  if (!ready) {
    return null;
  }
  return (
    <QuickCreate<FipForm>
      title={t("fip.createTitle")}
      openLabel={t("fip.create")}
      open={open}
      onOpenChange={onOpenChange}
      initial={initial}
      fields={(v, set) => (
        <>
          <Field
            id="fip-address"
            label={t("fip.addressOptional")}
            help={v.addressAuto && v.address !== "" ? t("netCreate.fipAuto") : t("fip.addressHint")}
          >
            {(a11y) => (
              <Input
                id="fip-address"
                placeholder="203.0.113.120"
                value={v.address}
                onChange={(e) => set({ address: e.target.value, addressAuto: false })}
                {...a11y}
              />
            )}
          </Field>
          {v.network !== "" && <Nic v={v} set={set} />}
        </>
      )}
      chips={(v, set) => {
        const chips: QuickChip[] = [
          {
            id: "network",
            label: t("fip.network"),
            value: v.network || t("fip.noProvider"),
            why:
              providers.length === 1 && v.network === providers[0]!.name
                ? t("composer.why.onlyOne")
                : undefined,
            field: (
              <Field id="fip-network" label={t("fip.network")} help={t("help.fip.network")}>
                {(a11y) => (
                  <NativeSelect
                    id="fip-network"
                    className="w-full"
                    value={v.network}
                    onChange={(e) => {
                      const network = e.target.value;
                      set({
                        network,
                        nic: "",
                        ...(v.addressAuto && { address: free(network) }),
                      });
                    }}
                    {...a11y}
                  >
                    {providers.length === 0 && (
                      <NativeSelectOption value="">{t("fip.noProvider")}</NativeSelectOption>
                    )}
                    {providers.map((n) => (
                      <NativeSelectOption key={n.id} value={n.name}>
                        {n.name}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
            ),
          },
          {
            id: "name",
            label: t("fip.nameOptional"),
            value: v.name || (v.address ? v.address.replaceAll(".", "-") : "—"),
            field: (
              <Field id="fip-name" label={t("fip.nameOptional")} help={t("fip.nameHint")}>
                {(a11y) => (
                  <Input
                    id="fip-name"
                    value={v.name}
                    onChange={(e) => set({ name: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            ),
          },
        ];
        return chips;
      }}
      problem={(v) => {
        const key = fipError(v);
        return key ? t(key) : null;
      }}
      onCreate={async (v) => {
        const created = await call(api.POST("/floating-ips", { body: fipRequest(v) }));
        await refreshRouting(queryClient);
        const text = t("fip.created", { address: created.spec.address ?? created.name });
        toast.success(text);
        return text;
      }}
    />
  );
}

function Nic({ v, set }: { v: FipForm; set(patch: Partial<FipForm>): void }) {
  const { choices } = useNicChoices(v.network);
  return (
    <NicSelect
      id="fip-nic"
      choices={choices}
      value={v.nic}
      optional
      onChange={(nic) => set({ nic })}
    />
  );
}
