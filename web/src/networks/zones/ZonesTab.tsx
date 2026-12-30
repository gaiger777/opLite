// 네트워크 화면의 영역 탭(계획 107 설계 §8.1, `/networks?tab=zones`): 영역 표(이름·종류·뒷받침·네트워크 수·노드 준비·쓸 수
// 있음)와 상세 서랍(`?zone=<이름>` — 설명·MTU·태그 범위·노드 준비·그 영역의 네트워크·지우기). 만들기 서랍은 화면 머리가 연다.
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";
import { useQueryClient } from "@tanstack/react-query";
import { lazy, Suspense, useState } from "react";

import { call, useApi } from "@/api/client";
import type { Network, NetworkZone } from "@/api/types";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { FactsLine } from "@/components/FactsLine";
import { type RowAction, RowActions, useOpener } from "@/components/RowActions";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { useDrawerParam, useDrawerTarget } from "@/lib/drawerParam";
import { backingLabel, useZones, ZONES_KEY, zoneNetworks } from "@/networks/zones";
import { stateHint } from "@/stateHints/stateHint";

// EVPN 구획(계획 185)은 evpn 영역을 열 때 받는다(문구도 함께).
const EvpnSection = lazy(async () => {
  const [m] = await Promise.all([
    import("@/networks/zones/EvpnSection"),
    import("@/routing/bgp/strings").then((x) => x.loadBgpStrings()),
  ]);
  return { default: m.EvpnSection };
});

/** 영역 상세 서랍의 주소 키(`/networks?zone=vxlan`) */
export const ZONE_PARAM = "zone";

/** 쓸 수 있음 칩(못 쓰면 까닭) */
export function ZoneUsable({ zone }: { zone: NetworkZone }) {
  const { t } = useTranslation();
  const reason = zone.reason ?? "sdn_not_ready";
  return zone.usable ? (
    <StatusChip tone="success">{t("zones.usable")}</StatusChip>
  ) : (
    <StatusChip tone="danger" hint={stateHint(`zone.${reason}`)}>
      {t(`zones.reason.${reason}`)}
    </StatusChip>
  );
}

/** 노드 준비 `n/m`(브리지 영역은 VLAN 인식이 꺼진 노드가 있으면 알림) */
function ZoneNodes({ zone }: { zone: NetworkZone }) {
  const { t } = useTranslation();
  return (
    <span className="flex flex-col">
      <span className="tabular-nums">
        {t("zones.nodesReady", { ready: zone.nodes_ready, total: zone.nodes_total })}
      </span>
      {zone.vlan_aware === false && (
        <span className="text-xs text-muted-foreground">{t("zones.vlanUnaware")}</span>
      )}
    </span>
  );
}

export function ZonesTab({ networks, admin }: { networks: readonly Network[]; admin: boolean }) {
  const { t } = useTranslation();
  const api = useApi();
  const queryClient = useQueryClient();
  const zones = useZones();
  const state = useTableState("network-zones");
  const opener = useOpener();
  const { from } = opener;
  const drawer = useDrawerParam(ZONE_PARAM);
  const opened = useDrawerTarget(drawer, zones.data, {
    back: opener.back,
    opener: opener.ref,
    fallback: "networks-title",
    missing: (name) => t("zones.notFound", { name }),
  });
  const [deleting, setDeleting] = useState<NetworkZone | null>(null);
  const open = (zone: NetworkZone, el: HTMLElement) => from(el, () => drawer.open(zone.name));
  const deleteReason = (zone: NetworkZone) => (zone.networks > 0 ? t("zones.inUse") : null);
  const columns: Column<NetworkZone>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (z) => z.name,
      className: "font-medium",
      cell: (z) => (
        <button
          type="button"
          className="rounded-sm underline-offset-4 outline-none hover:underline focus-visible:ring-2 focus-visible:ring-ring"
          onClick={(e) => open(z, e.currentTarget)}
        >
          {z.name}
        </button>
      ),
    },
    {
      id: "kind",
      header: t("zones.kindColumn"),
      value: (z) => t(`zones.kind.${z.spec.backing.kind}`),
      cell: (z) => t(`zones.kind.${z.spec.backing.kind}`),
    },
    {
      id: "backing",
      header: t("zones.backing"),
      value: (z) => backingLabel(z.spec.backing),
      className: "font-mono text-xs",
      cell: (z) => backingLabel(z.spec.backing) || "—",
    },
    {
      id: "networks",
      header: t("zones.networks"),
      numeric: true,
      value: (z) => z.networks,
      cell: (z) => z.networks,
    },
    {
      id: "nodes",
      header: t("zones.nodes"),
      value: (z) => z.nodes_ready,
      cell: (z) => <ZoneNodes zone={z} />,
    },
    {
      id: "usable",
      header: t("zones.usableColumn"),
      value: (z) => (z.usable ? 1 : 0),
      cell: (z) => <ZoneUsable zone={z} />,
    },
    {
      id: "actions",
      header: t("vms.actions"),
      actions: true,
      cell: (z) => {
        const items: (RowAction | false)[] = [
          admin && {
            id: "delete",
            label: t("common.delete"),
            destructive: true,
            reason: deleteReason(z),
            onSelect: (el) => from(el, () => setDeleting(z)),
          },
        ];
        return <RowActions name={z.name} similar={null} items={items} />;
      },
    },
  ];
  const remove = async (zone: NetworkZone) => {
    await call(api.DELETE("/network-zones/{key}", { params: { path: { key: zone.id } } }));
    await queryClient.invalidateQueries({ queryKey: ZONES_KEY });
    toast.success(t("zones.deleted", { name: zone.name }));
  };
  return (
    <>
      <DataTable<NetworkZone>
        id="network-zones"
        // 줄을 누르면 연다(계획 110-6 — 줄마다 "열기" 단추를 두지 않는다)
        onRowOpen={(z, el) => open(z, el)}
        label={t("zones.title")}
        rows={zones.data ?? []}
        columns={columns}
        rowId={(z) => z.id}
        rowName={(z) => z.name}
        query={zones}
        state={state}
        search={(z) =>
          [z.name, t(`zones.kind.${z.spec.backing.kind}`), backingLabel(z.spec.backing)].join(" ")
        }
        searchLabel={t("zones.search")}
        empty={t("zones.empty")}
        emptyState={<EmptyState title={t("zones.empty")} description={t("zones.emptyHint")} />}
      />
      {opened && (
        <ZoneSheet
          zone={opened}
          networks={zoneNetworks(opened, networks)}
          admin={admin}
          onDelete={() => setDeleting(opened)}
          onClose={drawer.close}
        />
      )}
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(o) => !o && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("zones.deleteTitle", { name: deleting?.name })}
        description={t("zones.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const zone = deleting!;
          await remove(zone);
          if (opened?.id === zone.id) {
            drawer.close();
          }
        }}
      />
    </>
  );
}

/** 영역 상세 서랍: 사실 한 줄 · 노드 준비 · 그 영역의 네트워크 · 지우기(관리자) */
function ZoneSheet({
  zone,
  networks,
  admin,
  onDelete,
  onClose,
}: {
  zone: NetworkZone;
  networks: readonly Network[];
  admin: boolean;
  onDelete(): void;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const tags = zone.spec.tags;
  return (
    <Sheet open onOpenChange={(o) => !o && onClose()}>
      <SheetContent size="lg" className="overflow-y-auto">
        <div className="flex flex-col gap-2 px-4 pt-4 pr-12">
          <SheetTitle className="min-w-0 truncate text-lg">{zone.name}</SheetTitle>
          <SheetDescription asChild>
            <div>
              <FactsLine
                facts={[
                  {
                    label: t("zones.kindColumn"),
                    value: t(`zones.kind.${zone.spec.backing.kind}`),
                  },
                  {
                    label: t("zones.backing"),
                    showLabel: true,
                    value: backingLabel(zone.spec.backing) && (
                      <span className="font-mono text-xs">{backingLabel(zone.spec.backing)}</span>
                    ),
                  },
                  { label: t("networks.mtu"), showLabel: true, value: zone.spec.mtu },
                  {
                    label: t("zones.tags"),
                    showLabel: true,
                    value: tags && `${tags.start}–${tags.end}`,
                  },
                ]}
              />
            </div>
          </SheetDescription>
        </div>
        <div className="flex flex-col gap-6 px-4 pb-4">
          {zone.spec.description && <p className="text-sm">{zone.spec.description}</p>}
          <Section level={3} title={t("zones.nodes")}>
            <div className="flex flex-wrap items-center gap-2 text-sm">
              <ZoneNodes zone={zone} />
              <ZoneUsable zone={zone} />
              {zone.reason === "sdn_not_ready" && (
                <Link to="/sdn" className="underline">
                  {t("zones.sdnSetUp")}
                </Link>
              )}
            </div>
          </Section>
          {zone.spec.evpn && (
            <Suspense fallback={null}>
              <EvpnSection evpn={zone.spec.evpn} />
            </Suspense>
          )}
          <Section level={3} title={t("zones.networksOf", { name: zone.name })}>
            {networks.length === 0 ? (
              <p className="text-sm text-muted-foreground">{t("zones.noNetworks")}</p>
            ) : (
              <ul className="flex flex-col gap-1 text-sm">
                {networks.map((n) => (
                  <li key={n.id}>
                    <Link
                      to={`/networks?network=${encodeURIComponent(n.name)}`}
                      className="underline-offset-4 hover:underline"
                    >
                      {n.name}
                    </Link>
                  </li>
                ))}
              </ul>
            )}
            {/* 읽을 수 없는 폴더의 네트워크도 서버가 센다 */}
            {zone.networks > networks.length && (
              <p className="text-xs text-muted-foreground">
                {t("zones.hiddenNetworks", { count: zone.networks - networks.length })}
              </p>
            )}
          </Section>
          {admin && (
            <div>
              <Button variant="destructive" disabled={zone.networks > 0} onClick={onDelete}>
                {t("common.delete")}
              </Button>
              {zone.networks > 0 && (
                <p className="mt-1 text-xs text-muted-foreground">{t("zones.inUse")}</p>
              )}
            </div>
          )}
        </div>
      </SheetContent>
    </Sheet>
  );
}
