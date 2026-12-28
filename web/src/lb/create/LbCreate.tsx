// 부하 분산기 작성기(CX-4, 설계 §11): 서랍 그릇, 만들기와 고치기가 같다(설계 §4.8). [이름]·[폴더], [VIP 망]·[VIP(자동 — 서버가
// 할당 범위에서 다음 빈 주소)] → 듣개마다 [듣개: 프로토콜·포트·건강] → [대상 VM: 여럿 고르기(닿는 NIC만, 막힌 것은 까닭) ·
// 주소] 두 패널이 한 줄로, 끝의 "＋"가 듣개를 더한다. [바깥 VIP]·[출발지 고정]. 요청·검사는 옛 서랍 그대로(고치기는 바꾼 칸만 `PATCH` +
// `If-Match`, 바깥 VIP는 바꿨을 때만).
import { type QueryClient, useQueryClient } from "@tanstack/react-query";
import { X } from "lucide-react";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";
import type { TFunction } from "i18next";

import { api } from "@/api/client";
import { useList } from "@/api/live";
import type { Network, Node, Vm } from "@/api/types";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { InfoButton } from "@/components/InfoButton";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceList, MultiPick } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import { takeDraft } from "@/composer/draft";
import { uniqueName } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PanelSpec, PickerProps } from "@/composer/types";
import { useNewFolder } from "@/folders/FolderSelect";
import type { CreateParams } from "@/lib/createParam";
import { type AutoscaleForm, autoscaleForm, checkAutoscale } from "@/lb/autoscale/autoscale";
import { AutoscaleFields } from "@/lb/autoscale/AutoscaleFields";
import {
  allMembers,
  checkListeners,
  type LbProtocol,
  type ListenerRow,
  listenerName,
  listenerRows,
  type LoadBalancer,
  type MemberChoice,
  type MemberRow,
  memberChoices,
  memberNetworks,
  MAX_LISTENERS,
  MAX_RULES,
  newListener,
  refreshLbs,
  type RuleRow,
  useLoadBalancers,
  vipNetworks,
} from "@/lb/lb";
import { checkProxy, type ProxyForm, proxyForm, proxySupport, sameProxy } from "@/lb/proxy/proxy";
import { ProxyFields } from "@/lb/proxy/ProxyFields";
import {
  DraftForm,
  folderPanel,
  type FolderOptions,
  problemsOf,
  settled,
} from "@/networks/create/common";
import {
  type RoutedNetwork,
  type Router,
  routedOf,
  serverText,
  useRouted,
  useRouters,
} from "@/routing/routing";
import { ipFamily } from "@/sdn/ips";
import { type CertChoice, tlsReady, useCertChoices } from "@/lb/tls/api";
import { callWarned } from "@/sdn/sdn";
import { validName } from "@/vms/form";

export interface LbForm {
  name: string;
  description: string;
  folder: string;
  /** VIP 네트워크 */
  network: string;
  /** 비면 서버가 할당 범위에서 다음 빈 주소 */
  vip: string;
  external: boolean;
  externalIp: string;
  affinity: string;
  /** 자동 확장(만들 때만 — 만든 뒤에는 서랍의 칸). 끄면 null */
  autoscale: AutoscaleForm | null;
  /** 프록시 VM으로 나누기(계획 178-2). SDN으로 바로 나누면 null */
  proxy: ProxyForm | null;
  rows: ListenerRow[];
}

export interface LbWorld {
  /** 고치는 것(만들기는 null) */
  lb: LoadBalancer | null;
  lbs: string[];
  /** VIP 망이 될 수 있는 것(만들 때는 `network.assign`이 있는 것) */
  candidates: Network[];
  routed: RoutedNetwork[];
  routers: Router[] | undefined;
  vms: Vm[];
  /** NIC의 VM에 `vm.config`가 있는지 */
  configures(vm: Vm): boolean;
  folders: FolderOptions;
  /** 프록시를 켤 수 있는지 볼 노드(읽을 수 없으면 undefined) */
  nodes: Node[] | undefined;
  /** 프록시 VM을 둘 수 있는 VM 폴더와 첫 값 */
  vmFolders: FolderOptions;
  vmFolder: string;
  /** TLS 리스너에 붙일 수 있는 인증서(계획 178-3) */
  certificates: CertChoice[];
}

type Ctx = CreateCtx<LbWorld>;

export type LbRequest =
  | { kind: "create"; body: { name: string; spec: Record<string, unknown> } }
  | { kind: "edit"; key: string; revision: number; body: Record<string, unknown> };

/** VIP 망의 라우터 외부(읽을 수 없으면 빈 글). 고칠 때는 LB가 이미 가진 외부 이름 */
function externalOf(v: LbForm, w: Pick<LbWorld, "lb" | "routed">): string | undefined {
  return routedOf(w.routed, v.network)?.external || w.lb?.spec.external?.network;
}

/** 고칠 때는 바깥 VIP 칸을 사용자가 바꿨을 때만 보낸다(리뷰 2 웹 #1) */
function externalChanged(v: LbForm, lb: LoadBalancer | null): boolean {
  return (
    lb === null ||
    v.external !== (lb.spec.external !== undefined) ||
    (v.external && v.externalIp.trim() !== (lb.spec.external?.ip ?? ""))
  );
}

/** 자동 확장이 복제할 수 있는 것: 고른 대상 VM(id, 이름). 볼 수 없는 VM은 뺀다. */
function autoscaleSources(v: LbForm, vms: readonly Vm[]): [string, string][] {
  const chosen = new Set(v.rows.flatMap((r) => allMembers(r).map((m) => m.vm)));
  return vms
    .filter((vm) => chosen.has(vm.id))
    .map((vm): [string, string] => [vm.id, vm.name])
    .sort((a, b) => a[1].localeCompare(b[1]));
}

/** 대상에서 뺀 VM은 고르지 않은 것으로 본다. */
function checkedAutoscale(v: LbForm, a: AutoscaleForm) {
  const target = v.rows.some((r) => allMembers(r).some((m) => m.vm === a.source));
  return checkAutoscale(target ? a : { ...a, source: "" });
}

/** 옛 서랍의 검사 그대로: 칸 열쇠 → 번역 키(듣개는 `checkListeners`의 `l<i>.…`) */
export function lbErrors(v: LbForm, w: Pick<LbWorld, "lb" | "routed">): Record<string, string> {
  const found: Record<string, string> = {};
  const changed = externalChanged(v, w.lb);
  if (!w.lb && !validName(v.name)) {
    found.name = "forms.name";
  }
  if (v.network === "") {
    found.network = "lb.errors.network";
  }
  if (v.vip.trim() !== "" && ipFamily(v.vip.trim()) !== 4) {
    found.vip = "lb.errors.vip";
  }
  if (changed && v.external && !externalOf(v, w)) {
    found.external = "lb.errors.noExternal";
  }
  if (changed && v.external && v.externalIp.trim() !== "" && ipFamily(v.externalIp.trim()) !== 4) {
    found.externalIp = "lb.errors.vip";
  }
  const aff = v.affinity.trim();
  if (aff !== "" && !(/^\d+$/.test(aff) && Number(aff) >= 1 && Number(aff) <= 65535)) {
    found.affinity = "lb.errors.affinity";
  }
  Object.assign(found, checkListeners(v.rows, v.proxy !== null).errors);
  if (v.proxy) {
    for (const [key, msg] of Object.entries(checkProxy(v.proxy).errors)) {
      found[`proxy.${key}`] = msg;
    }
  }
  if (!w.lb && v.autoscale) {
    for (const [key, msg] of Object.entries(checkedAutoscale(v, v.autoscale).errors)) {
      found[`autoscale.${key}`] = msg;
    }
  }
  return found;
}

/** 옛 서랍이 보내던 요청 그대로(만들기 `POST`, 고치기 바꾼 칸 `PATCH`) */
export function lbRequest(v: LbForm, w: Pick<LbWorld, "lb" | "routed">): LbRequest {
  const listeners = checkListeners(v.rows, v.proxy !== null).listeners;
  const proxy = v.proxy ? checkProxy(v.proxy).value : undefined;
  const aff = v.affinity.trim();
  const ext = externalOf(v, w);
  const externalSpec =
    v.external && ext
      ? { network: ext, ...(v.externalIp.trim() !== "" && { ip: v.externalIp.trim() }) }
      : undefined;
  if (w.lb) {
    return {
      kind: "edit",
      key: w.lb.id,
      revision: w.lb.revision,
      body: {
        description: v.description.trim(),
        ...(externalChanged(v, w.lb) && { external: externalSpec ?? null }),
        listeners,
        affinity_secs: aff === "" ? null : Number(aff),
        ...(!sameProxy(proxy, w.lb.spec.proxy) && { proxy: proxy ?? null }),
      },
    };
  }
  return {
    kind: "create",
    body: {
      name: v.name,
      spec: {
        network: v.network,
        listeners,
        ...(v.folder && { folder: v.folder }),
        ...(v.description.trim() !== "" && { description: v.description.trim() }),
        ...(v.vip.trim() !== "" && { vip: v.vip.trim() }),
        ...(externalSpec && { external: externalSpec }),
        ...(aff !== "" && { affinity_secs: Number(aff) }),
        ...(proxy && { proxy }),
        ...(v.autoscale && { autoscale: checkedAutoscale(v, v.autoscale).value }),
      },
    },
  };
}

/** 첫 값: 이름 `lb`(겹치면 `-2`…), VIP 망은 첫 후보, 듣개 tcp/80 + 건강 검사 */
export function initialLb(w: Pick<LbWorld, "lbs" | "candidates">, folder: string): LbForm {
  return {
    name: uniqueName("lb", w.lbs),
    description: "",
    folder,
    network: w.candidates[0]?.name ?? "",
    vip: "",
    external: false,
    externalIp: "",
    affinity: "",
    autoscale: null,
    proxy: null,
    rows: [newListener()],
  };
}

/** 고치기: 지금 LB 그대로 */
export function lbForm(lb: LoadBalancer): LbForm {
  return {
    name: lb.name,
    description: lb.spec.description ?? "",
    folder: lb.spec.folder ?? "",
    network: lb.spec.network,
    vip: lb.spec.vip ?? "",
    external: lb.spec.external !== undefined,
    externalIp: lb.spec.external?.ip ?? "",
    affinity: lb.spec.affinity_secs?.toString() ?? "",
    autoscale: lb.spec.autoscale ? autoscaleForm(lb.spec.autoscale) : null,
    proxy: lb.spec.proxy ? proxyForm(lb.spec.proxy) : null,
    rows: listenerRows(lb.spec.listeners),
  };
}

/** 비슷하게 만들기: 같은 망·듣개·멤버·바깥 VIP 켬, 이름은 겹치지 않게, VIP·바깥 주소는 비워 서버가 다음 빈 것을. 자동 확장은 베끼지 않는다 */
export function fromLb(lb: LoadBalancer, w: Pick<LbWorld, "lbs">): LbForm {
  return {
    ...lbForm(lb),
    name: uniqueName(lb.name, w.lbs),
    vip: "",
    externalIp: "",
    autoscale: null,
  };
}

const choiceLabel = (t: TFunction, c: MemberChoice) =>
  t("lb.nicLabel", { vm: c.vm.name, n: c.index + 1, network: c.network, ip: c.ip ?? "—" });

/** VIP 망에서 닿는 NIC 멤버 후보(막힌 것은 까닭) */
function choicesOf(v: LbForm, w: LbWorld): MemberChoice[] {
  if (v.network === "") {
    return [];
  }
  const reachable = memberNetworks(v.network, w.routers, w.routed);
  return memberChoices(reachable, w.vms).map((c) =>
    c.reason || w.configures(c.vm) ? c : { ...c, reason: { key: "lb.why.denied" } },
  );
}

/** 칸 열쇠 → 패널·칸 id */
function place(edit: boolean) {
  return (key: string): { at: string; field?: string } => {
    const m = /^l(\d+)\.(.+)$/.exec(key);
    if (m) {
      const [, i, rest] = m;
      return {
        at: /^(m\d|r\d|members|rules)/.test(rest!) ? `targets-${i}` : `listener-${i}`,
        // 줄 전체의 오류는 들어갈 칸이 없다
        field: /(^|\.)(members|rules|health|certificates)$/.test(rest!)
          ? undefined
          : `lb-${key.replaceAll(".", "-")}`,
      };
    }
    if (key === "proxy.rules") {
      return { at: "proxy" };
    }
    if (key.startsWith("proxy.")) {
      return { at: "proxy", field: `lb-proxy-${key.slice("proxy.".length)}` };
    }
    if (key.startsWith("autoscale.")) {
      return { at: "autoscale", field: `lb-autoscale-${key.slice("autoscale.".length)}` };
    }
    switch (key) {
      case "name":
        return { at: "name", field: "lb-name" };
      case "network":
        return { at: "network" };
      case "vip":
        return { at: "vip", field: "lb-vip" };
      case "external":
        return { at: "external" };
      case "externalIp":
        return { at: "external", field: "lb-external-ip" };
      case "affinity":
        return { at: "affinity", field: "lb-affinity" };
      default:
        return { at: edit ? "description" : "listener-0" };
    }
  };
}

/** 듣개는 VIP 망 아래에 한 줄씩(오른쪽 옆이 그 듣개의 대상 VM). 나누는 방식, 자동 확장, 바깥 VIP·출발지 고정은 그 아래 */
const LISTENER_ROW = 3;
const PROXY_ROW = LISTENER_ROW + MAX_LISTENERS + 1;
const AUTOSCALE_ROW = PROXY_ROW + 1;
const LAST_ROW = AUTOSCALE_ROW + 1;

export function lbSpec(
  t: TFunction,
  queryClient: QueryClient,
  lb: LoadBalancer | null,
  start: (ctx: Ctx) => LbForm,
): ComposerSpec<LbForm, LbRequest, LbWorld> {
  const edit = lb !== null;
  const slot = (i: number) => ({ col: 1, row: LISTENER_ROW + i });
  const listenerPanels: PanelSpec<LbForm, LbWorld>[] = Array.from(
    { length: MAX_LISTENERS },
    (_, i) => ({
      id: `listener-${i}`,
      title: t("lb.listenerN", { n: i + 1 }),
      at: slot(i),
      wide: true,
      visible: (v) => i < v.rows.length,
      summary: (v) => listenerSummary(t, v.rows[i]),
      picker: (p) => <ListenerPicker {...p} index={i} />,
    }),
  );
  const targetPanels: PanelSpec<LbForm, LbWorld>[] = Array.from(
    { length: MAX_LISTENERS },
    (_, i) => ({
      id: `targets-${i}`,
      title: i === 0 ? t("netCreate.lb.targets") : t("netCreate.lb.targetsN", { n: i + 1 }),
      at: { col: 2, row: LISTENER_ROW + i },
      wide: true,
      visible: (v) => i < v.rows.length,
      filled: (v) => i < v.rows.length && allMembers(v.rows[i]!).length > 0,
      summary: (v, ctx) => targetSummary(t, v.rows[i], ctx.world.vms),
      picker: (p) => <TargetPicker {...p} index={i} />,
    }),
  );
  // 더하기 칸: 듣개 줄 끝 자리(i = 듣개 수)
  const addPanels: PanelSpec<LbForm, LbWorld>[] = Array.from({ length: MAX_LISTENERS }, (_, i) => ({
    id: `listener-add-${i}`,
    title: t("lb.addListener"),
    add: true,
    at: slot(i),
    visible: (v) => v.rows.length === i,
    summary: () => t("netCreate.lb.addHint"),
    picker: (p) => <AddListener {...p} />,
  }));
  return {
    id: "load-balancer",
    title: () => (lb ? t("lb.editTitle", { name: lb.name }) : t("lb.createTitle")),
    initial: start,
    cols: 2,
    panels: [
      {
        id: "name",
        title: t("common.name"),
        required: true,
        at: { col: 1, row: 1 },
        visible: () => !edit,
        summary: (v) => v.name,
        auto: (v, ctx) =>
          v.name === uniqueName("lb", ctx.world.lbs) ? t("netCreate.lb.why") : null,
        picker: (p) => <NameForm {...p} withName />,
      },
      {
        id: "description",
        title: t("lb.descriptionOptional"),
        at: { col: 1, row: 1 },
        visible: () => edit,
        summary: (v) => v.description || t("netCreate.none"),
        picker: (p) => <NameForm {...p} withName={false} />,
      },
      {
        // 폴더는 만들 때만(옛 서랍과 같음)
        ...folderPanel<LbForm, LbWorld>(t("folders.folder"), { col: 2, row: 1 }),
        visible: (_v, ctx) => !edit && ctx.world.folders.any,
      },
      {
        id: "network",
        title: t("lb.vipNetwork"),
        required: true,
        at: { col: 1, row: 2 },
        summary: (v) => v.network,
        auto: (v, ctx) =>
          !edit && ctx.world.candidates.length === 1 && v.network === ctx.world.candidates[0]!.name
            ? t("composer.why.onlyOne")
            : null,
        picker: ({ v, ctx, choose }) => (
          <>
            <p className="text-xs text-muted-foreground">
              {edit ? t("netCreate.lb.fixed") : t("lb.vipNetworkHint")}
            </p>
            {!edit && (
              <ChoiceList
                label={t("lb.vipNetwork")}
                empty={t("lb.noVipNetwork")}
                choices={ctx.world.candidates.map((n) => ({
                  id: n.name,
                  label: n.name,
                  detail: (n.spec.subnets ?? []).map((s) => s.cidr).join(", "),
                  current: v.network === n.name,
                  // 망을 바꾸면 VIP를 비운다(전과 같음)
                  onChoose: () => choose({ ...v, network: n.name, vip: "" }),
                }))}
              />
            )}
          </>
        ),
      },
      {
        id: "vip",
        title: t("lb.vip"),
        at: { col: 2, row: 2 },
        summary: (v) => v.vip || t("netCreate.lb.vipAuto"),
        auto: (v) => (!edit && v.vip === "" ? t("netCreate.lb.vipWhy") : null),
        picker: (p) =>
          edit ? (
            <p className="text-xs text-muted-foreground">{t("netCreate.lb.fixed")}</p>
          ) : (
            <DraftForm p={p}>
              {(d, set) => (
                <Field
                  id="lb-vip"
                  label={t("lb.vipOptional")}
                  error={lbErrors(d, p.ctx.world).vip}
                  help={t("lb.vipHint")}
                  info="lb.vip"
                >
                  {(a11y) => (
                    <Input
                      id="lb-vip"
                      placeholder="10.0.0.50"
                      value={d.vip}
                      onChange={(e) => set({ vip: e.target.value })}
                      {...a11y}
                    />
                  )}
                </Field>
              )}
            </DraftForm>
          ),
      },
      ...listenerPanels.flatMap((p, i) => [p, targetPanels[i]!]),
      ...addPanels,
      {
        id: "proxy",
        title: t("lbProxy.title"),
        at: { col: 1, row: PROXY_ROW, span: 2 },
        wide: true,
        summary: (v) =>
          v.proxy
            ? t("lbProxy.summary", {
                n: v.proxy.count,
                vcpus: v.proxy.vcpus,
                memory: v.proxy.memory,
              })
            : t("lbProxy.sdn"),
        picker: (p) => <ProxyPicker {...p} />,
      },
      {
        id: "autoscale",
        title: t("lbAutoscale.title"),
        at: { col: 1, row: AUTOSCALE_ROW, span: 2 },
        wide: true,
        visible: () => !edit,
        summary: (v, ctx) => autoscaleSummary(t, v, ctx.world.vms),
        picker: (p) => <AutoscalePicker {...p} />,
      },
      {
        id: "external",
        title: t("lb.externalVip"),
        at: { col: 1, row: LAST_ROW },
        summary: (v, ctx) =>
          v.external
            ? `${externalOf(v, ctx.world) ?? "?"}${v.externalIp ? ` · ${v.externalIp}` : ""}`
            : t("lb.noExternal"),
        picker: (p) => <ExternalForm {...p} />,
      },
      {
        id: "affinity",
        title: t("lb.affinity"),
        at: { col: 2, row: LAST_ROW },
        summary: (v) =>
          v.affinity ? t("lb.affinitySecs", { secs: v.affinity }) : t("lb.affinityOff"),
        picker: (p) => (
          <DraftForm p={p}>
            {(d, set) => (
              <Field
                id="lb-affinity"
                label={t("lb.affinityOptional")}
                error={lbErrors(d, p.ctx.world).affinity}
                help={t("lb.affinityHint")}
                info="lb.affinity"
              >
                {(a11y) => (
                  <Input
                    id="lb-affinity"
                    inputMode="numeric"
                    value={d.affinity}
                    onChange={(e) => set({ affinity: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            )}
          </DraftForm>
        ),
      },
    ],
    // VIP 망 → VIP, VIP 망 → 듣개 1 → 듣개 2 …, 듣개 → 그 대상 VM(곧은 선)
    links: [
      { from: "network", to: "vip" },
      ...Array.from({ length: MAX_LISTENERS }, (_, i) => ({
        from: i === 0 ? "network" : `listener-${i - 1}`,
        to: `listener-${i}`,
      })),
      ...Array.from({ length: MAX_LISTENERS }, (_, i) => ({
        from: `listener-${i}`,
        to: `targets-${i}`,
      })),
    ],
    problems: (v, ctx) => problemsOf(lbErrors(v, ctx.world), place(edit)),
    request: (v, ctx) => lbRequest(v, ctx.world),
    // 도우미 초안(CX-12): 만들기 본문을 고치기 값 꼴로 읽고, 주지 않은 칸은 기본값
    fromRequest: (body, v) => {
      const { name, spec } = body as Pick<LoadBalancer, "name" | "spec">;
      const read = lbForm({ name, spec } as LoadBalancer);
      return {
        ...read,
        name: name || v.name,
        network: read.network || v.network,
        folder: read.folder || v.folder,
        rows: read.rows.length > 0 ? read.rows : v.rows,
      };
    },
    async submit(req) {
      let warning: string | null;
      let name: string;
      if (req.kind === "edit") {
        ({ warning } = await callWarned(
          api.PATCH("/load-balancers/{key}", {
            params: { path: { key: req.key }, header: { "If-Match": req.revision } },
            body: req.body,
          }),
        ));
        name = lb!.name;
        toast.success(t("lb.saved", { name }));
      } else {
        const created = await callWarned(api.POST("/load-balancers", { body: req.body as never }));
        warning = created.warning;
        name = req.body.name;
        toast.success(t("lb.created", { name, vip: created.data.spec.vip ?? "" }));
      }
      if (warning) {
        // 경고는 `; `로 이은 여러 문장이다(멤버 보안 그룹·바깥 VIP의 게이트웨이).
        for (const w of warning.split("; ")) {
          toast.warning(serverText(t, w));
        }
      }
      await refreshLbs(queryClient);
      return { name };
    },
    sentence: (v, ctx) =>
      t("netCreate.lb.sentence", {
        name: v.name || "…",
        network: v.network || "…",
        vip: v.vip || ctx.world.lb?.spec.vip || t("netCreate.lb.vipNext"),
        count: v.rows.length,
      }),
    presets: edit
      ? undefined
      : [
          {
            id: "web",
            label: t("netCreate.lb.preset.web"),
            apply: (v) => ({
              ...v,
              rows: [{ ...newListener(), members: v.rows[0]?.members ?? [] }],
            }),
          },
          {
            id: "https",
            label: t("netCreate.lb.preset.https"),
            apply: (v) => ({
              ...v,
              rows: [
                {
                  ...newListener(),
                  port: "443",
                  members: (v.rows[0]?.members ?? []).map((m) => ({ ...m, port: "443" })),
                },
              ],
            }),
          },
        ],
  };
}

function listenerSummary(t: TFunction, row: ListenerRow | undefined): string {
  if (!row) {
    return "";
  }
  const head = `${listenerName({ protocol: row.protocol, port: Number(row.port) || 0 }).toUpperCase()}`;
  return [
    head,
    ...(row.tls ? ["TLS"] : []),
    ...(row.http ? ["HTTP"] : []),
    ...(row.health ? [t("lb.healthOn")] : []),
  ].join(" · ");
}

/** 대상 수와 이름:포트(볼 수 없는 VM은 MAC) */
function targetSummary(t: TFunction, row: ListenerRow | undefined, vms: readonly Vm[]): string {
  const rules =
    row?.http && row.rules.length > 0
      ? ` · ${t("lbProxy.ruleCount", { count: row.rules.length })}`
      : "";
  if (row?.http && row.redirect) {
    return t("lbProxy.redirected");
  }
  if (!row || row.members.length === 0) {
    return `${t("netCreate.lb.noMembers")}${rules}`;
  }
  const names = row.members.map((m) => {
    const name = m.vm ? (vms.find((vm) => vm.id === m.vm)?.name ?? m.mac) : m.ip;
    return `${name || "?"}:${m.port}`;
  });
  return `${t("netCreate.lb.members", { count: names.length })} · ${names.join(", ")}${rules}`;
}

function autoscaleSummary(t: TFunction, v: LbForm, vms: readonly Vm[]): string {
  const a = v.autoscale;
  if (!a) {
    return t("lbAutoscale.off");
  }
  const metrics = [
    ...(a.useCpu ? [t("lbAutoscale.cpuAt", { n: a.cpu })] : []),
    ...(a.useMemory ? [t("lbAutoscale.memoryAt", { n: a.memory })] : []),
  ].join(t("lbAutoscale.or"));
  const vm = autoscaleSources(v, vms).find(([id]) => id === a.source)?.[1] ?? "?";
  return t("lbAutoscale.summary", { vm, max: a.max, metrics });
}

/** 나누는 방식: SDN(L4)이나 프록시 VM(HTTP 규칙) */
function ProxyPicker(p: PickerProps<LbForm, LbWorld>) {
  const { t } = useTranslation();
  const { nodes, vmFolders, vmFolder } = p.ctx.world;
  const support = proxySupport(nodes);
  const blocked =
    support === "old-nodes"
      ? "lbProxy.oldNodes"
      : support === "no-host"
        ? "lbProxy.noHost"
        : !vmFolders.root && vmFolders.inside.length === 0
          ? "lbProxy.noFolder"
          : null;
  return (
    <DraftForm p={p}>
      {(d, set) => {
        const errors = lbErrors(d, p.ctx.world);
        return (
          <div className="flex flex-col gap-3">
            <p className="text-xs text-muted-foreground">{t("lbProxy.intro")}</p>
            <div role="radiogroup" aria-label={t("lbProxy.title")} className="flex flex-col gap-3">
              {(["sdn", "proxy"] as const).map((mode) => (
                <div key={mode} className="flex flex-col gap-1">
                  <Label className="flex items-center gap-2">
                    <input
                      type="radio"
                      name="lb-mode"
                      className="accent-primary"
                      checked={(d.proxy ? "proxy" : "sdn") === mode}
                      disabled={mode === "proxy" && blocked !== null && !d.proxy}
                      aria-describedby={`lb-mode-${mode}`}
                      onChange={() =>
                        set({ proxy: mode === "proxy" ? proxyForm(undefined, vmFolder) : null })
                      }
                    />
                    {t(`lbProxy.${mode}`)}
                  </Label>
                  <p id={`lb-mode-${mode}`} className="pl-6 text-xs text-muted-foreground">
                    {t(`lbProxy.${mode}Hint`)}
                    {mode === "proxy" && blocked && ` ${t(blocked)}`}
                  </p>
                </div>
              ))}
            </div>
            {errors["proxy.rules"] && (
              <p className="text-xs text-destructive">{t(errors["proxy.rules"])}</p>
            )}
            {d.proxy && (
              <ProxyFields
                form={d.proxy}
                set={(change) => set({ proxy: { ...d.proxy!, ...change } })}
                errors={checkProxy(d.proxy).errors}
                folders={vmFolders}
              />
            )}
          </div>
        );
      }}
    </DraftForm>
  );
}

/** 자동 확장 켜기와 설정(만든 뒤에는 서랍의 "자동 확장" 칸). 복제할 VM은 고른 대상 VM 중 하나 */
function AutoscalePicker(p: PickerProps<LbForm, LbWorld>) {
  const { t } = useTranslation();
  const choices = autoscaleSources(p.v, p.ctx.world.vms);
  return (
    <DraftForm p={p}>
      {(d, set) => {
        const a = d.autoscale;
        const { source, ...errors } = a ? checkedAutoscale(d, a).errors : {};
        return (
          <div className="flex flex-col gap-3">
            <p className="text-xs text-muted-foreground">
              {t(choices.length === 0 ? "lbAutoscale.noSource" : "lbAutoscale.intro")}
            </p>
            <div className="flex items-center gap-2">
              <Checkbox
                id="lb-autoscale"
                checked={a !== null}
                disabled={choices.length === 0 && a === null}
                onCheckedChange={(on) =>
                  set({
                    autoscale:
                      on === true
                        ? autoscaleForm(
                            undefined,
                            choices.length === 1 ? choices[0]![0] : undefined,
                          )
                        : null,
                  })
                }
              />
              <Label htmlFor="lb-autoscale">{t("lbAutoscale.turnOn")}</Label>
            </div>
            {a && (
              <AutoscaleFields
                id="lb-autoscale"
                form={a}
                set={(change) => set({ autoscale: { ...a, ...change } })}
                errors={{ ...errors, ...(p.tried && source && { source }) }}
                choices={choices}
              />
            )}
          </div>
        );
      }}
    </DraftForm>
  );
}

function NameForm(p: PickerProps<LbForm, LbWorld> & { withName: boolean }) {
  const { t } = useTranslation();
  return (
    <DraftForm p={p}>
      {(d, set) => (
        <>
          {p.withName && (
            <Field
              id="lb-name"
              label={t("common.name")}
              error={lbErrors(d, p.ctx.world).name}
              help={t("help.lb.name")}
            >
              {(a11y) => (
                <Input
                  id="lb-name"
                  autoComplete="off"
                  value={d.name}
                  onChange={(e) => set({ name: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          )}
          <Field
            id="lb-description"
            label={t("lb.descriptionOptional")}
            help={t("help.lb.description")}
          >
            {(a11y) => (
              <Input
                id="lb-description"
                maxLength={200}
                value={d.description}
                onChange={(e) => set({ description: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        </>
      )}
    </DraftForm>
  );
}

function ExternalForm(p: PickerProps<LbForm, LbWorld>) {
  const { t } = useTranslation();
  return (
    <DraftForm p={p}>
      {(d, set) => {
        const ext = externalOf(d, p.ctx.world);
        const routedExternal = routedOf(p.ctx.world.routed, d.network)?.external;
        const errors = lbErrors(d, p.ctx.world);
        return (
          <>
            <div className="flex items-center gap-2">
              <Checkbox
                id="lb-external"
                checked={d.external}
                disabled={!ext && !d.external}
                onCheckedChange={(on) => set({ external: on === true })}
              />
              <Label htmlFor="lb-external">
                {ext
                  ? t("lb.externalOn", { network: ext })
                  : routedExternal === ""
                    ? t("lb.externalHidden")
                    : t("lb.externalNone")}
              </Label>
            </div>
            {errors.external && <p className="text-xs text-destructive">{t(errors.external)}</p>}
            {d.external && ext && (
              <Field
                id="lb-external-ip"
                label={t("lb.externalIpOptional")}
                error={errors.externalIp}
                help={t("lb.externalIpHint")}
                info="fip.page"
              >
                {(a11y) => (
                  <Input
                    id="lb-external-ip"
                    placeholder="203.0.113.130"
                    value={d.externalIp}
                    onChange={(e) => set({ externalIp: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            )}
          </>
        );
      }}
    </DraftForm>
  );
}

/** 듣개 더하기: 프로토콜·포트(같은 것이 있으면 다음 포트) */
function AddListener({ v, choose }: PickerProps<LbForm, LbWorld>) {
  const { t } = useTranslation();
  const taken = new Set(v.rows.map((r) => `${r.protocol}/${r.port}`));
  let port = 80;
  while (taken.has(`tcp/${port}`)) {
    port = port === 80 ? 443 : port + 1;
  }
  return (
    <DraftForm<{ protocol: LbProtocol; port: string }>
      p={{
        v: { protocol: "tcp", port: String(port) },
        choose: (d) => choose({ ...v, rows: [...v.rows, { ...newListener(), ...d }] }),
      }}
    >
      {(d, set) => (
        <div className="grid grid-cols-[auto_1fr] items-end gap-2">
          <p className="col-span-full text-xs text-muted-foreground">{t("help.lb.listeners")}</p>
          <Field id="lb-new-protocol" label={t("lb.protocol")}>
            {(a11y) => (
              <NativeSelect
                id="lb-new-protocol"
                value={d.protocol}
                onChange={(e) => set({ protocol: e.target.value as LbProtocol })}
                {...a11y}
              >
                <NativeSelectOption value="tcp">TCP</NativeSelectOption>
                <NativeSelectOption value="udp">UDP</NativeSelectOption>
              </NativeSelect>
            )}
          </Field>
          <Field id="lb-new-port" label={t("lb.vipPort")}>
            {(a11y) => (
              <Input
                id="lb-new-port"
                inputMode="numeric"
                value={d.port}
                onChange={(e) => set({ port: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
        </div>
      )}
    </DraftForm>
  );
}

/** 듣개 하나: 프로토콜·포트·건강 검사, 빼기 */
function ListenerPicker({ index: i, ...p }: PickerProps<LbForm, LbWorld> & { index: number }) {
  const { t } = useTranslation();
  const { lb } = p.ctx.world;
  return (
    <DraftForm p={p}>
      {(d, set) => {
        const row = d.rows[i]!;
        const errors = lbErrors(d, p.ctx.world);
        const setRow = (patch: Partial<ListenerRow>) =>
          set({ rows: d.rows.map((r, j) => (j === i ? { ...r, ...patch } : r)) });
        return (
          <div className="flex flex-col gap-3">
            <div className="grid grid-cols-[auto_minmax(6rem,1fr)] items-start gap-2">
              <Field
                id={`lb-l${i}-protocol`}
                label={t("lb.protocol")}
                error={errors[`l${i}.protocol`]}
                help={t("help.lb.protocol")}
              >
                {(a11y) => (
                  <NativeSelect
                    id={`lb-l${i}-protocol`}
                    value={row.protocol}
                    onChange={(e) => setRow({ protocol: e.target.value as LbProtocol })}
                    {...a11y}
                  >
                    <NativeSelectOption value="tcp">TCP</NativeSelectOption>
                    <NativeSelectOption value="udp">UDP</NativeSelectOption>
                  </NativeSelect>
                )}
              </Field>
              <Field
                id={`lb-l${i}-port`}
                label={t("lb.vipPort")}
                error={errors[`l${i}.port`]}
                help={t("help.lb.vipPort")}
              >
                {(a11y) => (
                  <Input
                    id={`lb-l${i}-port`}
                    inputMode="numeric"
                    value={row.port}
                    onChange={(e) => setRow({ port: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            </div>
            <div className="flex items-center gap-2">
              <Checkbox
                id={`lb-l${i}-health`}
                checked={row.health}
                onCheckedChange={(on) => setRow({ health: on === true })}
              />
              <Label htmlFor={`lb-l${i}-health`}>{t("lb.healthOn")}</Label>
              <InfoButton topic="lb.health" label={t("lb.healthOn")} line={t("help.lb.health")} />
            </div>
            {row.health && (
              <div className="grid grid-cols-2 gap-2">
                {(
                  [
                    ["interval", "lb.interval", "help.lb.interval"],
                    ["timeout", "lb.timeout", "help.lb.timeout"],
                    ["rise", "lb.rise", "help.lb.rise"],
                    ["fall", "lb.fall", "help.lb.fall"],
                  ] as const
                ).map(([k, l, h]) => (
                  <Field key={k} id={`lb-l${i}-${k}`} label={t(l)} help={t(h)}>
                    {(a11y) => (
                      <Input
                        id={`lb-l${i}-${k}`}
                        inputMode="numeric"
                        value={row[k]}
                        onChange={(e) => setRow({ [k]: e.target.value })}
                        {...a11y}
                      />
                    )}
                  </Field>
                ))}
                {errors[`l${i}.health`] && (
                  <p className="col-span-full text-xs text-destructive">
                    {t(errors[`l${i}.health`]!)}
                  </p>
                )}
                {(d.proxy || row.httpPath !== "") && (
                  <div className="col-span-full">
                    <Field
                      id={`lb-l${i}-httpPath`}
                      label={t("lbProxy.httpPath")}
                      error={errors[`l${i}.httpPath`]}
                      help={t("lbProxy.httpPathHint")}
                    >
                      {(a11y) => (
                        <Input
                          id={`lb-l${i}-httpPath`}
                          placeholder="/healthz"
                          value={row.httpPath}
                          onChange={(e) => setRow({ httpPath: e.target.value })}
                          {...a11y}
                        />
                      )}
                    </Field>
                  </div>
                )}
              </div>
            )}
            <div className="flex flex-col gap-1">
              <div className="flex items-center gap-2">
                <Checkbox
                  id={`lb-l${i}-http`}
                  checked={row.http}
                  disabled={!row.http && (!d.proxy || row.protocol !== "tcp")}
                  aria-describedby={`lb-l${i}-http-hint`}
                  onCheckedChange={(on) => setRow({ http: on === true })}
                />
                <Label htmlFor={`lb-l${i}-http`}>{t("lbProxy.http")}</Label>
              </div>
              <p id={`lb-l${i}-http-hint`} className="text-xs text-muted-foreground">
                {t(d.proxy ? "lbProxy.httpHint" : "lbProxy.httpOnlyProxy")}
              </p>
              {row.http && lb && !lb.status.proxy?.serving && (
                <p className="text-xs text-warning-fg">{t("lbProxy.httpFirst")}</p>
              )}
            </div>
            {row.http && (
              <div className="flex flex-col gap-1">
                <div className="flex items-center gap-2">
                  <Checkbox
                    id={`lb-l${i}-redirect`}
                    checked={row.redirect}
                    aria-describedby={`lb-l${i}-redirect-hint`}
                    onCheckedChange={(on) => setRow({ redirect: on === true })}
                  />
                  <Label htmlFor={`lb-l${i}-redirect`}>{t("lbProxy.redirect")}</Label>
                </div>
                <p id={`lb-l${i}-redirect-hint`} className="text-xs text-muted-foreground">
                  {t("lbProxy.redirectHint")}
                </p>
                {errors[`l${i}.redirect`] && (
                  <p className="text-xs text-destructive">{t(errors[`l${i}.redirect`]!)}</p>
                )}
              </div>
            )}
            <TlsFields
              id={`lb-l${i}`}
              row={row}
              setRow={setRow}
              world={p.ctx.world}
              proxy={d.proxy !== null}
              error={errors[`l${i}.certificates`]}
            />
            {d.rows.length > 1 && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="self-start"
                onClick={() => p.choose({ ...d, rows: d.rows.filter((_, j) => j !== i) })}
              >
                {t("lb.removeListener", { n: i + 1 })}
              </Button>
            )}
          </div>
        );
      }}
    </DraftForm>
  );
}

/** TLS로 받기: 인증서(처음 고른 것이 기본)와 가장 낮은 버전 */
function TlsFields({
  id,
  row,
  setRow,
  world,
  proxy,
  error,
}: {
  id: string;
  row: ListenerRow;
  setRow(patch: Partial<ListenerRow>): void;
  world: LbWorld;
  proxy: boolean;
  error: string | undefined;
}) {
  const { t } = useTranslation();
  const ready = tlsReady(world.nodes);
  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-col gap-1">
        <div className="flex items-center gap-2">
          <Checkbox
            id={`${id}-tls`}
            checked={row.tls}
            disabled={!row.tls && (!proxy || !ready || row.protocol !== "tcp")}
            aria-describedby={`${id}-tls-hint`}
            onCheckedChange={(on) => setRow({ tls: on === true })}
          />
          <Label htmlFor={`${id}-tls`}>{t("lbProxy.tls")}</Label>
        </div>
        <p id={`${id}-tls-hint`} className="text-xs text-muted-foreground">
          {t(!proxy ? "lbProxy.tlsOnlyProxy" : ready ? "lbProxy.tlsHint" : "lbProxy.oldNodes")}
        </p>
      </div>
      {row.tls && (
        <>
          <div className="flex flex-col gap-1">
            <p className="text-sm font-medium">{t("lbProxy.certificates")}</p>
            <p className="text-xs text-muted-foreground">{t("lbProxy.certificatesHint")}</p>
            {world.certificates.length > 0 ? (
              <MultiPick
                label={t("lbProxy.certificates")}
                focus={false}
                items={world.certificates.map((c) => ({
                  id: c.id,
                  label: c.name ?? t("lbProxy.hiddenCertificate"),
                  detail: c.names.join(", "),
                }))}
                value={row.certificates}
                onChange={(certificates) => setRow({ certificates })}
              />
            ) : (
              <p className="text-xs text-muted-foreground">
                {t("lbProxy.noCertificates")}{" "}
                <Link to="/tls-certificates" className="underline underline-offset-4">
                  {t("lbProxy.uploadCertificate")}
                </Link>
              </p>
            )}
            {error && <p className="text-xs text-destructive">{t(error)}</p>}
          </div>
          <Field
            id={`${id}-min-version`}
            label={t("lbProxy.minVersion")}
            help={t("lbProxy.minVersionHint")}
          >
            {(a11y) => (
              <NativeSelect
                id={`${id}-min-version`}
                value={row.tls13 ? "1.3" : "1.2"}
                onChange={(e) => setRow({ tls13: e.target.value === "1.3" })}
                {...a11y}
              >
                <NativeSelectOption value="1.2">TLS 1.2</NativeSelectOption>
                <NativeSelectOption value="1.3">TLS 1.3</NativeSelectOption>
              </NativeSelect>
            )}
          </Field>
        </>
      )}
    </div>
  );
}

/** 듣개 하나의 대상과(HTTP로 읽으면) 규칙마다의 대상 */
function TargetPicker({ index: i, ...p }: PickerProps<LbForm, LbWorld> & { index: number }) {
  const { t } = useTranslation();
  const choices = choicesOf(p.v, p.ctx.world);
  return (
    <DraftForm p={p}>
      {(d, set) => {
        const row = d.rows[i]!;
        const errors = lbErrors(d, p.ctx.world);
        const setRow = (patch: Partial<ListenerRow>) =>
          set({ rows: d.rows.map((r, j) => (j === i ? { ...r, ...patch } : r)) });
        const setRule = (k: number, patch: Partial<RuleRow>) =>
          setRow({ rules: row.rules.map((r, j) => (j === k ? { ...r, ...patch } : r)) });
        const common = { choices, errors, port: row.port, pickFirst: p.v.network === "" };
        return (
          <div className="flex flex-col gap-4">
            <MembersEditor
              {...common}
              at={`l${i}`}
              members={row.members}
              setMembers={(members) => setRow({ members })}
              empty="lb.noMembersReject"
            />
            {row.http && (
              <section className="flex flex-col gap-3" aria-label={t("lbProxy.rules")}>
                <h3 className="text-sm font-medium">{t("lbProxy.rules")}</h3>
                <p className="text-xs text-muted-foreground">{t("lbProxy.rulesHint")}</p>
                {row.rules.map((rule, k) => (
                  <fieldset key={k} className="flex flex-col gap-3 rounded-lg border p-3">
                    <legend className="px-1 text-sm font-medium">
                      {t("lbProxy.ruleN", { n: k + 1 })}
                    </legend>
                    {(["hosts", "path"] as const).map((field) => (
                      <Field
                        key={field}
                        id={`lb-l${i}-r${k}-${field}`}
                        label={t(`lbProxy.${field}`)}
                        error={errors[`l${i}.r${k}.${field}`]}
                        help={t(`lbProxy.${field}Hint`)}
                      >
                        {(a11y) => (
                          <Input
                            id={`lb-l${i}-r${k}-${field}`}
                            placeholder={field === "hosts" ? "www.example.com" : "/api"}
                            value={rule[field]}
                            onChange={(e) => setRule(k, { [field]: e.target.value })}
                            {...a11y}
                          />
                        )}
                      </Field>
                    ))}
                    <MembersEditor
                      {...common}
                      at={`l${i}.r${k}`}
                      members={rule.members}
                      setMembers={(members) => setRule(k, { members })}
                      empty="lbProxy.noRuleMembers"
                    />
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      className="self-start"
                      onClick={() => setRow({ rules: row.rules.filter((_, j) => j !== k) })}
                    >
                      {t("lbProxy.removeRule", { n: k + 1 })}
                    </Button>
                  </fieldset>
                ))}
                {row.rules.length < MAX_RULES && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    className="self-start"
                    onClick={() =>
                      setRow({ rules: [...row.rules, { hosts: "", path: "", members: [] }] })
                    }
                  >
                    {t("lbProxy.addRule")}
                  </Button>
                )}
              </section>
            )}
          </div>
        );
      }}
    </DraftForm>
  );
}

/** 대상 고르기: VM NIC 여럿 고르기(닿는 것만, 막힌 것은 까닭)와 주소. `at`은 오류 열쇠의 앞(`l0`·`l0.r1`) */
function MembersEditor({
  at,
  members,
  setMembers,
  choices,
  errors,
  port,
  pickFirst,
  empty,
}: {
  at: string;
  members: MemberRow[];
  setMembers(members: MemberRow[]): void;
  choices: MemberChoice[];
  errors: Record<string, string>;
  /** 새 대상의 첫 포트 */
  port: string;
  pickFirst: boolean;
  /** 대상이 없을 때의 글(번역 키) */
  empty: string;
}) {
  const { t } = useTranslation();
  const id = `lb-${at.replaceAll(".", "-")}`;
  const key = (vm?: string, mac?: string) => `${vm ?? ""}/${(mac ?? "").toLowerCase()}`;
  const usable = choices.filter((c) => !c.reason);
  const blocked = choices.filter((c) => c.reason);
  // 고를 수 있는 NIC만 여럿 고르기에 — 숨은·막힌 VM의 멤버는 아래 줄에 그대로 남는다
  const usableIds = new Set(usable.map((c) => key(c.vm.id, c.mac)));
  const chosen = members
    .filter((m) => m.vm && usableIds.has(key(m.vm, m.mac)))
    .map((m) => key(m.vm, m.mac));
  const label = (m: MemberRow) => {
    const c = choices.find((x) => key(x.vm.id, x.mac) === key(m.vm, m.mac));
    return c ? choiceLabel(t, c) : t("lb.nicMac", { mac: m.mac ?? "" });
  };
  return (
    <div className="flex flex-col gap-2">
      {usable.length === 0 ? (
        <p className="text-xs text-muted-foreground">
          {t(pickFirst ? "lb.pickNetworkFirst" : "lb.noUsableNic")}
        </p>
      ) : (
        <>
          <p className="text-xs text-muted-foreground">{t("help.lb.pickNic")}</p>
          <MultiPick
            label={t("lb.addNicMember")}
            focus={false}
            items={usable.map((c) => ({
              id: key(c.vm.id, c.mac),
              label: choiceLabel(t, c),
            }))}
            value={chosen}
            onChange={(next) => {
              const kept = members.filter(
                (m) => !usableIds.has(key(m.vm, m.mac)) || next.includes(key(m.vm, m.mac)),
              );
              const added = next
                .filter((id) => !chosen.includes(id))
                .map((id) => {
                  const c = usable.find((x) => key(x.vm.id, x.mac) === id)!;
                  return { vm: c.vm.id, mac: c.mac, port };
                });
              setMembers([...kept, ...added]);
            }}
          />
        </>
      )}
      {blocked.length > 0 && (
        <ul className="flex flex-col gap-0.5 text-xs text-muted-foreground">
          {blocked.map((c) => (
            <li key={`${c.vm.id}/${c.mac}/${c.index}`}>
              {t("lb.blockedNic", {
                nic: choiceLabel(t, c),
                reason: t(c.reason!.key, c.reason!.values),
              })}
            </li>
          ))}
        </ul>
      )}
      {members.length === 0 && <p className="text-xs text-muted-foreground">{t(empty)}</p>}
      {errors[`${at}.members`] && (
        <p className="text-xs text-destructive">{t(errors[`${at}.members`]!)}</p>
      )}
      {members.map((m, j) => (
        <div key={j} className="grid grid-cols-[1fr_5.5rem_auto] items-end gap-2">
          {m.vm ? (
            <p className="pb-2 text-sm break-words">{label(m)}</p>
          ) : (
            <Field
              id={`${id}-m${j}-ip`}
              label={t("lb.address")}
              error={errors[`${at}.m${j}.ip`]}
              help={t("help.lb.memberIp")}
            >
              {(a11y) => (
                <Input
                  id={`${id}-m${j}-ip`}
                  value={m.ip ?? ""}
                  onChange={(e) =>
                    setMembers(members.map((x, k) => (k === j ? { ...x, ip: e.target.value } : x)))
                  }
                  {...a11y}
                />
              )}
            </Field>
          )}
          <Field
            id={`${id}-m${j}-port`}
            label={t("lb.port")}
            error={errors[`${at}.m${j}.port`]}
            help={t("help.lb.memberPort")}
          >
            {(a11y) => (
              <Input
                id={`${id}-m${j}-port`}
                inputMode="numeric"
                value={m.port}
                onChange={(e) =>
                  setMembers(members.map((x, k) => (k === j ? { ...x, port: e.target.value } : x)))
                }
                {...a11y}
              />
            )}
          </Field>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("lb.removeMember", { n: j + 1 })}
            onClick={() => setMembers(members.filter((_, k) => k !== j))}
          >
            <X />
          </Button>
        </div>
      ))}
      <Button
        type="button"
        variant="ghost"
        size="sm"
        className="self-start"
        onClick={() => setMembers([...members, { ip: "", port }])}
      >
        {t("lb.addAddressMember")}
      </Button>
    </div>
  );
}

/** 부하 분산기 만들기·고치기 서랍(목록 화면이 늦게 받는다). 목록을 다 읽은 뒤 그린다. */
export function LbCreate({
  lb = null,
  start = {},
  onClose,
}: {
  lb?: LoadBalancer | null;
  start?: CreateParams;
  onClose(): void;
}) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const folder = useNewFolder("network", "network.config");
  const vmFolder = useNewFolder("vm", "vm.create");
  const folders = useList("folder");
  const nodes = useList("node");
  const networks = useList("network");
  const vms = useList("vm");
  const routed = useRouted();
  const routers = useRouters();
  const lbs = useLoadBalancers(true, false);
  const certs = useCertChoices(perms, lb);
  const ready =
    settled(folders) &&
    settled(networks) &&
    settled(vms) &&
    settled(nodes) &&
    settled(routed) &&
    certs.ready &&
    lbs.data !== undefined;
  const world: LbWorld = {
    lb,
    lbs: (lbs.data ?? []).map((l) => l.name),
    candidates: vipNetworks(networks.data ?? [], routed.data ?? []).filter(
      (n) => lb !== null || perms.has("network.assign", objectTarget("network", n)),
    ),
    routed: routed.data ?? [],
    routers: routers.data,
    vms: vms.data ?? [],
    configures: (vm) => perms.has("vm.config", objectTarget("vm", vm)),
    folders: folder.options,
    nodes: nodes.data,
    vmFolders: vmFolder.options,
    vmFolder: vmFolder.value,
    certificates: certs.choices,
  };
  const ctx: Ctx = { world, perms, folder: folder.value, ready };
  const { from, preset, draft } = start;
  const spec = useMemo(
    () => {
      const s = lbSpec(t, queryClient, lb, (c) => {
        if (lb) {
          return lbForm(lb);
        }
        const source = from ? lbs.data?.find((l) => l.id === from || l.name === from) : undefined;
        let v = source ? fromLb(source, c.world) : initialLb(c.world, c.folder);
        const chosen = s.presets?.find((x) => x.id === preset);
        if (chosen) {
          v = chosen.apply(v, c);
        }
        const drafted = draft ? takeDraft<Partial<LbForm>>("load-balancer", draft) : null;
        return drafted ? { ...v, ...drafted } : v;
      });
      return s;
    },
    // 문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language, queryClient, lb],
  );
  if (!ready) {
    return null;
  }
  return (
    <Composer spec={spec} ctx={ctx} as="sheet" onClose={onClose} edit={lb !== null} draft={draft} />
  );
}
