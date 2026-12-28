// 네트워크 만들기 작성기(CX-4, 계획 107 설계 §8.2): 서랍 그릇. [영역 카드] → [이름] → 종류에 따라 [VLAN]/[VNI(자동)·MTU]/[MTU]
// → [주소(DHCP로 자동·고정 주소·관리 안 함 + 서브넷)] → [폴더]. 종류는 영역이 정한다(종류 카드는 없앰). 못 쓰는 영역은 막고 까닭
// (SDN 준비 안 됨이면 "SDN 설정" 링크), 위임자에게는 vxlan·overlay 영역만, 관리자에게는 "영역 만들기". 요청은 영역 꼴
// (`network.ts`), 공급자 네트워크의 서버 경고는 토스트로.
import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import { lazy, Suspense, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";
import { toast } from "sonner";
import type { TFunction } from "i18next";
import { Plus } from "lucide-react";

import { type ApiClient, call, useApi } from "@/api/client";
import { listKey, useList } from "@/api/live";
import type { Network, NetworkZone } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { ChoiceCards } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import { takeDraft } from "@/composer/draft";
import { nameFrom, nextFreeCidr } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PanelSpec, PickerProps } from "@/composer/types";
import { useNewFolder } from "@/folders/FolderSelect";
import type { CreateParams } from "@/lib/createParam";
import {
  DraftForm,
  folderPanel,
  type FolderOptions,
  problemsOf,
  settled,
} from "@/networks/create/common";
import {
  ADDRESSINGS,
  fromNetwork,
  initialNetwork,
  kindIn,
  networkErrors,
  type NetworkForm,
  networkFromRequest,
  networkRequest,
  type NetworkRequest,
  type NetworkWorldBase,
  pickableZones,
  tagRangeOf,
  withAddressing,
  withZone,
  zoneNamed,
} from "@/networks/create/network";
import { NetworkGuideButton } from "@/networks/guide/NetworkGuideButton";
import { topicOfZoneKind } from "@/networks/guide/topics";
import { DEFAULT_VXLAN_MTU } from "@/networks/networks";
import { backingLabel, isVxlan, suggestVni, type ZoneKind, useZones } from "@/networks/zones";
import { serverText } from "@/routing/routing";
import { callWarned, DEFAULT_SDN_MTU } from "@/sdn/sdn";
import { SubnetsEditor } from "@/sdn/SubnetsEditor";
import { subnetErrors } from "@/sdn/subnets";

const ZoneCreate = lazy(async () => {
  const [m] = await Promise.all([
    import("@/networks/zones/ZoneCreate"),
    import("@/routing/bgp/strings").then((x) => x.loadBgpStrings()),
  ]);
  return { default: m.ZoneCreate };
});

export interface NetworkWorld extends NetworkWorldBase {
  networks: Network[];
  /** 영역 목록을 읽지 못함(옛 서버·권한) — 까닭 글 */
  zonesError: boolean;
  folders: FolderOptions;
  /** 처음 설정 도우미의 네트워크 단계: 오버레이 영역이 쓸 수 있으면 그것(계획 92-4) */
  sdnDefault?: boolean;
}

type Ctx = CreateCtx<NetworkWorld>;

/** 칸 열쇠 → 패널·입력 칸 id */
function place(kind: ZoneKind | undefined) {
  return (key: string): { at: string; field?: string } => {
    if (key.startsWith("subnets")) {
      const [, i, field] = key.split(".");
      return i === undefined
        ? { at: "addressing" }
        : { at: "addressing", field: `network-subnet-${i}-${field}` };
    }
    if (key === "zone") {
      return { at: "zone" };
    }
    if (key === "name") {
      return { at: "name", field: "network-name" };
    }
    const at = isVxlan(kind) ? "vxlan" : kind === "overlay" ? "overlay" : "vlan";
    return { at, field: `network-${key}` };
  };
}

const MTU_DEFAULT: Partial<Record<ZoneKind, number>> = {
  vxlan: DEFAULT_VXLAN_MTU,
  evpn: DEFAULT_VXLAN_MTU,
  overlay: DEFAULT_SDN_MTU,
};

export function networkSpec(
  api: ApiClient,
  queryClient: QueryClient,
  t: TFunction,
  start: (ctx: Ctx) => NetworkForm,
): ComposerSpec<NetworkForm, NetworkRequest, NetworkWorld> {
  const vlanText = (vlan: string) =>
    vlan === "" ? t("netCreate.untagged") : t("netCreate.vlan", { vlan });
  const mtuText = (v: NetworkForm, w: NetworkWorld) => {
    const zone = zoneNamed(w, v.zone);
    const fallback = zone?.spec.mtu ?? MTU_DEFAULT[zone?.spec.backing.kind ?? "vxlan"];
    return v.mtu === ""
      ? t("netCreate.mtuDefault", { mtu: fallback })
      : t("netCreate.mtu", { mtu: v.mtu });
  };
  const kindIs =
    (...kinds: ZoneKind[]) =>
    (v: NetworkForm, ctx: Ctx) => {
      const kind = kindIn(v, ctx.world);
      return kind !== undefined && kinds.includes(kind);
    };
  const panels: PanelSpec<NetworkForm, NetworkWorld>[] = [
    {
      id: "zone",
      title: t("networks.zone"),
      required: true,
      at: { col: 1, row: 1 },
      wide: true,
      filled: (v) => v.zone !== "",
      summary: (v, ctx) => {
        const zone = zoneNamed(ctx.world, v.zone);
        return zone ? `${zone.name} · ${t(`zones.kind.${zone.spec.backing.kind}`)}` : v.zone;
      },
      auto: (v, ctx) => {
        const usable = pickableZones(ctx.world).filter((z) => z.usable);
        return usable.length === 1 && usable[0]!.name === v.zone ? t("composer.why.onlyOne") : null;
      },
      picker: (p) => <ZoneCards {...p} />,
    },
    {
      id: "name",
      title: t("common.name"),
      required: true,
      at: { col: 2, row: 1 },
      summary: (v) => v.name,
      auto: (v, ctx) =>
        v.name === nameFrom("network", { taken: ctx.world.networks.map((n) => n.name) })
          ? t("netCreate.why.name")
          : null,
      picker: (p) => (
        <DraftForm p={p}>
          {(d, set) => (
            <Field
              id="network-name"
              label={t("common.name")}
              error={networkErrors(d, p.ctx.world).name}
              help={t("help.networks.name")}
            >
              {(a11y) => (
                <Input
                  id="network-name"
                  autoComplete="off"
                  value={d.name}
                  onChange={(e) => set({ name: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          )}
        </DraftForm>
      ),
    },
    {
      id: "vlan",
      title: t("netCreate.panel.vlan"),
      at: { col: 1, row: 2 },
      visible: kindIs("bridge", "physnet"),
      summary: (v) => vlanText(v.tag),
      picker: (p) => <VlanForm {...p} />,
    },
    {
      id: "vxlan",
      title: t("netCreate.panel.vxlan"),
      required: true,
      at: { col: 1, row: 2 },
      visible: kindIs("vxlan", "evpn"),
      summary: (v, ctx) => `${t("netCreate.vni", { vni: v.tag })} · ${mtuText(v, ctx.world)}`,
      filled: (v) => v.tag !== "",
      auto: (v, ctx) => {
        const zone = zoneNamed(ctx.world, v.zone);
        return zone && v.tag === String(suggestVni(zone, ctx.world.networks))
          ? t(zone.spec.tags ? "netCreate.why.vniRange" : "netCreate.why.vni")
          : null;
      },
      picker: (p) => (
        <DraftForm p={p}>
          {(d, set) => (
            <>
              <Field
                id="network-tag"
                label={t("networks.vni")}
                error={networkErrors(d, p.ctx.world).tag}
                errorValues={tagRangeOf(d, p.ctx.world)}
                help={t("networks.vniHint")}
              >
                {(a11y) => (
                  <Input
                    id="network-tag"
                    inputMode="numeric"
                    value={d.tag}
                    onChange={(e) => set({ tag: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              <MtuField d={d} set={set} world={p.ctx.world} />
            </>
          )}
        </DraftForm>
      ),
    },
    {
      id: "overlay",
      title: t("networks.mtu"),
      at: { col: 1, row: 2 },
      visible: kindIs("overlay"),
      summary: (v, ctx) => mtuText(v, ctx.world),
      picker: (p) => (
        <DraftForm p={p}>{(d, set) => <MtuField d={d} set={set} world={p.ctx.world} />}</DraftForm>
      ),
    },
    {
      id: "addressing",
      title: t("netCreate.panel.addressing"),
      at: { col: 2, row: 2 },
      wide: true,
      visible: (v) => v.zone !== "",
      summary: (v) =>
        v.addressing === "none"
          ? t("netCreate.addressing.none")
          : [t(`netCreate.addressing.${v.addressing}`), ...v.subnets.map((s) => s.cidr)].join(
              " · ",
            ),
      auto: (v, ctx) => {
        const free = nextFreeCidr(ctx.world.networks);
        return v.addressing !== "none" && free && v.subnets[0]?.cidr === free.value.cidr
          ? t("composer.why.nextFreeCidr", free.vars)
          : null;
      },
      picker: (p) => <AddressingForm {...p} />,
    },
    folderPanel(t("folders.folder"), { col: 1, row: 3 }),
  ];
  return {
    id: "network",
    opens: true,
    title: () => t("networks.createTitle"),
    initial: start,
    cols: 2,
    panels,
    links: [
      { from: "zone", to: "vlan" },
      { from: "zone", to: "vxlan" },
      { from: "zone", to: "overlay" },
      { from: "zone", to: "addressing" },
    ],
    problems: (v, ctx) =>
      problemsOf(networkErrors(v, ctx.world), place(kindIn(v, ctx.world))).map((p) =>
        p.key === "netCreate.errors.tagRange" ? { ...p, values: tagRangeOf(v, ctx.world) } : p,
      ),
    request: (v, ctx) => networkRequest(v, ctx.world),
    fromRequest: (body, v, ctx) =>
      networkFromRequest(body as Parameters<typeof networkFromRequest>[0], v, ctx.world),
    async submit(req) {
      // 공급자 네트워크: physnet이 준비된 노드가 없어도 만들고 `orbivisor-warning`으로 알린다.
      const { warning } = await callWarned(api.POST("/networks", { body: req }));
      // "열기"의 서랍이 목록에서 찾는다 — watch를 기다리지 않고 다시 읽는다
      await queryClient.invalidateQueries({ queryKey: listKey("network") });
      toast.success(t("networks.created", { name: req.name }));
      if (warning) {
        toast.warning(serverText(t, warning));
      }
      return { name: req.name, href: `/networks?network=${encodeURIComponent(req.name)}` };
    },
    sentence: (v, ctx) => {
      const zone = zoneNamed(ctx.world, v.zone);
      return t("netCreate.sentence", {
        kind: zone ? t(`zones.kind.${zone.spec.backing.kind}`) : "…",
        name: v.name || "…",
        context: v.addressing !== "none" && v.subnets.length > 0 ? "subnets" : undefined,
        subnets: v.subnets.map((s) => s.cidr).join(", "),
      });
    },
    presets: [
      {
        // 격리된 사설망: 오버레이(쓸 수 있으면), 아니면 VXLAN + DHCP /24
        id: "private",
        label: t("netCreate.preset.private"),
        apply: (v, ctx) => {
          const zones = pickableZones(ctx.world).filter((z) => z.usable);
          const zone =
            zones.find((z) => z.spec.backing.kind === "overlay") ??
            zones.find((z) => z.spec.backing.kind === "vxlan");
          if (!zone) {
            return v;
          }
          return withAddressing(
            withZone({ ...v, subnets: [] }, zone, ctx.world),
            "dhcp",
            ctx.world,
          );
        },
      },
      {
        // 물리망 VLAN: 첫 bridge·physnet 영역 + VLAN(사람이 번호를 씀) + 관리 안 함
        id: "vlan",
        label: t("netCreate.preset.vlan"),
        apply: (v, ctx) => {
          const zone = physicalZone(ctx.world);
          return zone ? withAddressing(withZone(v, zone, ctx.world), "none", ctx.world) : v;
        },
      },
      {
        // 물리망 고정 주소: bridge 영역 + 고정(서브넷은 실제 LAN — 사람이 씀)
        id: "static",
        label: t("netCreate.preset.static"),
        apply: (v, ctx) => {
          const zone = physicalZone(ctx.world, "bridge");
          return zone
            ? withAddressing({ ...withZone(v, zone, ctx.world), subnets: [] }, "static", ctx.world)
            : v;
        },
      },
    ],
  };
}

/** 첫 물리망 영역(쓸 수 있는 bridge·physnet — `only`면 그 종류만) */
function physicalZone(world: NetworkWorld, only?: ZoneKind): NetworkZone | undefined {
  return pickableZones(world).find(
    (z) =>
      z.usable &&
      (only ? z.spec.backing.kind === only : ["bridge", "physnet"].includes(z.spec.backing.kind)),
  );
}

function MtuField({
  d,
  set,
  world,
}: {
  d: NetworkForm;
  set(patch: Partial<NetworkForm>): void;
  world: NetworkWorld;
}) {
  const { t } = useTranslation();
  const zone = zoneNamed(world, d.zone);
  const kind = zone?.spec.backing.kind;
  return (
    <Field
      id="network-mtu"
      label={t("networks.mtuOptional")}
      error={networkErrors(d, world).mtu}
      help={t(kind === "overlay" ? "sdn.mtuHint" : "networks.mtuHint")}
      info="networks.mtu"
    >
      {(a11y) => (
        <Input
          id="network-mtu"
          inputMode="numeric"
          placeholder={String(zone?.spec.mtu ?? MTU_DEFAULT[kind ?? "vxlan"])}
          value={d.mtu}
          onChange={(e) => set({ mtu: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
}

function VlanForm(p: PickerProps<NetworkForm, NetworkWorld>) {
  const { t } = useTranslation();
  const zone = zoneNamed(p.ctx.world, p.v.zone);
  return (
    <DraftForm p={p}>
      {(d, set) => (
        <>
          <Field
            id="network-tag"
            label={t("networks.vlanOptional")}
            error={networkErrors(d, p.ctx.world).tag}
            errorValues={tagRangeOf(d, p.ctx.world)}
            help={t(
              zone?.spec.backing.kind === "physnet" ? "sdn.physnet.vlanHint" : "networks.vlanHint",
            )}
            info="networks.vlan"
          >
            {(a11y) => (
              <Input
                id="network-tag"
                inputMode="numeric"
                value={d.tag}
                onChange={(e) => set({ tag: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          {/* 태그 네트워크는 브리지의 VLAN 인식이 있어야 한다(설계 §2.4 `vlan_aware`) */}
          {d.tag !== "" && zone?.vlan_aware === false && (
            <p className="text-xs text-warning-fg">
              {t("netCreate.vlanUnaware", { bridge: backingLabel(zone.spec.backing) })}
            </p>
          )}
        </>
      )}
    </DraftForm>
  );
}

/** 영역 카드(설계 §8.2): 이름·종류·설명·노드 준비, 못 쓰면 까닭. 관리자에게는 "영역 만들기" */
function ZoneCards({ v, ctx, choose }: PickerProps<NetworkForm, NetworkWorld>) {
  const { t } = useTranslation();
  const { bridges, zonesError } = ctx.world;
  const zones = pickableZones(ctx.world);
  const chosen = zoneNamed(ctx.world, v.zone);
  const api = useApi();
  // 여기서 만든 영역: 새 목록을 읽어 그 영역을 고른다
  const made = async (name: string) => {
    const list = await call(api.GET("/network-zones"));
    const zone = list.items.find((z) => z.name === name);
    if (zone) {
      choose(withZone(v, zone, { ...ctx.world, zones: list.items }));
    }
  };
  const sdnBlocked = zones.some((z) => z.reason === "sdn_not_ready");
  return (
    <>
      {zones.length > 0 ? (
        <ChoiceCards
          label={t("networks.zone")}
          choices={zones.map((z) => ({
            id: z.id,
            label: z.name,
            description: [
              t(`zones.kind.${z.spec.backing.kind}`) +
                (backingLabel(z.spec.backing) ? ` · ${backingLabel(z.spec.backing)}` : ""),
              z.spec.description || t(`zones.kindHint.${z.spec.backing.kind}`),
            ].join(" — "),
            when: t("zones.nodesReady", { ready: z.nodes_ready, total: z.nodes_total }),
            current: v.zone === z.name,
            reason: z.usable ? undefined : t(`zones.reason.${z.reason ?? "sdn_not_ready"}`),
            onChoose: () => choose(withZone(v, z, ctx.world)),
          }))}
        />
      ) : (
        <p className="text-sm text-muted-foreground">
          {t(
            zonesError
              ? "netCreate.zonesUnknown"
              : bridges
                ? "netCreate.noZonesAdmin"
                : "netCreate.noZones",
          )}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <NetworkGuideButton
          topic={chosen ? topicOfZoneKind(chosen.spec.backing.kind, v.tag !== "") : "zone"}
        />
        {bridges && <ZoneCreateButton onCreated={(name) => void made(name)} />}
      </div>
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

/** "영역 만들기" 단추: 영역 만들기 서랍을 이 창 위에 연다(창의 React 자식이라 고르기 창을 닫지 않는다) */
function ZoneCreateButton({ onCreated }: { onCreated(name: string): void }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLButtonElement>(null);
  return (
    <>
      <button
        ref={ref}
        type="button"
        aria-haspopup="dialog"
        className="flex items-center gap-1.5 rounded-md px-2 py-1 text-sm font-medium text-muted-foreground hover:bg-muted hover:text-foreground"
        onClick={() => setOpen(true)}
      >
        <Plus className="size-4" aria-hidden />
        {t("zones.createTitle")}
      </button>
      {open && (
        <Suspense fallback={null}>
          <ZoneCreate
            onClose={() => {
              setOpen(false);
              ref.current?.focus();
            }}
            onCreated={(name) => {
              setOpen(false);
              onCreated(name);
            }}
          />
        </Suspense>
      )}
    </>
  );
}

/** 주소 셋(설계 §8.2)과 서브넷 */
function AddressingForm(p: PickerProps<NetworkForm, NetworkWorld>) {
  const { t } = useTranslation();
  const world = p.ctx.world;
  const kind = kindIn(p.v, world);
  const provider = kind === "physnet";
  const kernel = kind === "bridge" || isVxlan(kind);
  const physical = kind === "bridge" || kind === "physnet" || kind === "evpn";
  return (
    <DraftForm p={p}>
      {(d, set) => (
        <>
          <ChoiceCards
            label={t("netCreate.panel.addressing")}
            focus={false}
            choices={ADDRESSINGS.map((a) => ({
              id: a,
              label: t(`netCreate.addressing.${a}`),
              description: t(`netCreate.addressingHint.${a}`, {
                context: kind === "overlay" || kind === "physnet" ? "ovn" : undefined,
              }),
              when:
                physical && a === "static"
                  ? t("netCreate.addressingWhen.static")
                  : physical && a === "dhcp"
                    ? t("netCreate.addressingWhen.dhcp")
                    : undefined,
              current: d.addressing === a,
              onChoose: () => set(withAddressing(d, a, world)),
            }))}
          />
          {d.addressing !== "none" && (
            <SubnetsEditor
              id="network-subnet"
              rows={d.subnets}
              errors={subnetErrors(d.subnets, provider)}
              provider={provider}
              kernel={kernel}
              dhcpFixed
              onChange={(subnets) => set({ subnets })}
            />
          )}
          {d.addressing !== "none" && d.subnets.length === 0 && (
            <p className="text-xs text-destructive">{t("netCreate.errors.subnetNeeded")}</p>
          )}
          <NetworkGuideButton topic="addressing" />
        </>
      )}
    </DraftForm>
  );
}

/**
 * 네트워크 만들기 서랍(목록 화면이 늦게 받는다). 목록을 다 읽은 뒤 그린다(기본값을 셈하려고). `start`는 무엇에서 시작하나:
 * 프리셋·비슷하게(원본 키 — id나 이름)·넘겨받은 초안.
 */
export function NetworkCreate({
  start = {},
  onClose,
  onCreated,
}: {
  start?: CreateParams;
  onClose(): void;
  /** 다른 화면 위에서 연 것(VM 만들기): 만든 네트워크 이름을 받고 닫는다 */
  onCreated?(name: string): void;
}) {
  const queryClient = useQueryClient();
  const api = useApi();
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const networks = useList("network");
  const nodes = useList("node");
  const zones = useZones();
  const folder = useNewFolder("network", "network.config");
  const folders = useList("folder");
  const bridges = perms.has("cluster.admin");
  // 처음 설정 도우미의 네트워크 단계(`?setup=network`): 오버레이 영역이 쓸 수 있으면 그것(계획 92-4 — 설계 §11). 주소를 바로
  // 본다(`useSetupMode`를 가져오면 첫 화면 묶음이 갈라진다).
  const [params] = useSearchParams();
  const ready = settled(networks) && settled(nodes) && settled(folders) && settled(zones);
  const world: NetworkWorld = {
    networks: networks.data ?? [],
    nodes: nodes.data ?? [],
    zones: zones.data ?? [],
    zonesError: zones.isError,
    bridges,
    folders: folder.options,
    sdnDefault: params.get("setup") === "network",
  };
  const ctx: Ctx = { world, perms, folder: folder.value, ready };
  const { preset, from, draft } = start;
  const spec = useMemo(
    () => {
      const s = networkSpec(api, queryClient, t, (c) => {
        const drafted = draft ? takeDraft<Partial<NetworkForm>>("network", draft) : null;
        const source = from
          ? c.world.networks.find((n) => n.id === from || n.name === from)
          : undefined;
        let v = source ? fromNetwork(source, c.world, c.folder) : initialNetwork(c.world, c.folder);
        const overlay = pickableZones(c.world).find(
          (z) => z.usable && z.spec.backing.kind === "overlay",
        );
        if (!source && c.world.sdnDefault && overlay) {
          v = withZone(v, overlay, c.world);
        }
        const chosen = s.presets?.find((x) => x.id === preset);
        if (chosen) {
          v = chosen.apply(v, c);
        }
        return drafted ? { ...v, ...drafted } : v;
      });
      if (!bridges) {
        s.presets = s.presets?.filter((x) => x.id === "private");
      }
      return s;
    },
    // 문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [api, queryClient, t, i18n.language, bridges],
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
      draft={draft}
      onCreated={onCreated && ((made) => onCreated(made.name))}
    />
  );
}
