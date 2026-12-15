// 네트워크 만들기 작성기(CX-4, 설계 §11): 서랍 그릇. [종류 카드] → 종류에 따라 [브리지·VLAN]/[VNI(자동)·MTU]/[MTU]/[물리망·VLAN·MTU]
// → [서브넷(SDN·공급자 — 자동 /24·게이트웨이·DHCP·DNS)] + [이름]·[폴더]. SDN이 준비되지 않았으면 종류 카드에 까닭과 "SDN 설정"
// 링크. 요청·검사는 옛 서랍 그대로(`network.ts`), 공급자 네트워크의 서버 경고는 토스트로.
import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link, useSearchParams } from "react-router";
import { toast } from "sonner";
import type { TFunction } from "i18next";

import { type ApiClient, useApi } from "@/api/client";
import { listKey, useList } from "@/api/live";
import type { Network, Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { ChoiceCards } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import { takeDraft } from "@/composer/draft";
import { nameFrom, nextFreeCidr, nextFreeVni } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PanelSpec, PickerProps } from "@/composer/types";
import { useNewFolder } from "@/folders/FolderSelect";
import { errorMessage } from "@/i18n/errors";
import type { CreateParams } from "@/lib/createParam";
import {
  DraftForm,
  folderPanel,
  type FolderOptions,
  problemsOf,
  settled,
} from "@/networks/create/common";
import {
  autoSubnet,
  fromNetwork,
  initialNetwork,
  knownBridges,
  networkErrors,
  type NetworkForm,
  networkFromRequest,
  networkRequest,
  type NetworkRequest,
  withKind,
} from "@/networks/create/network";
import { NetworkGuideButton } from "@/networks/guide/NetworkGuideButton";
import { topicOfKind } from "@/networks/guide/topics";
import { DEFAULT_VXLAN_MTU, type Kind } from "@/networks/networks";
import { DEFAULT_PROVIDER_MTU, knownPhysnets, serverText } from "@/routing/routing";
import { callWarned, DEFAULT_SDN_MTU, sdnReady, useSdn } from "@/sdn/sdn";
import { SubnetsEditor } from "@/sdn/SubnetsEditor";
import { subnetErrors } from "@/sdn/subnets";

export interface NetworkWorld {
  networks: Network[];
  nodes: Node[];
  /** 루트 `cluster.admin`: 브리지·공급자를 만든다 */
  bridges: boolean;
  /** SDN을 읽었고 준비되지 않음(읽을 수 없으면 서버에 맡긴다) */
  sdnBlocked: boolean;
  readsSdn: boolean;
  sdnError: string | null;
  folders: FolderOptions;
  /** 처음 설정 도우미의 네트워크 단계이고 SDN이 준비됨: 종류 기본값이 SDN(계획 92-4) */
  sdnDefault?: boolean;
}

type Ctx = CreateCtx<NetworkWorld>;

/** 칸 열쇠 → 패널·입력 칸 id */
function place(kind: Kind) {
  return (key: string): { at: string; field?: string } => {
    if (key.startsWith("subnets.")) {
      const [, i, field] = key.split(".");
      return { at: "subnets", field: `network-subnet-${i}-${field}` };
    }
    if (key === "kind") {
      return { at: "kind" };
    }
    if (key === "name") {
      return { at: "name", field: "network-name" };
    }
    return { at: kind, field: `network-${key}` };
  };
}

const KINDS: Kind[] = ["bridge", "vxlan", "sdn", "provider"];

const MTU_DEFAULT: Record<Kind, number> = {
  bridge: 0,
  vxlan: DEFAULT_VXLAN_MTU,
  sdn: DEFAULT_SDN_MTU,
  provider: DEFAULT_PROVIDER_MTU,
};

export function networkSpec(
  api: ApiClient,
  queryClient: QueryClient,
  t: TFunction,
  start: (ctx: Ctx) => NetworkForm,
): ComposerSpec<NetworkForm, NetworkRequest, NetworkWorld> {
  const vlanText = (vlan: string) =>
    vlan === "" ? t("netCreate.untagged") : t("netCreate.vlan", { vlan });
  const mtuText = (v: NetworkForm) =>
    v.mtu === ""
      ? t("netCreate.mtuDefault", { mtu: MTU_DEFAULT[v.kind] })
      : t("netCreate.mtu", { mtu: v.mtu });
  const kindIs =
    (...kinds: Kind[]) =>
    (v: NetworkForm) =>
      kinds.includes(v.kind);
  const panels: PanelSpec<NetworkForm, NetworkWorld>[] = [
    {
      id: "kind",
      title: t("networks.kind"),
      required: true,
      at: { col: 1, row: 1 },
      wide: true,
      summary: (v) => t(`networks.kinds.${v.kind}`),
      picker: (p) => <KindCards {...p} />,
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
              error={networkErrors(d, false).name}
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
      id: "bridge",
      title: t("networks.bridge"),
      required: true,
      at: { col: 1, row: 2 },
      visible: kindIs("bridge"),
      filled: (v) => v.bridge !== "",
      summary: (v) => (v.bridge ? `${v.bridge} · ${vlanText(v.vlan)}` : ""),
      auto: (v, ctx) => {
        const known = knownBridges(ctx.world.nodes);
        return known.length === 1 && v.bridge === known[0] ? t("composer.why.onlyOne") : null;
      },
      picker: (p) => <BridgeForm {...p} />,
    },
    {
      id: "vxlan",
      title: t("netCreate.panel.vxlan"),
      required: true,
      at: { col: 1, row: 2 },
      visible: kindIs("vxlan"),
      summary: (v) => `${t("netCreate.vni", { vni: v.vni })} · ${mtuText(v)}`,
      filled: (v) => v.vni !== "",
      auto: (v, ctx) =>
        v.vni === String(nextFreeVni(ctx.world.networks)) ? t("netCreate.why.vni") : null,
      picker: (p) => (
        <DraftForm p={p}>
          {(d, set) => (
            <>
              <Field
                id="network-vni"
                label={t("networks.vni")}
                error={networkErrors(d, false).vni}
                help={t("networks.vniHint")}
              >
                {(a11y) => (
                  <Input
                    id="network-vni"
                    inputMode="numeric"
                    value={d.vni}
                    onChange={(e) => set({ vni: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              <MtuField d={d} set={set} />
            </>
          )}
        </DraftForm>
      ),
    },
    {
      id: "sdn",
      title: t("networks.mtu"),
      at: { col: 1, row: 2 },
      visible: kindIs("sdn"),
      summary: (v) => mtuText(v),
      picker: (p) => <DraftForm p={p}>{(d, set) => <MtuField d={d} set={set} />}</DraftForm>,
    },
    {
      id: "provider",
      title: t("sdn.physnet.name"),
      required: true,
      at: { col: 1, row: 2 },
      visible: kindIs("provider"),
      filled: (v) => v.physnet !== "",
      summary: (v) => (v.physnet ? `${v.physnet} · ${vlanText(v.vlan)} · ${mtuText(v)}` : ""),
      auto: (v, ctx) => {
        const known = knownPhysnets(ctx.world.nodes);
        return known.length === 1 && v.physnet === known[0] ? t("composer.why.onlyOne") : null;
      },
      picker: (p) => <ProviderForm {...p} />,
    },
    {
      id: "subnets",
      title: t("sdn.subnets.title"),
      at: { col: 2, row: 2 },
      wide: true,
      visible: kindIs("sdn", "provider"),
      summary: (v) =>
        v.subnets.length === 0
          ? t("netCreate.noSubnets")
          : v.subnets
              .map((s) => (s.dhcp && !s.cidr.includes(":") ? `${s.cidr} · DHCP` : s.cidr))
              .join(", "),
      auto: (v, ctx) => {
        const free = nextFreeCidr(ctx.world.networks);
        return v.kind === "sdn" && free && v.subnets[0]?.cidr === free.value.cidr
          ? t("composer.why.nextFreeCidr", free.vars)
          : null;
      },
      picker: (p) => <SubnetsForm {...p} />,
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
      ...KINDS.map((k) => ({ from: "kind", to: k })),
      { from: "sdn", to: "subnets" },
      { from: "provider", to: "subnets" },
    ],
    problems: (v, ctx) => problemsOf(networkErrors(v, ctx.world.sdnBlocked), place(v.kind)),
    request: (v) => networkRequest(v),
    fromRequest: (body, v, ctx) => networkFromRequest(body as NetworkRequest, v, ctx.world),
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
    sentence: (v) =>
      t("netCreate.sentence", {
        kind: t(`networks.kinds.${v.kind}`),
        name: v.name || "…",
        context:
          (v.kind === "sdn" || v.kind === "provider") && v.subnets.length > 0
            ? "subnets"
            : undefined,
        subnets: v.subnets.map((s) => s.cidr).join(", "),
      }),
    presets: [
      {
        id: "private",
        label: t("netCreate.preset.private"),
        apply: (v, ctx) => {
          const row = autoSubnet(ctx.world.networks);
          return {
            ...withKind({ ...v, subnets: [] }, "sdn", ctx.world),
            subnets: row ? [row] : [],
          };
        },
      },
      {
        id: "vlan",
        label: t("netCreate.preset.vlan"),
        apply: (v, ctx) => withKind(v, "provider", ctx.world),
      },
      {
        id: "bridge",
        label: t("netCreate.preset.bridge"),
        apply: (v, ctx) => withKind(v, "bridge", ctx.world),
      },
    ],
  };
}

function MtuField({ d, set }: { d: NetworkForm; set(patch: Partial<NetworkForm>): void }) {
  const { t } = useTranslation();
  return (
    <Field
      id="network-mtu"
      label={t("networks.mtuOptional")}
      error={networkErrors(d, false).mtu}
      help={t(
        d.kind === "provider"
          ? "sdn.physnet.mtuHint"
          : d.kind === "sdn"
            ? "sdn.mtuHint"
            : "networks.mtuHint",
      )}
      info="networks.mtu"
    >
      {(a11y) => (
        <Input
          id="network-mtu"
          inputMode="numeric"
          placeholder={String(MTU_DEFAULT[d.kind])}
          value={d.mtu}
          onChange={(e) => set({ mtu: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
}

function VlanField({
  d,
  set,
  help,
}: {
  d: NetworkForm;
  set(patch: Partial<NetworkForm>): void;
  help: string;
}) {
  const { t } = useTranslation();
  return (
    <Field
      id="network-vlan"
      label={t("networks.vlanOptional")}
      error={networkErrors(d, false).vlan}
      help={help}
      info="networks.vlan"
    >
      {(a11y) => (
        <Input
          id="network-vlan"
          inputMode="numeric"
          value={d.vlan}
          onChange={(e) => set({ vlan: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
}

function KindCards({ v, ctx, choose }: PickerProps<NetworkForm, NetworkWorld>) {
  const { t } = useTranslation();
  const { bridges, sdnBlocked, readsSdn, sdnError } = ctx.world;
  const kinds = KINDS.filter((k) => bridges || (k !== "bridge" && k !== "provider"));
  const sdnKind = v.kind === "sdn" || v.kind === "provider";
  return (
    <>
      <ChoiceCards
        label={t("networks.kind")}
        choices={kinds.map((k) => ({
          id: k,
          label: t(`networks.kinds.${k}`),
          description: t(`networks.kindHint.${k}`),
          current: v.kind === k,
          // OVN이 세워지기 전에는 고를 수 없다
          reason:
            sdnBlocked && (k === "sdn" || k === "provider")
              ? t(k === "sdn" ? "sdn.kindNotReady" : "sdn.providerNotReady")
              : undefined,
          onChoose: () => choose(withKind(v, k, ctx.world)),
        }))}
      />
      <NetworkGuideButton topic={topicOfKind(v.kind, v.vlan !== "")} />
      {sdnBlocked && (
        <p className="text-xs text-muted-foreground">
          {t("sdn.notReadyHint")}{" "}
          <Link to="/sdn" className="font-medium text-foreground underline">
            {t("netCreate.sdnSetUp")}
          </Link>
        </p>
      )}
      {!readsSdn && sdnKind && (
        <p className="text-xs text-muted-foreground">{t("sdn.serverChecks")}</p>
      )}
      {sdnError && sdnKind && (
        <p className="text-xs text-muted-foreground">
          {t("sdn.statusUnknown", { error: sdnError })}
        </p>
      )}
    </>
  );
}

function BridgeForm(p: PickerProps<NetworkForm, NetworkWorld>) {
  const { t } = useTranslation();
  const known = knownBridges(p.ctx.world.nodes);
  return (
    <DraftForm p={p}>
      {(d, set) => (
        <>
          <Field
            id="network-bridge"
            label={t("networks.bridge")}
            error={networkErrors(d, false).bridge}
            help={t("help.networks.bridge")}
          >
            {(a11y) => (
              <Input
                id="network-bridge"
                list="network-bridges"
                placeholder="vmbr0"
                autoComplete="off"
                value={d.bridge}
                onChange={(e) => set({ bridge: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          {/* 노드가 알린 브리지를 제안한다. 아직 브리지를 만들지 않은 노드도 있으므로 직접 쓸 수도 있다. */}
          <datalist id="network-bridges">
            {known.map((b) => (
              <option key={b} value={b} />
            ))}
          </datalist>
          <VlanField d={d} set={set} help={t("networks.vlanHint")} />
        </>
      )}
    </DraftForm>
  );
}

function ProviderForm(p: PickerProps<NetworkForm, NetworkWorld>) {
  const { t } = useTranslation();
  const physnets = knownPhysnets(p.ctx.world.nodes);
  return (
    <DraftForm p={p}>
      {(d, set) => (
        <>
          <Field
            id="network-physnet"
            label={t("sdn.physnet.name")}
            error={networkErrors(d, false).physnet}
            help={t(physnets.length > 0 ? "sdn.physnet.pickHint" : "sdn.physnet.noneHint")}
            info="networks.physnet"
          >
            {(a11y) => (
              <Input
                id="network-physnet"
                list="network-physnets"
                placeholder="ext"
                autoComplete="off"
                value={d.physnet}
                onChange={(e) => set({ physnet: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <datalist id="network-physnets">
            {physnets.map((x) => (
              <option key={x} value={x} />
            ))}
          </datalist>
          <VlanField d={d} set={set} help={t("sdn.physnet.vlanHint")} />
          <MtuField d={d} set={set} />
        </>
      )}
    </DraftForm>
  );
}

function SubnetsForm(p: PickerProps<NetworkForm, NetworkWorld>) {
  const provider = p.v.kind === "provider";
  return (
    <DraftForm p={p}>
      {(d, set) => (
        <SubnetsEditor
          id="network-subnet"
          rows={d.subnets}
          errors={subnetErrors(d.subnets, provider)}
          provider={provider}
          onChange={(subnets) => set({ subnets })}
        />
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
  const folder = useNewFolder("network", "network.config");
  const folders = useList("folder");
  const readsSdn = perms.reads("sdn");
  const sdn = useSdn(false, readsSdn);
  const bridges = perms.has("cluster.admin");
  // 처음 설정 도우미의 네트워크 단계(`?setup=network`): SDN이 준비됐으면 종류 기본값이 SDN(계획 92-4 — 설계 §11). 그 판단에
  // SDN 상태를 기다린다. 주소를 바로 본다(`useSetupMode`를 가져오면 첫 화면 묶음이 갈라진다).
  const [params] = useSearchParams();
  const setupSdn = params.get("setup") === "network" && readsSdn;
  const ready =
    settled(networks) &&
    settled(nodes) &&
    settled(folders) &&
    (!setupSdn || sdn.isSuccess || sdn.isError);
  const world: NetworkWorld = {
    networks: networks.data ?? [],
    nodes: nodes.data ?? [],
    bridges,
    sdnBlocked: sdn.isSuccess && !sdnReady(sdn.data),
    readsSdn,
    sdnError: sdn.isError ? errorMessage(t, sdn.error) : null,
    folders: folder.options,
    sdnDefault: setupSdn && sdnReady(sdn.data),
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
        if (!source && c.world.sdnDefault) {
          v = withKind(v, "sdn", c.world);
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
