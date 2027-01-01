import { Suspense } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { Network, NicSpec, Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { FactsLine } from "@/components/FactsLine";
import { Section } from "@/components/Section";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { bridgeName, bridgeNodes, kindOf, mtuOf } from "@/networks/networks";
import { PermissionsPanel } from "@/permissions/lazyPanel";
import { isProvider, providerLabel } from "@/routing/routing";
import { ipamNetwork, isSdnNetwork } from "@/sdn/ips";
import { IpsSection, RouterSection, SubnetsSection } from "@/sdn/NetworkSheet";

/** 네트워크 상세 서랍의 주소 키(`/networks?network=lan`) */
export const NETWORK_PARAM = "network";
export const NETWORK_TABS = ["overview", "vms", "permissions"] as const;
export type NetworkTab = (typeof NETWORK_TABS)[number];

/** 이 네트워크에 붙은 VM NIC 한 줄 */
interface NicRow {
  vm: Vm;
  index: number;
  nic: NicSpec;
}

/**
 * 네트워크 상세(계획 85 틀 T2 규칙 5 — 넓은 서랍, 주소 `?network=<이름>`): 개요(종류·브리지·VLAN·MTU·서브넷, 브리지가 있는 노드,
 * SDN이면 라우터·서브넷 편집) · 연결된 VM(NIC — SDN이면 주소와 OVN 포트 상태) · 권한. `writes`는 그 네트워크의 바꾸기 권한이다.
 */
export function NetworkSheet({
  network,
  writes,
  tab,
  onTab,
  onClose,
}: {
  network: Network;
  writes: boolean;
  tab: string | null;
  onTab(tab: NetworkTab): void;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const delegates = perms.has("permission.modify", objectTarget("network", network));
  const tabs = NETWORK_TABS.filter((id) => id !== "permissions" || delegates);
  const current: NetworkTab = tabs.find((id) => id === tab) ?? "overview";
  const vlan = isProvider(network)
    ? providerLabel(network)
    : (network.spec.vxlan?.vni ?? network.spec.vlan ?? null);
  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent size="xl" className="overflow-y-auto">
        <div className="flex flex-col gap-2 px-4 pt-4 pr-12">
          <SheetTitle className="min-w-0 truncate text-lg">{network.name}</SheetTitle>
          <SheetDescription asChild>
            <div>
              <FactsLine
                facts={[
                  { label: t("networks.kind"), value: t(`networks.kinds.${kindOf(network.spec)}`) },
                  {
                    label: t("networks.bridge"),
                    showLabel: true,
                    value: <span className="font-mono text-xs">{bridgeName(network.spec)}</span>,
                  },
                  { label: t("networks.vlanVni"), showLabel: true, value: vlan },
                  { label: t("networks.mtu"), showLabel: true, value: mtuOf(network.spec) },
                ]}
              />
            </div>
          </SheetDescription>
        </div>
        <Tabs
          value={current}
          onValueChange={(value) => onTab(value as NetworkTab)}
          className="px-4 pb-4"
        >
          <TabsList>
            {tabs.map((id) => (
              <TabsTrigger key={id} value={id}>
                {t(`networks.tab.${id}`)}
              </TabsTrigger>
            ))}
          </TabsList>
          {/* 개요는 탭을 옮겨도 그대로 둔다 — 고치던 서브넷(저장 전)이 사라지지 않게(리뷰 1) */}
          <TabsContent value="overview" forceMount className="data-[state=inactive]:hidden">
            <NetworkOverview network={network} writes={writes} />
          </TabsContent>
          <TabsContent value="vms">
            {ipamNetwork(network) ? (
              <div className="pt-2">
                <IpsSection network={network} />
              </div>
            ) : (
              <NetworkVms network={network} />
            )}
          </TabsContent>
          {delegates && (
            <TabsContent value="permissions">
              <Suspense fallback={null}>
                <PermissionsPanel target={objectTarget("network", network)} label={network.name} />
              </Suspense>
            </TabsContent>
          )}
        </Tabs>
      </SheetContent>
    </Sheet>
  );
}

function NetworkOverview({ network, writes }: { network: Network; writes: boolean }) {
  const { t } = useTranslation();
  const nodes = useList("node");
  const { having, noVlan } = bridgeNodes(network, nodes.data ?? []);
  const sdn = isSdnNetwork(network);
  return (
    <div className="flex flex-col gap-6 pt-2">
      <Section level={3} title={t(sdn ? "networks.overview.chassis" : "networks.nodes")}>
        {!nodes.isSuccess ? (
          <p className="text-sm text-muted-foreground">—</p>
        ) : having.length === 0 ? (
          <p className="text-sm text-destructive">
            {isProvider(network)
              ? t("sdn.physnet.noNode", { physnet: network.spec.sdn?.provider?.physnet })
              : t(sdn ? "sdn.noChassis" : "networks.noNode")}
          </p>
        ) : (
          <p className="text-sm">{having.map((n) => n.name).join(", ")}</p>
        )}
        {noVlan.length > 0 && (
          <p className="text-xs text-destructive">
            {t("networks.noVlanFiltering", { nodes: noVlan.map((n) => n.name).join(", ") })}
          </p>
        )}
      </Section>
      {sdn && !isProvider(network) && <RouterSection network={network} writes={writes} />}
      {/* 브리지·VXLAN 네트워크도 서브넷(IPAM·내장 DHCP)을 둔다(계획 107) */}
      <SubnetsSection network={network} writes={writes} />
    </div>
  );
}

/** 단순(브리지·VXLAN) 네트워크에 붙은 VM NIC — VM 목록에서 센다 */
function NetworkVms({ network }: { network: Network }) {
  const { t } = useTranslation();
  const vms = useList("vm");
  const rows: NicRow[] = (vms.data ?? []).flatMap((vm) =>
    (vm.spec.nics ?? []).flatMap((nic, index) =>
      nic.network === network.name ? [{ vm, index, nic }] : [],
    ),
  );
  const columns: Column<NicRow>[] = [
    {
      id: "vm",
      header: t("sdn.ips.vm"),
      value: (r) => r.vm.name,
      className: "font-medium",
      cell: (r) => (
        <Link
          to={`/vms/${encodeURIComponent(r.vm.name)}`}
          className="underline-offset-4 hover:underline"
        >
          {r.vm.name}
        </Link>
      ),
    },
    {
      id: "nic",
      header: t("sdn.ips.nic"),
      cell: (r) => t("sdn.ips.nicN", { n: r.index + 1 }),
    },
    { id: "model", header: t("networks.vmsTable.model"), cell: (r) => r.nic.model },
    {
      id: "mac",
      header: t("vms.mac"),
      className: "font-mono text-xs",
      cell: (r) => r.nic.mac ?? "—",
    },
    {
      id: "state",
      header: t("common.state"),
      cell: (r) => t(`vms.phase.${r.vm.status.phase}`, { defaultValue: r.vm.status.phase }),
    },
  ];
  return (
    <div className="pt-2">
      <DataTable
        id="network-vms"
        pageSize={10}
        label={t("networks.vmsOf", { name: network.name })}
        rows={rows}
        columns={columns}
        rowId={(r) => `${r.vm.id}-${r.index}`}
        rowName={(r) => `${r.vm.name} ${r.index + 1}`}
        query={vms}
        empty={t("networks.noVms")}
        columnMenu={false}
        expand={false}
      />
    </div>
  );
}
