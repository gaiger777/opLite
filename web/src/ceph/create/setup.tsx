// Ceph 세우기 작성기(만들기 개편 CX-11, 설계 §11 "Ceph 설정" — 화면 그릇): [첫 노드]·[망](공용·클러스터 CIDR), 노드 지도(노드마다
// 패널 — 모니터 ✓·OSD 디스크 여럿·클라이언트 ✓를 칠함), [첫 풀]. 만들기는 지금 마법사와 같은 요청을 같은 차례로 낸다
// (`POST /ceph` → `/ceph/mons`(하나씩) → `/ceph/osds` → `/ceph/pools` → `/ceph/clients` — `cephSteps`, 본문은 옛 대화상자 그대로).
// 실행·진행 지도는 `CephRun.tsx`.
import type { TFunction } from "i18next";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { Node, NodeDisk, StoragePool } from "@/api/types";
import {
  confirmWipe,
  defaultSize,
  diskChoice,
  MAX_MONS,
  monWarning,
  publicNetworkFor,
  sizeWarning,
} from "@/ceph/ceph";
import { useNodeDisks } from "@/ceph/disks";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { ChoiceList, PickerForm } from "@/composer/Choices";
import type { Problem } from "@/composer/problems";
import { roomiestNode, uniqueName } from "@/composer/suggest";
import type { ComposerSpec, CreateCtx, PanelSpec, PickerProps } from "@/composer/types";
import { formatBytes } from "@/lib/format";
import { cephNameError } from "@/storage/pools";
import { validName } from "@/vms/form";

/** 노드 지도에 둘 수 있는 노드(위트니스 빼고) */
export const MAX_MAP_NODES = 32;

/** 고른 OSD 디스크: 장치(by-id가 있으면 그것 — 그사이 이름이 바뀌어도 같은 디스크), 지울지, 지우기 확인 글 */
export interface OsdPick {
  path: string;
  device: string;
  wipe: boolean;
  typed: string;
  /** 지울 때 확인 글과 견줄 것(경로·by-id) */
  byId?: string;
  reasons?: string[];
}

export interface CephValues {
  /** 첫 노드(첫 모니터·매니저) id */
  init: string;
  initAuto: boolean;
  /** 공용망(null이면 첫 노드 주소에서 — 비면 서버가 같은 규칙으로) */
  publicNetwork: string | null;
  clusterNetwork: string;
  /** 첫 노드 말고 모니터를 더할 노드 */
  mons: string[];
  monsAuto: boolean;
  /** 노드 id → 고른 디스크 */
  osds: Record<string, OsdPick[]>;
  /** 클라이언트 꾸러미를 설치할 노드(데몬이 없을 때만 보냄) */
  clients: string[];
  clientsAuto: boolean;
  /** 풀: `on`이 null이면 자동(OSD 디스크를 고르면 만든다) */
  pool: { on: boolean | null; name: string; cephPool: string; size: number | null; single: boolean };
}

export interface CephWorld {
  /** 위트니스 뺀 노드(이름 순) */
  nodes: readonly Node[];
  /** 있는 저장소 풀 이름 */
  pools: readonly StoragePool[];
}

type Ctx = CreateCtx<CephWorld>;
type P = PickerProps<CephValues, CephWorld>;

/** 보낼 요청 하나(차례대로) */
export type CephStep =
  | {
      id: "init";
      path: "/ceph";
      node: string;
      body: { node: string; public_network?: string; cluster_network?: string };
    }
  | { id: string; path: "/ceph/mons"; node: string; body: { node: string } }
  | {
      id: string;
      path: "/ceph/osds";
      node: string;
      disk: string;
      body: { node: string; device: string; wipe: boolean };
    }
  | { id: "pool"; path: "/ceph/pools"; body: { name: string; size: number; pool?: string } }
  | { id: string; path: "/ceph/clients"; node: string; body: { node: string } };

const online = (n: Node) => n.status.online;

/** 새 세우기: 메모리 여유 가장 큰 노드가 첫 노드, 모니터는 셋(켜진 노드 이름 순), 클라이언트는 데몬 없는 노드 모두, 풀 `ceph` */
export function initialCeph(w: CephWorld): CephValues {
  const init = roomiestNode(w.nodes)?.value.id ?? "";
  const mons = w.nodes
    .filter((n) => online(n) && n.id !== init)
    .slice(0, 2)
    .map((n) => n.id);
  return {
    init,
    initAuto: init !== "",
    publicNetwork: null,
    clusterNetwork: "",
    mons,
    monsAuto: true,
    osds: {},
    clients: w.nodes.filter((n) => online(n) && n.id !== init && !mons.includes(n.id)).map((n) => n.id),
    clientsAuto: true,
    pool: {
      on: null,
      name: uniqueName(
        "ceph",
        w.pools.map((p) => p.name),
      ),
      cephPool: "",
      size: null,
      single: false,
    },
  };
}

export const publicOf = (v: CephValues, w: CephWorld) => {
  const node = w.nodes.find((n) => n.id === v.init);
  return v.publicNetwork ?? (node ? publicNetworkFor(node) : "");
};

/** OSD를 고른 노드 */
export const osdNodes = (v: CephValues) =>
  Object.entries(v.osds)
    .filter(([, disks]) => disks.length > 0)
    .map(([node]) => node);

/** 첫 풀을 만들지(자동이면 OSD를 골랐을 때) */
export const poolOn = (v: CephValues) => v.pool.on ?? osdNodes(v).length > 0;

/** 풀의 복제 수: 고른 것, 아니면 min(3, OSD 노드 수) */
export const sizeOf = (v: CephValues) => v.pool.size ?? defaultSize(osdNodes(v).length || 1);

/** 노드가 Ceph 데몬을 맡는지(첫 노드·모니터·OSD) */
const daemon = (v: CephValues, node: string) =>
  node === v.init || v.mons.includes(node) || (v.osds[node]?.length ?? 0) > 0;

/** 요청 차례(지금 마법사와 같은 차례, 본문은 옛 대화상자 그대로) */
export function cephSteps(v: CephValues, w: CephWorld): CephStep[] {
  const pub = publicOf(v, w).trim();
  const steps: CephStep[] = [
    {
      id: "init",
      path: "/ceph",
      node: v.init,
      body: {
        node: v.init,
        ...(pub !== "" && { public_network: pub }),
        ...(v.clusterNetwork.trim() !== "" && { cluster_network: v.clusterNetwork.trim() }),
      },
    },
  ];
  const order = w.nodes.map((n) => n.id);
  for (const node of order.filter((id) => v.mons.includes(id) && id !== v.init)) {
    steps.push({ id: `mon:${node}`, path: "/ceph/mons", node, body: { node } });
  }
  for (const node of order) {
    for (const d of v.osds[node] ?? []) {
      steps.push({
        id: `osd:${node}:${d.path}`,
        path: "/ceph/osds",
        node,
        disk: d.path,
        body: { node, device: d.device, wipe: d.wipe },
      });
    }
  }
  if (poolOn(v)) {
    steps.push({
      id: "pool",
      path: "/ceph/pools",
      body: {
        name: v.pool.name,
        size: sizeOf(v),
        ...(v.pool.cephPool !== "" && { pool: v.pool.cephPool }),
      },
    });
  }
  for (const node of order.filter((id) => v.clients.includes(id) && !daemon(v, id))) {
    steps.push({ id: `client:${node}`, path: "/ceph/clients", node, body: { node } });
  }
  return steps;
}

export function cephProblems(v: CephValues, w: CephWorld): Problem[] {
  const out: Problem[] = [];
  const err = (at: string, key: string, field?: string, values?: Problem["values"]) =>
    out.push({ at, key, field, values, level: "error", source: "browser" });
  if (!w.nodes.some((n) => n.id === v.init && online(n))) {
    err("first", "setupCreate.ceph.initRequired");
  }
  const mons = 1 + v.mons.filter((m) => m !== v.init).length;
  if (mons > MAX_MONS) {
    err("first", "ceph.mon.limit", undefined, { n: MAX_MONS });
  }
  const even = monWarning(mons);
  if (even) {
    out.push({ at: "first", key: even, level: "warn", source: "browser" });
  }
  w.nodes.forEach((n, i) => {
    for (const d of v.osds[n.id] ?? []) {
      if (d.wipe && !confirmWipe({ path: d.path, by_id: d.byId } as NodeDisk, d.typed)) {
        err(`n${i}`, "setupCreate.ceph.wipeUnconfirmed", `ceph-wipe-${n.id}-${d.path}`, {
          device: d.path,
        });
      }
    }
  });
  if (poolOn(v)) {
    if (osdNodes(v).length === 0) {
      err("pool", "setupCreate.ceph.poolNeedsOsd");
    }
    if (!validName(v.pool.name)) {
      err("pool", "forms.name", "ceph-pool-name");
    } else if (w.pools.some((p) => p.name === v.pool.name)) {
      err("pool", "setupCreate.ceph.poolTaken", "ceph-pool-name");
    }
    const cephPool = v.pool.cephPool === "" ? undefined : cephNameError(v.pool.cephPool);
    if (cephPool) {
      err("pool", cephPool, "ceph-pool-pool");
    }
    const size = sizeOf(v);
    if (size === 1 && !v.pool.single) {
      err("pool", "setupCreate.ceph.singleNeeded", "ceph-pool-single");
    } else {
      const warn = sizeWarning(size);
      if (warn) {
        out.push({ at: "pool", key: warn, level: "warn", source: "browser" });
      }
    }
  }
  return out;
}

/** 노드의 역할 글(패널 요약) */
function rolesText(t: TFunction, v: CephValues, node: string): string {
  const parts: string[] = [];
  if (node === v.init) {
    parts.push(t("setupCreate.ceph.role.first"));
  } else if (v.mons.includes(node)) {
    parts.push(t("setupCreate.ceph.role.mon"));
  }
  const disks = v.osds[node]?.length ?? 0;
  if (disks > 0) {
    parts.push(t("setupCreate.ceph.role.osd", { count: disks }));
  }
  if (!daemon(v, node) && v.clients.includes(node)) {
    parts.push(t("setupCreate.ceph.role.client"));
  }
  return parts.join(" · ");
}

// ---- 고르기 창 ----

function FirstPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const best = roomiestNode(ctx.world.nodes);
  return (
    <div className="flex flex-col gap-3">
      <p className="text-xs text-muted-foreground">{t("setupCreate.ceph.firstHint")}</p>
      <ChoiceList
        label={t("setupCreate.ceph.first")}
        choices={ctx.world.nodes.map((n) => ({
          id: n.id,
          label: n.name,
          detail: n.id === best?.value.id ? t(`composer.why.${best.why}`) : undefined,
          reason: online(n) ? undefined : t("setupCreate.ceph.offline"),
          current: v.init === n.id,
          onChoose: () =>
            choose({
              ...v,
              init: n.id,
              initAuto: false,
              publicNetwork: null,
              mons: v.mons.filter((m) => m !== n.id),
              clients: v.clients.filter((c) => c !== n.id),
            }),
        }))}
      />
    </div>
  );
}

function NetworkPicker({ v, ctx, choose }: P) {
  const { t } = useTranslation();
  const [pub, setPub] = useState(publicOf(v, ctx.world));
  const [cluster, setCluster] = useState(v.clusterNetwork);
  return (
    <PickerForm
      onApply={() =>
        choose({
          ...v,
          publicNetwork: pub === publicOf(v, ctx.world) ? v.publicNetwork : pub,
          clusterNetwork: cluster,
        })
      }
    >
      <Field
        id="ceph-public-network"
        label={t("ceph.publicNetwork")}
        help={t("setupCreate.ceph.publicHint")}
        info="ceph.networks"
      >
        {(a11y) => (
          <Input
            id="ceph-public-network"
            placeholder="10.0.0.0/24"
            value={pub}
            onChange={(e) => setPub(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="ceph-cluster-network"
        label={t("ceph.clusterNetwork")}
        help={t("setupCreate.ceph.clusterHint")}
        info="ceph.networks"
      >
        {(a11y) => (
          <Input
            id="ceph-cluster-network"
            value={cluster}
            onChange={(e) => setCluster(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </PickerForm>
  );
}

/** 디스크 표(여럿 고르기 — 쓸 수 있는 디스크·지워야 하는 디스크, 쓰는 디스크는 까닭만) */
export function DiskPicks({
  node,
  picks,
  onChange,
}: {
  node: Node;
  picks: OsdPick[];
  onChange(next: OsdPick[]): void;
}) {
  const { t } = useTranslation();
  const disks = useNodeDisks(node.id);
  if (!disks.data) {
    return <ListPending error={disks.error} />;
  }
  if (disks.data.length === 0) {
    return <p className="text-sm text-muted-foreground">{t("ceph.disk.none")}</p>;
  }
  const chosen = (d: NodeDisk) => picks.find((p) => p.path === d.path);
  const toggle = (d: NodeDisk, on: boolean) =>
    onChange(
      on
        ? [
            ...picks,
            {
              path: d.path,
              device: d.by_id ?? d.path,
              wipe: d.state === "wipeable",
              typed: "",
              byId: d.by_id ?? undefined,
              reasons: d.state === "wipeable" ? d.reasons : undefined,
            },
          ]
        : picks.filter((p) => p.path !== d.path),
    );
  return (
    <ul aria-label={t("ceph.disk.table")} className="flex flex-col gap-1.5">
      {disks.data.map((d) => {
        const choice = diskChoice(d);
        const pick = chosen(d);
        const id = `ceph-disk-${node.id}-${d.path}`;
        return (
          <li key={d.path} className="flex flex-col gap-1.5 rounded-lg border px-2.5 py-2">
            <div className="flex flex-wrap items-center gap-2">
              <input
                id={id}
                type="checkbox"
                disabled={choice.kind === "blocked"}
                checked={pick !== undefined}
                onChange={(e) => toggle(d, e.target.checked)}
              />
              <label htmlFor={id} className="font-mono text-xs">
                {d.path}
              </label>
              <span className="text-xs text-muted-foreground">
                {[
                  formatBytes(d.size_bytes),
                  d.rotational ? "HDD" : "SSD",
                  [d.model, d.serial].filter(Boolean).join(" · "),
                ]
                  .filter(Boolean)
                  .join(" · ")}
              </span>
              <span
                className={
                  choice.kind === "available" ? "text-xs" : "text-xs text-warning-fg"
                }
              >
                {t(`ceph.disk.${choice.kind}`)}
                {choice.kind === "wipe" && ` — ${choice.reasons.join(", ")}`}
                {choice.kind === "blocked" && ` — ${choice.reason}`}
              </span>
            </div>
            {pick?.wipe && (
              <Field
                id={`ceph-wipe-${node.id}-${d.path}`}
                label={t("setupCreate.ceph.osd.typeDevice", { device: d.path })}
                help={t("setupCreate.ceph.osd.wipeWarning", {
                  reasons: (pick.reasons ?? []).join(", "),
                })}
              >
                {(a11y) => (
                  <Input
                    id={`ceph-wipe-${node.id}-${d.path}`}
                    autoComplete="off"
                    value={pick.typed}
                    onChange={(e) =>
                      onChange(
                        picks.map((p) =>
                          p.path === d.path ? { ...p, typed: e.target.value } : p,
                        ),
                      )
                    }
                    {...a11y}
                  />
                )}
              </Field>
            )}
          </li>
        );
      })}
    </ul>
  );
}

/** 노드 창: 모니터 ✓·OSD 디스크·클라이언트 ✓(데몬이 없을 때만) */
function NodePicker({ i, p }: { i: number; p: P }) {
  const { t } = useTranslation();
  const { v, ctx, set } = p;
  const node = ctx.world.nodes[i];
  if (!node) {
    return null;
  }
  const first = node.id === v.init;
  const mon = first || v.mons.includes(node.id);
  const box = (id: string, label: string, checked: boolean, disabled: boolean, on: (x: boolean) => void, hint?: string) => (
    <div className="flex flex-col gap-0.5">
      <label htmlFor={id} className="flex items-center gap-2 text-sm">
        <input
          id={id}
          type="checkbox"
          checked={checked}
          disabled={disabled}
          aria-describedby={hint ? `${id}-hint` : undefined}
          onChange={(e) => on(e.target.checked)}
        />
        {label}
      </label>
      {hint && (
        <p id={`${id}-hint`} className="pl-6 text-xs text-muted-foreground">
          {hint}
        </p>
      )}
    </div>
  );
  if (!online(node)) {
    return <p className="text-sm text-muted-foreground">{t("setupCreate.ceph.offlineHint")}</p>;
  }
  return (
    <div className="flex flex-col gap-3">
      {box(
        `ceph-mon-${node.id}`,
        t("setupCreate.ceph.monitor"),
        mon,
        first,
        (on) =>
          set({
            ...v,
            monsAuto: false,
            mons: on ? [...v.mons, node.id] : v.mons.filter((m) => m !== node.id),
          }),
        first ? t("setupCreate.ceph.firstRoles") : t("setupCreate.ceph.monHint"),
      )}
      <section aria-label={t("setupCreate.ceph.osdTitle")} className="flex flex-col gap-1.5">
        <h3 className="text-sm font-medium">{t("setupCreate.ceph.osdTitle")}</h3>
        <p className="text-xs text-muted-foreground">{t("setupCreate.ceph.osdHint")}</p>
        <DiskPicks
          node={node}
          picks={v.osds[node.id] ?? []}
          onChange={(next) => set({ ...v, osds: { ...v.osds, [node.id]: next } })}
        />
      </section>
      {!daemon(v, node.id) &&
        box(
          `ceph-client-${node.id}`,
          t("setupCreate.ceph.client"),
          v.clients.includes(node.id),
          false,
          (on) =>
            set({
              ...v,
              clientsAuto: false,
              clients: on ? [...v.clients, node.id] : v.clients.filter((c) => c !== node.id),
            }),
          t("setupCreate.ceph.clientHint"),
        )}
    </div>
  );
}

function PoolPicker({ v, ctx, choose, tried }: P) {
  const { t } = useTranslation();
  const [d, setD] = useState(v.pool);
  const next = { ...v, pool: d };
  const mine = cephProblems(next, ctx.world).filter((x) => x.at === "pool");
  const error = (field: string) =>
    tried || d !== v.pool ? mine.find((x) => x.field === field)?.key : undefined;
  const size = sizeOf(next);
  const hosts = osdNodes(v).length;
  return (
    <PickerForm onApply={() => choose(next)}>
      <label className="flex items-center gap-2 text-sm">
        <input
          type="checkbox"
          checked={poolOn(next)}
          onChange={(e) => setD({ ...d, on: e.target.checked })}
        />
        {t("setupCreate.ceph.poolOn")}
      </label>
      {poolOn(next) && (
        <>
          <Field
            id="ceph-pool-name"
            label={t("common.name")}
            error={error("ceph-pool-name")}
            help={t("setupCreate.ceph.poolNameHint")}
          >
            {(a11y) => (
              <Input
                id="ceph-pool-name"
                value={d.name}
                onChange={(e) => setD({ ...d, name: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <Field
            id="ceph-pool-pool"
            label={t("setupCreate.ceph.cephPool")}
            error={error("ceph-pool-pool")}
            help={t("setupCreate.ceph.cephPoolHint")}
          >
            {(a11y) => (
              <Input
                id="ceph-pool-pool"
                placeholder={d.name}
                value={d.cephPool}
                onChange={(e) => setD({ ...d, cephPool: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          <Field
            id="ceph-pool-size"
            label={t("setupCreate.ceph.size")}
            help={t("setupCreate.ceph.sizeHint", { hosts })}
            info="ceph.poolSize"
          >
            {(a11y) => (
              <NativeSelect
                id="ceph-pool-size"
                value={size}
                onChange={(e) => setD({ ...d, size: Number(e.target.value), single: false })}
                {...a11y}
              >
                {[1, 2, 3].map((n) => (
                  <NativeSelectOption key={n} value={n}>
                    {n}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            )}
          </Field>
          {sizeWarning(size) && <p className="text-xs text-warning-fg">{t(sizeWarning(size)!)}</p>}
          {size === 1 && (
            <label className="flex items-center gap-2 text-sm">
              <input
                id="ceph-pool-single"
                type="checkbox"
                checked={d.single}
                onChange={(e) => setD({ ...d, single: e.target.checked })}
              />
              {t("setupCreate.ceph.singleConfirm")}
            </label>
          )}
        </>
      )}
    </PickerForm>
  );
}

// ---- 흐름 ----

export function cephSpec(
  t: TFunction,
  nodes: readonly Node[],
  start: (ctx: Ctx) => CephValues,
  onRun: (steps: CephStep[]) => void,
): ComposerSpec<CephValues, CephStep[], CephWorld> {
  const nodePanels: PanelSpec<CephValues, CephWorld>[] = nodes
    .slice(0, MAX_MAP_NODES)
    .map((n, i) => ({
      id: `n${i}`,
      title: n.name,
      wide: "xl" as const,
      at: { col: (i % 3) + 1, row: 2 + Math.floor(i / 3) },
      summary: (v) =>
        online(n) ? rolesText(t, v, n.id) || t("setupCreate.ceph.role.none") : t("setupCreate.ceph.offline"),
      auto: (v) =>
        v.monsAuto && n.id !== v.init && v.mons.includes(n.id)
          ? t("setupCreate.ceph.monsWhy")
          : null,
      picker: (p) => <NodePicker i={i} p={p} />,
    }));
  const poolRow = 2 + Math.ceil(Math.min(nodes.length, MAX_MAP_NODES) / 3);
  return {
    id: "ceph",
    title: () => t("setupCreate.ceph.title"),
    initial: start,
    cols: 3,
    panels: [
      {
        id: "first",
        title: t("setupCreate.ceph.first"),
        required: true,
        at: { col: 1, row: 1 },
        summary: (v, ctx) => ctx.world.nodes.find((n) => n.id === v.init)?.name ?? "",
        auto: (v, ctx) => {
          const best = roomiestNode(ctx.world.nodes);
          return v.initAuto && best?.value.id === v.init ? t(`composer.why.${best.why}`) : null;
        },
        picker: (p) => <FirstPicker {...p} />,
      },
      {
        id: "network",
        title: t("setupCreate.ceph.network"),
        at: { col: 2, row: 1, span: 2 },
        summary: (v, ctx) =>
          [
            publicOf(v, ctx.world) || t("setupCreate.ceph.serverChooses"),
            v.clusterNetwork.trim() &&
              t("setupCreate.ceph.clusterShort", { cidr: v.clusterNetwork.trim() }),
          ]
            .filter(Boolean)
            .join(" · "),
        auto: (v, ctx) =>
          v.publicNetwork === null && publicOf(v, ctx.world)
            ? t("setupCreate.ceph.publicWhy")
            : null,
        picker: (p) => <NetworkPicker {...p} />,
      },
      ...nodePanels,
      {
        id: "pool",
        title: t("setupCreate.ceph.pool"),
        at: { col: 1, row: poolRow, span: 3 },
        summary: (v) =>
          poolOn(v)
            ? t("setupCreate.ceph.poolSummary", { name: v.pool.name, size: sizeOf(v) })
            : t("setupCreate.ceph.poolOff"),
        auto: (v) => (v.pool.on === null ? t("setupCreate.ceph.poolWhy") : null),
        picker: (p) => <PoolPicker {...p} />,
      },
    ],
    problems: (v, ctx) => cephProblems(v, ctx.world),
    request: (v, ctx) => cephSteps(v, ctx.world),
    submit: async (steps) => {
      onRun(steps);
      return { name: "ceph" };
    },
    cli: undefined,
    sentence: (v, ctx) =>
      t("setupCreate.ceph.sentence", {
        node: ctx.world.nodes.find((n) => n.id === v.init)?.name ?? "…",
        mons: 1 + v.mons.filter((m) => m !== v.init).length,
        osds: Object.values(v.osds).reduce((n, d) => n + d.length, 0),
      }),
  };
}
