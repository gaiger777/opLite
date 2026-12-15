import { Plus } from "lucide-react";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { useSearchParams } from "react-router";
import { toast } from "sonner";

import { useConfigMenu } from "@/declarative/ConfigMenu";
import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Network } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { type RowAction, RowActions, useOpener } from "@/components/RowActions";
import { ViewToggle } from "@/layout/PageTabs";
import { Button } from "@/components/ui/button";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { type CreateParams, useCreateParam } from "@/lib/createParam";
import { migrationOf, progress, useMigrations } from "@/migration/migration";
import { MigrationWizard } from "@/migration/MigrationWizard";
import { StatusChip } from "@/components/StatusChip";
import { addressCount, hasUsageBar, SubnetUsageBar, useNetworkIps } from "@/sdn/NetworkSheet";
import { NETWORK_PARAM, type NetworkTab, NetworkSheet } from "@/networks/NetworkSheet";
import { useDrawerParam, useDrawerTarget } from "@/lib/drawerParam";
import {
  isProvider,
  providerLabel,
  routingUsers,
  useFloatingIps,
  useRouted,
  useRouters,
} from "@/routing/routing";
import { ipamNetwork, isSdnNetwork, subnetModes } from "@/sdn/ips";
import { sdnReady, useSdn } from "@/sdn/sdn";
import {
  bridgeName,
  bridgeNodes,
  kindOf,
  managedName,
  mtuOf,
  USER_NETWORK,
  validBridge,
} from "@/networks/networks";
import { useZones, zoneKindOf, zoneOf } from "@/networks/zones";
import { ZONE_PARAM, ZonesTab } from "@/networks/zones/ZonesTab";

export { bridgeName, bridgeNodes, managedName, validBridge };

// 만들기 작성기는 늦게 받는다(작성기 조각·문구 — 만들기 개편 CX-4)
const NetworkCreate = lazy(async () => {
  const [m] = await Promise.all([
    import("@/networks/create/NetworkCreate"),
    import("@/networks/create/strings").then((x) => x.loadNetCreateStrings()),
  ]);
  return { default: m.NetworkCreate };
});
const ZoneCreate = lazy(async () => {
  const [m] = await Promise.all([
    import("@/networks/zones/ZoneCreate"),
    import("@/networks/create/strings").then((x) => x.loadNetCreateStrings()),
  ]);
  return { default: m.ZoneCreate };
});

/** 화면 안 탭(계획 107 §8.1): 네트워크 · 영역(`?tab=zones`, 영역 서랍 `?zone=`도 영역 탭) */
const PAGE_TABS = ["networks", "zones"] as const;
type PageTab = (typeof PAGE_TABS)[number];

/** 목록의 고정 첫 줄: 늘 있는 내장 NAT(`user`). 리소스가 아니라 동작이 없다. */
const BUILTIN = { id: "builtin-user", name: USER_NETWORK, builtin: true } as const;
type Row = Network | typeof BUILTIN;
const PINNED: readonly Row[] = [BUILTIN];
const FIT = { rowHeight: 48 };
const isBuiltin = (row: Row): row is typeof BUILTIN => "builtin" in row;

export function NetworksPage() {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const networks = useList("network");
  const nodes = useList("node");
  const vms = useList("vm");
  const zones = useZones();
  const [params, setParams] = useSearchParams();
  const tab: PageTab =
    params.get("tab") === "zones" || params.has(ZONE_PARAM) ? "zones" : "networks";
  const [creatingZone, setCreatingZone] = useState(false);
  const [creating, setCreating] = useState<CreateParams | null>(null);
  const [deleting, setDeleting] = useState<Network | null>(null);
  // 계획 62: 네트워크마다 폴더가 다르다. 어딘가에 만들 수 있으면 만들기를, 행마다 그 네트워크의 권한으로 단추를
  // 보인다.
  const write = perms.anywhere("network.config");
  // 브리지 네트워크(노드의 브리지 이름)는 루트 `cluster.admin`만 만든다. VXLAN 네트워크는 폴더의 `network.config`로
  // 만든다(설계 §18 리뷰 1).
  const bridges = perms.has("cluster.admin");
  // 공급자 네트워크의 바꾸기·지우기는 서버가 루트 `cluster.admin`도 본다(리뷰 1 웹 M1 — 폴더의 위임자에게 403 단추를
  // 보이지 않는다).
  const writes = (network: Network) =>
    perms.has("network.config", objectTarget("network", network)) &&
    (!isProvider(network) || bridges);
  const delegates = (network: Network) =>
    perms.has("permission.modify", objectTarget("network", network));
  // 상세 서랍(`?network=<이름>` — 개요·연결된 VM·권한). 목록이 바뀌면 새 것을 보인다.
  const drawer = useDrawerParam(NETWORK_PARAM);
  // 만들기 작성기(`?create=1&preset=…&from=…&draft=…` — 만들기 개편 CX-4)
  useCreateParam((start) => setCreating(start), write || bridges);
  // VM 목록을 다 읽기 전에는 모른다(undefined).
  const users = (network: Network) =>
    vms.isSuccess
      ? vms.data.filter((vm) => vm.spec.nics?.some((nic) => nic.network === network.name)).length
      : undefined;
  // 라우터(인터페이스·외부)와 유동 IP가 쓰는 네트워크도 서버가 지우지 않는다(409 `network_in_use` — 리뷰 2 웹 m2). SDN
  // 네트워크가 있을 때만 읽는다.
  const sdnAny = (networks.data ?? []).some(isSdnNetwork);
  const routers = useRouters(sdnAny);
  const routed = useRouted(sdnAny);
  const fips = useFloatingIps(sdnAny);
  const routing = (network: Network) =>
    routingUsers(network.name, routers.data, routed.data, fips.data);
  // 단순 → SDN 옮기기(계획 67): 단순 네트워크가 있을 때만 읽는다. 옮기기는 SDN이 세워진 뒤에만 시작할 수 있다.
  const simpleAny = (networks.data ?? []).some((n) => !isSdnNetwork(n));
  const migrations = useMigrations(simpleAny);
  const readsSdn = perms.reads("sdn");
  const sdn = useSdn(false, readsSdn && simpleAny);
  const canMigrate = sdnReady(sdn.data);
  const [migrating, setMigrating] = useState<string | null>(null);
  const migratingNetwork = networks.data?.find((n) => n.id === migrating);

  const deleteImpact = (network: Network) => {
    const lines: string[] = [];
    const vmCount = users(network);
    if (vmCount !== undefined) {
      lines.push(t("impact.vmsUsing", { count: vmCount }));
    }
    const r = routing(network);
    if (r.routers > 0) {
      lines.push(t("impact.routersUsing", { count: r.routers }));
    }
    if (r.fips > 0) {
      lines.push(t("impact.fipsUsing", { count: r.fips }));
    }
    return lines.length > 0 ? lines : undefined;
  };

  const state = useTableState("networks");
  // 메뉴·주 동작이 연 대화상자·서랍이 닫히면 포커스를 그 단추로 돌린다(메뉴 항목은 닫히면 사라진다).
  const opener = useOpener();
  const { from } = opener;
  const openedNetwork = useDrawerTarget(drawer, networks.data, {
    back: opener.back,
    opener: opener.ref,
    fallback: "networks-title",
    missing: (name) => t("networks.notFound", { name }),
  });
  const open = (network: Network, el: HTMLElement, tab?: NetworkTab) =>
    from(el, () => drawer.open(network.name, tab));
  const vlanText = (network: Network) =>
    isProvider(network)
      ? providerLabel(network)
      : String(network.spec.vxlan?.vni ?? network.spec.vlan ?? "—");
  const rowActions = (
    network: Network,
  ): {
    similar: ((el: HTMLElement) => void) | null;
    primary?: RowAction;
    items: (RowAction | false)[];
  } => {
    const used = users(network);
    const routingUse = routing(network);
    // VM·라우터·유동 IP가 쓰는 네트워크는 서버가 지우지 않는다 — 까닭을 메뉴에서 말한다.
    const deleteReason =
      used === undefined
        ? t("networks.usersUnknown")
        : used > 0
          ? t("networks.inUse")
          : routingUse.routers + routingUse.fips > 0
            ? t("networks.inUseRouting")
            : null;
    return {
      // 비슷하게 만들기: 브리지·공급자 네트워크는 루트 `cluster.admin`만 만든다
      similar:
        (isSdnNetwork(network) && !isProvider(network)) || kindOf(network.spec) === "vxlan"
          ? write
            ? (el) => from(el, () => setCreating({ from: network.id }))
            : null
          : bridges
            ? (el) => from(el, () => setCreating({ from: network.id }))
            : null,
      primary: {
        id: "open",
        label: t("table.open"),
        onSelect: (el) => open(network, el),
      },
      items: [
        writes(network) &&
          canMigrate &&
          !isSdnNetwork(network) &&
          !migrationOf(migrations.data, network.name) && {
            id: "migrate",
            label: t("networks.migrate"),
            onSelect: (el) => from(el, () => setMigrating(network.id)),
          },
        delegates(network) && {
          id: "permissions",
          label: t("nav.permissions"),
          onSelect: (el) => open(network, el, "permissions"),
        },
        writes(network) && {
          id: "delete",
          label: t("common.delete"),
          destructive: true,
          reason: deleteReason,
          onSelect: (el) => from(el, () => setDeleting(network)),
        },
      ],
    };
  };
  const columns: Column<Row>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (row) => row.name,
      className: "font-medium",
      cell: (row) =>
        isBuiltin(row) ? (
          <span className="inline-flex items-center gap-2 text-muted-foreground">
            {row.name}
            <StatusChip tone="neutral">{t("networks.builtin")}</StatusChip>
          </span>
        ) : (
          <>
            <button
              type="button"
              className="rounded-sm underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
              onClick={(e) => open(row, e.currentTarget)}
            >
              {row.name}
            </button>
            <MigrationChip
              migration={migrationOf(migrations.data, row.name)}
              onOpen={(el) => from(el, () => setMigrating(row.id))}
            />
          </>
        ),
    },
    {
      id: "zone",
      header: t("networks.zone"),
      value: (row) => (isBuiltin(row) ? "" : (zoneOf(row, zones.data)?.name ?? "")),
      cell: (row) =>
        isBuiltin(row) ? (
          <span className="text-muted-foreground">{t("networks.builtinKind")}</span>
        ) : (
          <span className="inline-flex flex-wrap items-center gap-2">
            {zoneOf(row, zones.data)?.name}
            <StatusChip tone="neutral">{t(`zones.kind.${zoneKindOf(row.spec)}`)}</StatusChip>
          </span>
        ),
    },
    {
      id: "bridge",
      header: t("networks.bridge"),
      priority: 2,
      value: (row) => (isBuiltin(row) ? "" : bridgeName(row.spec)),
      className: "font-mono text-xs",
      cell: (row) => (isBuiltin(row) ? "—" : bridgeName(row.spec)),
    },
    {
      id: "vlan",
      header: t("networks.vlanVni"),
      priority: 3.5,
      cell: (row) => (isBuiltin(row) ? "—" : vlanText(row)),
    },
    {
      id: "mtu",
      header: t("networks.mtu"),
      priority: 3.25,
      cell: (row) => (isBuiltin(row) ? "—" : mtuOf(row.spec)),
    },
    {
      id: "addresses",
      header: t("networks.addresses"),
      priority: 3,
      className: "whitespace-normal",
      cell: (row) => (isBuiltin(row) ? "—" : <SubnetsCell network={row} />),
    },
    {
      id: "nodes",
      header: t("networks.nodes"),
      className: "whitespace-normal",
      cell: (row) => {
        if (isBuiltin(row)) {
          return <span className="text-muted-foreground">{t("networks.builtinNodes")}</span>;
        }
        const { having, noVlan } = bridgeNodes(row, nodes.data ?? []);
        return (
          // 노드가 많아도 열이 표를 밀어내지 않게 줄을 바꾼다(전체는 서랍 개요에)
          <span className="block max-w-56">
            {!nodes.isSuccess ? (
              "—"
            ) : having.length === 0 ? (
              <span className="text-destructive">
                {isProvider(row)
                  ? t("sdn.physnet.noNode", { physnet: row.spec.sdn?.provider?.physnet })
                  : t(isSdnNetwork(row) ? "sdn.noChassis" : "networks.noNode")}
              </span>
            ) : (
              having.map((n) => n.name).join(", ")
            )}
            {noVlan.length > 0 && (
              <div className="text-xs text-destructive">
                {t("networks.noVlanFiltering", { nodes: noVlan.map((n) => n.name).join(", ") })}
              </div>
            )}
          </span>
        );
      },
    },
    {
      id: "vms",
      header: t("networks.vms"),
      numeric: true,
      value: (row) => (isBuiltin(row) ? -1 : (users(row) ?? -1)),
      cell: (row) =>
        isBuiltin(row)
          ? vms.isSuccess
            ? vms.data.filter((vm) => vm.spec.nics?.some((nic) => nic.network === USER_NETWORK))
                .length
            : "—"
          : (users(row) ?? "—"),
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (row) =>
        isBuiltin(row) ? null : <NetworkRowActions network={row} {...rowActions(row)} />,
    },
  ];
  const list = networks.data ?? [];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="networks-title"
        nav="/networks"
        help="networks"
        intro={t("help.networks.intro")}
        actions={
          <>
            <ViewToggle />
            {/*
              파란 단추는 화면에 하나만: 목록이 비면 빈 상태 판의 단추만 보인다. 읽는 동안은 자리를 지킨 채 막아 둔다
              (다 읽은 뒤 단추가 튀어나오지 않게).
            */}
            {tab === "networks" &&
              (write || bridges) &&
              !(networks.isSuccess && list.length === 0) && (
                <Button disabled={networks.isPending} onClick={() => setCreating({})}>
                  <Plus />
                  {t("networks.createTitle")}
                </Button>
              )}
            {tab === "zones" && bridges && !(zones.isSuccess && zones.data.length === 0) && (
              <Button disabled={zones.isPending} onClick={() => setCreatingZone(true)}>
                <Plus />
                {t("zones.createTitle")}
              </Button>
            )}
          </>
        }
      />
      <Tabs
        value={tab}
        onValueChange={(value) =>
          // 탭마다 표가 다르다 — 앞 탭의 찾기·정렬·서랍은 따라오지 않는다
          setParams(value === "zones" ? { tab: "zones" } : {}, { replace: true })
        }
      >
        <TabsList variant="line" className="mb-1">
          {PAGE_TABS.map((id) => (
            <TabsTrigger key={id} value={id}>
              {t(`networks.pageTab.${id}`)}
            </TabsTrigger>
          ))}
        </TabsList>
        <TabsContent value="zones">
          {tab === "zones" && (
            <ZonesTab networks={list} admin={bridges} onCreate={() => setCreatingZone(true)} />
          )}
        </TabsContent>
        <TabsContent value="networks">
          <DataTable<Row>
            id="networks"
            labelledBy="networks-title"
            // 내장 NAT(`user`)는 목록에 없어 따로 문장으로 알리던 것 — 흐린 고정 첫 줄로 보인다(계획 85 §3.5)
            rows={list}
            pinned={PINNED}
            columns={columns}
            rowId={(row) => row.id}
            rowName={(row) => row.name}
            query={networks}
            state={state}
            search={(row) =>
              isBuiltin(row)
                ? `${row.name} nat`
                : [
                    row.name,
                    zoneOf(row, zones.data)?.name ?? "",
                    t(`zones.kind.${zoneKindOf(row.spec)}`),
                    bridgeName(row.spec),
                    vlanText(row),
                    ...(row.spec.subnets ?? []).map((s) => s.cidr),
                  ].join(" ")
            }
            searchLabel={t("networks.search")}
            pageSize="fit"
            // SDN 네트워크 줄은 서브넷·사용 막대로 두 줄이다
            fit={FIT}
            empty={t("networks.empty")}
            emptyState={
              <EmptyState
                title={t("networks.empty")}
                description={t("help.networks.empty")}
                diagram="sdn"
                help="networks.page"
                action={
                  (write || bridges) && (
                    <Button onClick={() => setCreating({})}>
                      <Plus />
                      {t("networks.createTitle")}
                    </Button>
                  )
                }
              />
            }
          />
        </TabsContent>
      </Tabs>
      {creatingZone && (
        <Suspense fallback={null}>
          <ZoneCreate onClose={() => setCreatingZone(false)} />
        </Suspense>
      )}
      {creating && (
        <Suspense fallback={null}>
          <NetworkCreate start={creating} onClose={() => setCreating(null)} />
        </Suspense>
      )}
      {migratingNetwork && (
        <MigrationWizard
          source={migratingNetwork}
          onClose={() => {
            setMigrating(null);
            opener.back();
          }}
        />
      )}
      {openedNetwork && (
        <NetworkSheet
          network={openedNetwork}
          // 브리지 네트워크의 서브넷 바꾸기는 서버가 루트 cluster.admin을 본다(계획 107-2)
          writes={writes(openedNetwork) && (kindOf(openedNetwork.spec) !== "bridge" || bridges)}
          tab={drawer.tab}
          onTab={drawer.setTab}
          onClose={drawer.close}
        />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("networks.deleteTitle", { name: deleting?.name })}
        description={t("networks.deleteDescription")}
        confirmLabel={t("common.delete")}
        impact={deleting ? deleteImpact(deleting) : undefined}
        onConfirm={async () => {
          const network = deleting!;
          await call(api.DELETE("/networks/{key}", { params: { path: { key: network.id } } }));
          toast.success(t("networks.deleted", { name: network.name }));
        }}
      />
    </div>
  );
}

/** 행 동작: 주 동작 "열기"(상세 서랍) + ⋯(옮기기·권한·변경 기록·YAML·삭제) */
function NetworkRowActions({
  network,
  similar,
  primary,
  items,
}: {
  network: Network;
  similar: ((el: HTMLElement) => void) | null;
  primary?: RowAction;
  items: (RowAction | false)[];
}) {
  const config = useConfigMenu({ kind: "network", id: network.id, name: network.name });
  return (
    <>
      <RowActions
        name={network.name}
        similar={similar}
        primary={primary}
        items={items}
        menu={config.items}
      />
      {config.host}
    </>
  );
}

/** 진행 중인 옮기기 칩(누르면 마법사의 진행 단계) */
function MigrationChip({
  migration,
  onOpen,
}: {
  migration: ReturnType<typeof migrationOf>;
  onOpen(el: HTMLElement): void;
}) {
  const { t } = useTranslation();
  if (!migration) {
    return null;
  }
  const { moved, total } = progress(migration);
  return (
    <button
      type="button"
      className="ml-2 align-middle"
      aria-label={t("migration.chipLabel", { name: migration.name, moved, total })}
      onClick={(e) => onOpen(e.currentTarget)}
    >
      <StatusChip tone="info" busy={migration.status.phase === "running"}>
        {t("migration.chip", { moved, total })}
      </StatusChip>
    </button>
  );
}

/**
 * 주소 열(계획 107 §8.1): 서브넷마다 CIDR·주는 방식(DHCP/고정)과 사용률 막대(`GET /networks/{key}/ips`), 서브넷이 없으면
 * "관리 안 함"
 */
function SubnetsCell({ network }: { network: Network }) {
  const { t } = useTranslation();
  const modes = subnetModes(network);
  const ips = useNetworkIps(network, ipamNetwork(network) && modes.length > 0, false);
  if (modes.length === 0) {
    return <span className="text-muted-foreground">{t("networks.addressNone")}</span>;
  }
  return (
    <ul className="flex flex-col gap-1">
      {modes.map((s) => {
        const usage = ips.data?.subnets.find((u) => u.cidr === s.cidr);
        return (
          <li key={s.cidr} className="flex flex-col gap-0.5">
            <span className="text-xs">
              <span className="font-mono">{s.cidr}</span> ·{" "}
              {t(s.dhcp ? "networks.addressDhcp" : "networks.addressStatic")}
            </span>
            {usage && (
              <span className="flex items-center gap-2 text-xs text-muted-foreground">
                {hasUsageBar(usage.size) && <SubnetUsageBar used={usage.used} size={usage.size} />}
                {t("sdn.ips.usedShort", { used: usage.used, size: addressCount(usage.size) })}
              </span>
            )}
          </li>
        );
      })}
    </ul>
  );
}
