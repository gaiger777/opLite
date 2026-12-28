// 영역 만들기 작성기(계획 107 설계 §8.3 — 관리자): 서랍 그릇. [종류 카드 다섯] → [뒷받침(브리지: 노드 브리지 목록에서, 모든
// 노드에 있는지 / physnet: 노드 physnet 목록 / evpn: AS·이웃·VTEP)] → [이름(자동 `bridge-vmbr0`)] → [MTU·태그 범위·설명]. OVN 종류는 SDN이 준비되기
// 전에는 막고 `/sdn` 링크. vxlan·evpn·overlay와 같은 뒷받침의 영역은 클러스터에 하나뿐이라(겹침 키) 이미 있으면 막는다.
import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";

import { type ApiClient, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { NetworkZone, Node, ZoneBacking } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { ChoiceCards, ChoiceList } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { ComposerSpec, CreateCtx, PanelSpec, PickerProps } from "@/composer/types";
import { DraftForm, problemsOf, settled } from "@/networks/create/common";
import { NetworkGuideButton } from "@/networks/guide/NetworkGuideButton";
import { knownBridges, managedName, validBridge } from "@/networks/networks";
import {
  autoZoneName,
  backingKey,
  isVxlan,
  OVN_ZONE_KINDS,
  useZones,
  ZONE_KINDS,
  type ZoneKind,
  ZONES_KEY,
} from "@/networks/zones";
import { knownPhysnets, physnetNodes, validPhysnet } from "@/routing/routing";
import { sdnReady, useSdn } from "@/sdn/sdn";
import { emptyNeighbor, type NeighborForm, peeringErrors, toNeighbors } from "@/routing/bgp/form";
import { NeighborFields } from "@/routing/bgp/NeighborFields";
import { ipFamily, splitList } from "@/sdn/ips";
import { validName } from "@/vms/form";

export interface ZoneForm {
  kind: ZoneKind;
  bridge: string;
  physnet: string;
  /** evpn 영역만 */
  asn: string;
  neighbors: NeighborForm[];
  /** 쉼표로 나눈 VTEP 주소 */
  vteps: string;
  name: string;
  /** 이름을 손으로 바꿨는지(아니면 뒷받침을 따라 자동) */
  named: boolean;
  mtu: string;
  tagStart: string;
  tagEnd: string;
  description: string;
}

export type ZoneRequest = {
  name: string;
  spec: {
    backing: ZoneBacking;
    description?: string;
    mtu?: number;
    tags?: { start: number; end: number };
    evpn?: NetworkZone["spec"]["evpn"];
  };
};

export interface ZoneWorld {
  zones: NetworkZone[];
  nodes: Node[];
  /** SDN을 읽었고 준비되지 않음(읽을 수 없으면 서버에 맡긴다) */
  sdnBlocked: boolean;
}

type Ctx = CreateCtx<ZoneWorld>;

export function backingOf(v: Pick<ZoneForm, "kind" | "bridge" | "physnet">): ZoneBacking {
  switch (v.kind) {
    case "bridge":
      return { kind: "bridge", bridge: v.bridge };
    case "physnet":
      return { kind: "physnet", physnet: v.physnet };
    default:
      return { kind: v.kind };
  }
}

/** 이름 자동(서버 `auto_name` — 겹치면 `-2`…) */
function autoName(v: ZoneForm, zones: readonly NetworkZone[]): string {
  const base = autoZoneName(backingOf(v));
  const taken = new Set(zones.map((z) => z.name));
  if (!taken.has(base)) {
    return base;
  }
  for (let n = 2; ; n++) {
    if (!taken.has(`${base}-${n}`)) {
      return `${base}-${n}`;
    }
  }
}

function named(v: ZoneForm, zones: readonly NetworkZone[]): ZoneForm {
  return v.named ? v : { ...v, name: autoName(v, zones) };
}

/** 서버의 `MAX_VTEPS` */
const MAX_VTEPS = 64;

/** 뒷받침 열쇠가 이미 쓰인 종류(vxlan·evpn·overlay — 클러스터에 하나뿐) */
function taken(kind: ZoneKind, zones: readonly NetworkZone[]): NetworkZone | undefined {
  return isVxlan(kind) || kind === "overlay"
    ? zones.find((z) => backingKey(z.spec.backing) === kind)
    : undefined;
}

/** 노드가 알린 physnet */
const physnetsOf = (nodes: readonly Node[]) => knownPhysnets(nodes);

export function initialZone(world: ZoneWorld): ZoneForm {
  const bridges = knownBridges(world.nodes);
  const kind =
    ZONE_KINDS.find((k) => !taken(k, world.zones) && k === "bridge" && bridges.length > 0) ??
    ZONE_KINDS.find((k) => !taken(k, world.zones)) ??
    "bridge";
  return withKind(
    {
      kind,
      bridge: "",
      physnet: "",
      asn: "",
      neighbors: [emptyNeighbor()],
      vteps: "",
      name: "",
      named: false,
      mtu: "",
      tagStart: "",
      tagEnd: "",
      description: "",
    },
    kind,
    world,
  );
}

const only = (list: readonly string[]) => (list.length === 1 ? list[0]! : "");

export function withKind(v: ZoneForm, kind: ZoneKind, world: ZoneWorld): ZoneForm {
  return named(
    {
      ...v,
      kind,
      bridge: v.bridge || only(knownBridges(world.nodes)),
      physnet: v.physnet || only(physnetsOf(world.nodes)),
      mtu: isVxlan(kind) || kind === "overlay" ? v.mtu : "",
      tagStart: kind === "overlay" ? "" : v.tagStart,
      tagEnd: kind === "overlay" ? "" : v.tagEnd,
    },
    world.zones,
  );
}

const inRange = (value: string, min: number, max: number) =>
  /^\d+$/.test(value) && Number(value) >= min && Number(value) <= max;

export function zoneErrors(v: ZoneForm, world: ZoneWorld): Record<string, string> {
  const found: Record<string, string> = {};
  if (!validName(v.name)) {
    found.name = "forms.name";
  } else if (world.zones.some((z) => z.name === v.name)) {
    found.name = "netCreate.zone.errors.nameTaken";
  }
  if (OVN_ZONE_KINDS.includes(v.kind) && world.sdnBlocked) {
    found.kind = "zones.reason.sdn_not_ready";
  } else if (taken(v.kind, world.zones)) {
    found.kind = "netCreate.zone.errors.oneOnly";
  }
  if (v.kind === "bridge") {
    if (managedName(v.bridge)) {
      found.bridge = "networks.errors.managed";
    } else if (!validBridge(v.bridge)) {
      found.bridge = "networks.errors.bridge";
    }
  }
  if (v.kind === "physnet" && !validPhysnet(v.physnet)) {
    found.physnet = "sdn.physnet.errors.name";
  }
  const key = backingKey(backingOf(v));
  if (
    (v.kind === "bridge" || v.kind === "physnet") &&
    world.zones.some((z) => backingKey(z.spec.backing) === key)
  ) {
    found[v.kind] = "netCreate.zone.errors.backingTaken";
  }
  if ((isVxlan(v.kind) || v.kind === "overlay") && v.mtu !== "" && !inRange(v.mtu, 1280, 9000)) {
    found.mtu = "networks.errors.mtu";
  }
  if (v.kind === "evpn") {
    Object.assign(found, peeringErrors(v));
    const vteps = splitList(v.vteps);
    if (vteps.length === 0 || vteps.length > MAX_VTEPS || vteps.some((ip) => ipFamily(ip) !== 4)) {
      found.vteps = "netCreate.zone.errors.vteps";
    }
  }
  // evpn은 물리망과 이을 VNI를 반드시 정한다.
  if (v.kind === "evpn" || (v.kind !== "overlay" && (v.tagStart !== "" || v.tagEnd !== ""))) {
    const max = isVxlan(v.kind) ? 16777215 : 4094;
    if (
      !inRange(v.tagStart, 1, max) ||
      !inRange(v.tagEnd, 1, max) ||
      Number(v.tagStart) > Number(v.tagEnd)
    ) {
      found.tags = isVxlan(v.kind)
        ? "netCreate.zone.errors.vniRange"
        : "netCreate.zone.errors.vlanRange";
    }
  }
  if (v.description.length > 200) {
    found.description = "sdn.errors.description";
  }
  return found;
}

export function zoneRequest(v: ZoneForm): ZoneRequest {
  const description = v.description.trim();
  return {
    name: v.name,
    spec: {
      backing: backingOf(v),
      ...(description !== "" && { description }),
      ...(v.mtu !== "" && { mtu: Number(v.mtu) }),
      ...(v.tagStart !== "" &&
        v.tagEnd !== "" && {
          tags: { start: Number(v.tagStart), end: Number(v.tagEnd) },
        }),
      ...(v.kind === "evpn" && {
        evpn: {
          asn: Number(v.asn),
          neighbors: toNeighbors(v.neighbors),
          vteps: splitList(v.vteps),
        },
      }),
    },
  };
}

function place(key: string): { at: string; field?: string } {
  const [i, field] = key.split(".");
  if (field) {
    return { at: "evpn", field: `zone-evpn-${i}-${field}` };
  }
  switch (key) {
    case "kind":
      return { at: "kind" };
    case "name":
      return { at: "name", field: "zone-name" };
    case "bridge":
    case "physnet":
      return { at: "backing", field: `zone-${key}` };
    case "asn":
    case "vteps":
      return { at: "evpn", field: `zone-${key}` };
    default:
      return { at: "options", field: `zone-${key === "tags" ? "tag-start" : key}` };
  }
}

export function zoneSpec(
  api: ApiClient,
  queryClient: QueryClient,
  t: TFunction,
): ComposerSpec<ZoneForm, ZoneRequest, ZoneWorld> {
  const panels: PanelSpec<ZoneForm, ZoneWorld>[] = [
    {
      id: "kind",
      title: t("zones.kindColumn"),
      required: true,
      at: { col: 1, row: 1 },
      wide: true,
      summary: (v) => t(`zones.kind.${v.kind}`),
      picker: (p) => <KindCards {...p} />,
    },
    {
      id: "backing",
      title: t("zones.backing"),
      required: true,
      at: { col: 2, row: 1 },
      visible: (v) => v.kind === "bridge" || v.kind === "physnet",
      filled: (v) => (v.kind === "bridge" ? v.bridge : v.physnet) !== "",
      summary: (v) => (v.kind === "bridge" ? v.bridge : v.physnet),
      auto: (v, ctx) => {
        const known =
          v.kind === "bridge" ? knownBridges(ctx.world.nodes) : physnetsOf(ctx.world.nodes);
        const value = v.kind === "bridge" ? v.bridge : v.physnet;
        return known.length === 1 && value === known[0] ? t("composer.why.onlyOne") : null;
      },
      picker: (p) => <BackingPicker {...p} />,
    },
    {
      id: "evpn",
      title: t("netCreate.zone.evpn"),
      required: true,
      at: { col: 2, row: 1 },
      visible: (v) => v.kind === "evpn",
      filled: (v) => v.asn !== "",
      summary: (v) =>
        v.asn &&
        `AS ${v.asn} · ${v.neighbors
          .map((n) => n.address)
          .filter(Boolean)
          .join(", ")}`,
      picker: (p) => <EvpnForm {...p} />,
    },
    {
      id: "name",
      title: t("common.name"),
      required: true,
      at: { col: 1, row: 2 },
      summary: (v) => v.name,
      auto: (v) => (v.named ? null : t("netCreate.zone.why.name")),
      picker: (p) => (
        <DraftForm p={p}>
          {(d, set) => (
            <Field
              id="zone-name"
              label={t("common.name")}
              error={zoneErrors(d, p.ctx.world).name}
              help={t("netCreate.zone.nameHint")}
            >
              {(a11y) => (
                <Input
                  id="zone-name"
                  autoComplete="off"
                  value={d.name}
                  onChange={(e) => set({ name: e.target.value, named: true })}
                  {...a11y}
                />
              )}
            </Field>
          )}
        </DraftForm>
      ),
    },
    {
      id: "options",
      title: t("netCreate.zone.options"),
      at: { col: 2, row: 2 },
      summary: (v) =>
        [
          v.mtu && t("netCreate.mtu", { mtu: v.mtu }),
          v.tagStart &&
            v.tagEnd &&
            t("netCreate.zone.tagRange", { start: v.tagStart, end: v.tagEnd }),
          v.description,
        ]
          .filter(Boolean)
          .join(" · ") || t("netCreate.zone.defaults"),
      picker: (p) => <OptionsForm {...p} />,
    },
  ];
  return {
    id: "network-zone",
    opens: true,
    title: () => t("zones.createTitle"),
    initial: (ctx) => initialZone(ctx.world),
    cols: 2,
    panels,
    links: [
      { from: "kind", to: "backing" },
      { from: "kind", to: "evpn" },
    ],
    problems: (v, ctx) => problemsOf(zoneErrors(v, ctx.world), place),
    request: (v) => zoneRequest(v),
    async submit(req) {
      await call(api.POST("/network-zones", { body: req }));
      await queryClient.invalidateQueries({ queryKey: ZONES_KEY });
      toast.success(t("zones.created", { name: req.name }));
      return { name: req.name, href: `/networks?tab=zones&zone=${encodeURIComponent(req.name)}` };
    },
    sentence: (v) =>
      t("netCreate.zone.sentence", { kind: t(`zones.kind.${v.kind}`), name: v.name || "…" }),
  };
}

function KindCards({ v, ctx, choose }: PickerProps<ZoneForm, ZoneWorld>) {
  const { t } = useTranslation();
  const { sdnBlocked, zones } = ctx.world;
  return (
    <>
      <ChoiceCards
        label={t("zones.kindColumn")}
        choices={ZONE_KINDS.map((k) => {
          const used = taken(k, zones);
          return {
            id: k,
            label: t(`zones.kind.${k}`),
            description: t(`zones.kindHint.${k}`),
            current: v.kind === k,
            reason:
              sdnBlocked && OVN_ZONE_KINDS.includes(k)
                ? t("zones.reason.sdn_not_ready")
                : used
                  ? t("netCreate.zone.errors.oneOnlyNamed", { name: used.name })
                  : undefined,
            onChoose: () => choose(withKind(v, k, ctx.world)),
          };
        })}
      />
      <NetworkGuideButton topic="zone" />
      {sdnBlocked && (
        <p className="text-xs text-muted-foreground">
          {t("sdn.notReadyHint")}{" "}
          <Link to="/sdn" className="font-medium text-foreground underline">
            {t("netCreate.sdnSetUp")}
          </Link>
        </p>
      )}
    </>
  );
}

/** 브리지·physnet 고르기: 노드가 알린 것 목록(몇 노드에 있는지), 없으면 직접 쓰기 */
function BackingPicker(p: PickerProps<ZoneForm, ZoneWorld>) {
  const { t } = useTranslation();
  const { v, ctx, choose } = p;
  const nodes = ctx.world.nodes.filter((n) => !n.spec.witness);
  const bridge = v.kind === "bridge";
  const known = bridge ? knownBridges(nodes) : physnetsOf(nodes);
  const having = (name: string) =>
    bridge
      ? nodes.filter((n) => n.status.bridges.some((b) => b.name === name)).length
      : physnetNodes(nodes, name).length;
  return (
    <>
      {known.length > 0 && (
        <ChoiceList
          label={t(bridge ? "networks.bridge" : "sdn.physnet.name")}
          choices={known.map((name) => {
            const n = having(name);
            const on = t("netCreate.zone.onNodes", { count: n, total: nodes.length });
            return {
              id: name,
              label: name,
              detail: on,
              // 노란 글은 회색 정보를 대신하므로 수도 함께
              warn: n < nodes.length ? `${on} — ${t("netCreate.zone.notOnAll")}` : undefined,
              current: (bridge ? v.bridge : v.physnet) === name,
              onChoose: () =>
                choose(
                  named(bridge ? { ...v, bridge: name } : { ...v, physnet: name }, ctx.world.zones),
                ),
            };
          })}
        />
      )}
      <DraftForm p={p}>
        {(d, set) => (
          <Field
            id={bridge ? "zone-bridge" : "zone-physnet"}
            label={t(bridge ? "netCreate.zone.bridgeOther" : "netCreate.zone.physnetOther")}
            error={zoneErrors(d, ctx.world)[d.kind]}
            help={t(bridge ? "help.networks.bridge" : "sdn.physnet.pickHint")}
          >
            {(a11y) => (
              <Input
                id={bridge ? "zone-bridge" : "zone-physnet"}
                autoComplete="off"
                placeholder={bridge ? "vmbr0" : "ext"}
                value={bridge ? d.bridge : d.physnet}
                onChange={(e) =>
                  set(
                    named(
                      bridge ? { ...d, bridge: e.target.value } : { ...d, physnet: e.target.value },
                      ctx.world.zones,
                    ),
                  )
                }
                {...a11y}
              />
            )}
          </Field>
        )}
      </DraftForm>
    </>
  );
}

/** 물리망과 경로를 주고받는 방법: 노드의 AS, 이웃, VTEP */
function EvpnForm(p: PickerProps<ZoneForm, ZoneWorld>) {
  const { t } = useTranslation();
  return (
    <DraftForm p={p}>
      {(d, set) => {
        const errors = zoneErrors(d, p.ctx.world);
        return (
          <>
            <Field
              id="zone-asn"
              label={t("routerBgp.asn")}
              help={t("netCreate.zone.asnHint")}
              error={errors.asn}
            >
              {(a11y) => (
                <Input
                  id="zone-asn"
                  inputMode="numeric"
                  placeholder="65010"
                  value={d.asn}
                  onChange={(e) => set({ asn: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <NeighborFields
              id="zone-evpn"
              neighbors={d.neighbors}
              errors={errors}
              hint={t("netCreate.zone.neighborHint")}
              onChange={(neighbors) => set({ neighbors })}
            />
            <Field
              id="zone-vteps"
              label={t("netCreate.zone.vteps")}
              help={t("netCreate.zone.vtepsHint")}
              error={errors.vteps}
            >
              {(a11y) => (
                <Input
                  id="zone-vteps"
                  autoComplete="off"
                  placeholder="10.0.0.3, 10.0.0.4"
                  value={d.vteps}
                  onChange={(e) => set({ vteps: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
            <p className="text-xs text-muted-foreground">{t("netCreate.zone.evpnPlain")}</p>
          </>
        );
      }}
    </DraftForm>
  );
}

function OptionsForm(p: PickerProps<ZoneForm, ZoneWorld>) {
  const { t } = useTranslation();
  const world = p.ctx.world;
  return (
    <DraftForm p={p}>
      {(d, set) => {
        const errors = zoneErrors(d, world);
        return (
          <>
            {(isVxlan(d.kind) || d.kind === "overlay") && (
              <Field
                id="zone-mtu"
                label={t("networks.mtuOptional")}
                error={errors.mtu}
                help={t("netCreate.zone.mtuHint")}
                info="networks.mtu"
              >
                {(a11y) => (
                  <Input
                    id="zone-mtu"
                    inputMode="numeric"
                    placeholder={isVxlan(d.kind) ? "1450" : "1442"}
                    value={d.mtu}
                    onChange={(e) => set({ mtu: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            )}
            {d.kind !== "overlay" && (
              <div className="grid grid-cols-2 gap-2">
                <Field
                  id="zone-tag-start"
                  label={t(
                    d.kind === "evpn"
                      ? "netCreate.zone.vniFromRequired"
                      : d.kind === "vxlan"
                        ? "netCreate.zone.vniFrom"
                        : "netCreate.zone.vlanFrom",
                  )}
                  error={errors.tags}
                  help={t(
                    d.kind === "evpn" ? "netCreate.zone.evpnTagsHint" : "netCreate.zone.tagsHint",
                  )}
                >
                  {(a11y) => (
                    <Input
                      id="zone-tag-start"
                      inputMode="numeric"
                      value={d.tagStart}
                      onChange={(e) => set({ tagStart: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
                <Field id="zone-tag-end" label={t("netCreate.zone.tagTo")}>
                  {(a11y) => (
                    <Input
                      id="zone-tag-end"
                      inputMode="numeric"
                      value={d.tagEnd}
                      onChange={(e) => set({ tagEnd: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
              </div>
            )}
            <Field
              id="zone-description"
              label={t("netCreate.zone.descriptionOptional")}
              error={errors.description}
            >
              {(a11y) => (
                <Input
                  id="zone-description"
                  value={d.description}
                  onChange={(e) => set({ description: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          </>
        );
      }}
    </DraftForm>
  );
}

/** 영역 만들기 서랍(네트워크 화면·네트워크 만들기의 영역 패널이 늦게 받는다) */
export function ZoneCreate({
  onClose,
  onCreated,
}: {
  onClose(): void;
  /** 다른 만들기 위에서 연 것: 만든 이름을 받고 닫는다 */
  onCreated?(name: string): void;
}) {
  const api = useApi();
  const queryClient = useQueryClient();
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const zones = useZones();
  const nodes = useList("node");
  const readsSdn = perms.reads("sdn");
  const sdn = useSdn(false, readsSdn);
  const ready = settled(zones) && settled(nodes) && (!readsSdn || sdn.isSuccess || sdn.isError);
  const world: ZoneWorld = {
    zones: zones.data ?? [],
    nodes: nodes.data ?? [],
    sdnBlocked: sdn.isSuccess && !sdnReady(sdn.data),
  };
  const ctx: Ctx = { world, perms, folder: "", ready };
  const spec = useMemo(
    () => zoneSpec(api, queryClient, t),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [api, queryClient, t, i18n.language],
  );
  if (!ready) {
    return null;
  }
  return (
    <Composer
      spec={spec}
      ctx={ctx}
      as="sheet"
      onClose={onClose}
      onCreated={onCreated && ((made) => onCreated(made.name))}
    />
  );
}
