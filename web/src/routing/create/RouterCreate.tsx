// 라우터 만들기 작성기(CX-4, 설계 §11): 서랍 그릇. 위 [외부 망(공급자) · SNAT] → 가운데 [라우터: 이름·설명] → 아래 [안쪽 망
// 여럿 고르기]를 선으로 — 토폴로지 그림과 같은 생김. 외부 망이 하나뿐이면 그것(자동), 공급자 망이 없으면 외부 창 안의 빠른 카드로
// 먼저 만든다(한 겹만 — 루트 `cluster.admin`). 요청은 옛 서랍 그대로.
import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import type { TFunction } from "i18next";

import { api } from "@/api/client";
import { listKey, useList } from "@/api/live";
import type { Network, Node } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ChoiceList, MultiPick } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import { QuickCreate } from "@/composer/QuickCreate";
import { uniqueName } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PickerProps } from "@/composer/types";
import { useNewFolder } from "@/folders/FolderSelect";
import {
  DraftForm,
  folderPanel,
  type FolderOptions,
  problemsOf,
  settled,
} from "@/networks/create/common";
import { useAttachable } from "@/routing/attachable";
import {
  knownPhysnets,
  MAX_INTERFACES,
  refreshRouting,
  serverText,
  useRouters,
  validPhysnet,
} from "@/routing/routing";
import { callWarned } from "@/sdn/sdn";
import { emptySubnetRow, subnetErrors, toSubnet } from "@/sdn/subnets";
import { validName } from "@/vms/form";

/** 서버의 `MAX_DESCRIPTION` */
const MAX_DESCRIPTION = 200;

export interface RouterForm {
  name: string;
  description: string;
  /** 외부(공급자) 네트워크 이름, 없으면 "" */
  external: string;
  snat: boolean;
  interfaces: string[];
  folder: string;
}

export type RouterRequest = {
  name: string;
  spec: {
    folder?: string;
    description?: string;
    external?: { network: string; snat?: boolean };
    interfaces?: { network: string }[];
  };
};

export interface RouterWorld {
  routers: string[];
  networks: Network[];
  nodes: Node[];
  /** 붙일 수 있는 안쪽 망(오버레이 SDN, 서브넷 있음, 다른 라우터 것 아님, `network.config`) */
  interfaces: Network[];
  /** 외부가 될 수 있는 공급자 망(서브넷 있음, `network.assign`) */
  externals: Network[];
  /** 루트 `cluster.admin`: 공급자 망을 먼저 만들 수 있다 */
  admin: boolean;
  folders: FolderOptions;
}

type Ctx = CreateCtx<RouterWorld>;

/** 옛 서랍의 검사 그대로 */
export function routerErrors(v: RouterForm): Record<string, string> {
  const found: Record<string, string> = {};
  if (!validName(v.name)) {
    found.name = "forms.name";
  }
  if (v.description.length > MAX_DESCRIPTION) {
    found.description = "router.errors.description";
  }
  if (v.interfaces.length > MAX_INTERFACES) {
    found.interfaces = "router.errors.tooMany";
  }
  return found;
}

/** 옛 서랍이 보내던 `POST /routers` 본문 그대로 */
export function routerRequest(v: RouterForm): RouterRequest {
  const { name, description, external, snat, interfaces, folder } = v;
  return {
    name,
    spec: {
      ...(folder && { folder }),
      ...(description !== "" && { description }),
      ...(external !== "" && { external: { network: external, ...(!snat && { snat: false }) } }),
      ...(interfaces.length > 0 && { interfaces: interfaces.map((network) => ({ network })) }),
    },
  };
}

/** 첫 값: 이름 `router`(겹치면 `-2`…), 외부 망이 하나뿐이면 그것(SNAT 켬) */
export function initialRouter(
  world: Pick<RouterWorld, "routers" | "externals">,
  folder: string,
): RouterForm {
  return {
    name: uniqueName("router", world.routers),
    description: "",
    external: world.externals.length === 1 ? world.externals[0]!.name : "",
    snat: true,
    interfaces: [],
    folder,
  };
}

const cidrs = (n: Network) => (n.spec.subnets ?? []).map((s) => s.cidr).join(", ");

export function routerSpec(
  t: TFunction,
  queryClient: QueryClient,
  start: (ctx: Ctx) => RouterForm,
): ComposerSpec<RouterForm, RouterRequest, RouterWorld> {
  const place = (key: string) =>
    key === "interfaces"
      ? { at: "interfaces" }
      : { at: "router", field: key === "name" ? "router-name" : "router-description" };
  return {
    id: "router",
    opens: true,
    title: () => t("router.createTitle"),
    initial: start,
    cols: 2,
    panels: [
      {
        id: "external",
        title: t("router.external"),
        at: { col: 1, row: 1 },
        wide: true,
        summary: (v) =>
          v.external === ""
            ? t("router.noExternal")
            : `${v.external} · ${t("router.snat")} ${t(v.snat ? "router.on" : "router.off")}`,
        auto: (v, ctx) =>
          ctx.world.externals.length === 1 && v.external === ctx.world.externals[0]!.name
            ? t("composer.why.onlyOne")
            : null,
        picker: (p) => <ExternalPicker {...p} />,
      },
      {
        id: "router",
        title: t("netCreate.router.panel"),
        required: true,
        at: { col: 1, row: 2 },
        summary: (v) => v.name,
        auto: (v, ctx) =>
          v.name === uniqueName("router", ctx.world.routers) ? t("netCreate.router.why") : null,
        picker: (p) => (
          <DraftForm p={p}>
            {(d, set) => {
              const errors = routerErrors(d);
              return (
                <>
                  <Field
                    id="router-name"
                    label={t("common.name")}
                    error={errors.name}
                    help={t("help.routers.name")}
                  >
                    {(a11y) => (
                      <Input
                        id="router-name"
                        autoComplete="off"
                        value={d.name}
                        onChange={(e) => set({ name: e.target.value })}
                        {...a11y}
                      />
                    )}
                  </Field>
                  <Field
                    id="router-description"
                    label={t("router.descriptionOptional")}
                    error={errors.description}
                    help={t("help.routers.description")}
                  >
                    {(a11y) => (
                      <Input
                        id="router-description"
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
        ),
      },
      {
        id: "interfaces",
        title: t("router.interfaces"),
        at: { col: 1, row: 3 },
        wide: true,
        summary: (v) =>
          v.interfaces.length === 0 ? t("netCreate.router.noInterfaces") : v.interfaces.join(", "),
        picker: ({ v, ctx, set }) =>
          ctx.world.interfaces.length === 0 ? (
            <p className="text-xs text-muted-foreground">{t("router.noAttachable")}</p>
          ) : (
            <>
              <p className="text-xs text-muted-foreground">{t("router.interfacesHint")}</p>
              <MultiPick
                label={t("router.interfaces")}
                items={ctx.world.interfaces.map((n) => ({
                  id: n.name,
                  label: n.name,
                  detail: cidrs(n),
                }))}
                value={v.interfaces}
                onChange={(interfaces) => set({ ...v, interfaces })}
              />
            </>
          ),
      },
      folderPanel(t("folders.folder"), { col: 2, row: 2 }),
    ],
    links: [
      { from: "external", to: "router" },
      { from: "router", to: "interfaces" },
    ],
    problems: (v) => problemsOf(routerErrors(v), place),
    request: (v) => routerRequest(v),
    async submit(req) {
      const { data, warning } = await callWarned(api.POST("/routers", { body: req }));
      await refreshRouting(queryClient);
      toast.success(t("router.created", { name: req.name }));
      if (warning) {
        toast.warning(serverText(t, warning));
      }
      return { name: req.name, href: `/routers?open=${encodeURIComponent(data.id)}` };
    },
    sentence: (v) =>
      t("netCreate.router.sentence", {
        name: v.name || "…",
        external: v.external || t("router.noExternal"),
        count: v.interfaces.length,
      }),
  };
}

function ExternalPicker({ v, ctx, set, choose }: PickerProps<RouterForm, RouterWorld>) {
  const { t } = useTranslation();
  const { externals, admin } = ctx.world;
  return (
    <>
      <p className="text-xs text-muted-foreground">{t("router.externalHint")}</p>
      {v.external !== "" && (
        <div className="flex items-center gap-2">
          <Checkbox
            id="router-external-snat"
            checked={v.snat}
            onCheckedChange={(on) => set({ ...v, snat: on === true })}
          />
          <Label htmlFor="router-external-snat">{t("router.snatLabel")}</Label>
        </div>
      )}
      {v.external !== "" && !v.snat && (
        <p className="text-xs text-muted-foreground">{t("router.snatOffHint")}</p>
      )}
      <ChoiceList
        label={t("router.external")}
        choices={[
          {
            id: "",
            label: t("router.noExternal"),
            detail: t("router.noExternalHint"),
            current: v.external === "",
            onChoose: () => choose({ ...v, external: "" }),
          },
          // 지금 외부가 목록에 없어도(막 만든 것) 고른 값을 보인다
          ...[
            ...externals.map((n) => n.name),
            ...(v.external && !externals.some((n) => n.name === v.external) ? [v.external] : []),
          ].map((name) => {
            const n = externals.find((x) => x.name === name);
            return {
              id: name,
              label: name,
              detail: n ? cidrs(n) : undefined,
              current: v.external === name,
              onChoose: () => choose({ ...v, external: name }),
            };
          }),
        ]}
      />
      {externals.length === 0 && admin && (
        <NewExternal ctx={ctx} onCreated={(name) => choose({ ...v, external: name, snat: true })} />
      )}
    </>
  );
}

interface NewExternalForm {
  name: string;
  physnet: string;
  cidr: string;
}

/**
 * 공급자 망 먼저 만들기(설계 §6 "패널 안 먼저 만들기" — 한 겹만): 이름·물리 망(노드에 하나뿐이면 그것)·서브넷 CIDR. 만들면
 * 바로 외부로 골라진다. 게이트웨이는 서버가 첫 주소로 정하고, 유동 IP 범위는 네트워크 화면에서 더한다.
 */
function NewExternal({ ctx, onCreated }: { ctx: Ctx; onCreated(name: string): void }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const physnets = knownPhysnets(ctx.world.nodes);
  const errors = (f: NewExternalForm) => {
    const found: Record<string, string> = {};
    if (!validName(f.name)) {
      found.name = "forms.name";
    }
    if (!validPhysnet(f.physnet)) {
      found.physnet = "sdn.physnet.errors.name";
    }
    const subnet = subnetErrors([{ ...emptySubnetRow(true), cidr: f.cidr }], true);
    if (Object.keys(subnet).length > 0) {
      found.cidr = Object.values(subnet)[0]!;
    }
    return found;
  };
  return (
    <div className="flex flex-col gap-2 border-t pt-3">
      <p className="text-xs text-muted-foreground">{t("netCreate.router.noExternal")}</p>
      <QuickCreate<NewExternalForm>
        title={t("netCreate.router.newExternal")}
        openLabel={t("netCreate.router.newExternal")}
        initial={() => ({
          name: uniqueName(
            "ext",
            ctx.world.networks.map((n) => n.name),
          ),
          physnet: physnets.length === 1 ? physnets[0]! : "",
          cidr: "",
        })}
        fields={(f, set) => (
          <>
            <Field id="router-ext-name" label={t("common.name")}>
              <Input
                id="router-ext-name"
                autoComplete="off"
                value={f.name}
                onChange={(e) => set({ name: e.target.value })}
              />
            </Field>
            <Field id="router-ext-physnet" label={t("sdn.physnet.name")}>
              <Input
                id="router-ext-physnet"
                placeholder="ext"
                value={f.physnet}
                onChange={(e) => set({ physnet: e.target.value })}
              />
            </Field>
            <Field id="router-ext-cidr" label={t("sdn.subnets.cidr")}>
              <Input
                id="router-ext-cidr"
                placeholder="203.0.113.0/24"
                value={f.cidr}
                onChange={(e) => set({ cidr: e.target.value })}
              />
            </Field>
          </>
        )}
        problem={(f) => {
          const first = Object.values(errors(f))[0];
          return first ? t(first) : null;
        }}
        onCreate={async (f) => {
          const { warning } = await callWarned(
            api.POST("/networks", {
              body: {
                name: f.name,
                spec: {
                  sdn: { provider: { physnet: f.physnet } },
                  subnets: [toSubnet({ ...emptySubnetRow(true), cidr: f.cidr }, true)],
                },
              },
            }),
          );
          await queryClient.invalidateQueries({ queryKey: listKey("network") });
          toast.success(t("networks.created", { name: f.name }));
          if (warning) {
            toast.warning(serverText(t, warning));
          }
          onCreated(f.name);
        }}
      />
    </div>
  );
}

/** 라우터 만들기 서랍(목록 화면이 늦게 받는다). 목록을 다 읽은 뒤 그린다. */
export function RouterCreate({ onClose }: { onClose(): void }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const folder = useNewFolder("network", "network.config");
  const folders = useList("folder");
  const networks = useList("network");
  const nodes = useList("node");
  const routers = useRouters();
  const { interfaces, externals } = useAttachable();
  const ready = settled(networks) && settled(nodes) && settled(folders) && settled(routers);
  const world: RouterWorld = {
    routers: (routers.data ?? []).map((r) => r.name),
    networks: networks.data ?? [],
    nodes: nodes.data ?? [],
    interfaces,
    externals,
    admin: perms.has("cluster.admin"),
    folders: folder.options,
  };
  const ctx: Ctx = { world, perms, folder: folder.value, ready };
  const spec = useMemo(
    () => routerSpec(t, queryClient, (c) => initialRouter(c.world, c.folder)),
    // 문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language, queryClient],
  );
  if (!ready) {
    return null;
  }
  return <Composer spec={spec} ctx={ctx} as="sheet" onClose={onClose} />;
}
