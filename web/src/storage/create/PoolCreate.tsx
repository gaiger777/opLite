// 풀 만들기 작성기(만들기 개편 설계 §11 — C서): [종류 카드] → [연결(종류별 작은 폼)], [이름]·[노드(여럿, 기본 모두)]·[쓰임]·[폴더].
// 값 꼴·검사·요청은 `pool.ts`(옛 서랍의 것 그대로 — 바이트 같음). 프리셋 셋, 비슷하게 만들기(`from`).
// 공유 LVM의 iSCSI는 모든 노드가 `iscsi-chap`을 알면 추가 포털·CHAP·상호 CHAP 칸이 연결 창에 더 있다(계획 91 — 비밀은 값에만, 요청 보기는 가림).
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { type ApiClient, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Node, StoragePool } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { ListPending } from "@/components/ListPending";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ChoiceCards, ChoiceList, MultiPick } from "@/composer/Choices";
import { Composer } from "@/composer/Composer";
import type { Problem } from "@/composer/problems";
import type { ComposerSpec, CreateCtx, PanelSpec, PickerProps } from "@/composer/types";
import { useNewFolder } from "@/folders/FolderSelect";
import { KindDiagram } from "@/storage/kinds/KindDiagram";
import {
  emptyPoolForm,
  maskChap,
  POOL_KINDS,
  POOL_PRESETS,
  type CreatePoolRequest,
  type PoolForm,
  poolErrors,
  poolFormFrom,
  poolRequest,
  sanLink,
  sanLinkBody,
  sanLinkErrors,
  withKind,
} from "@/storage/create/pool";
import { LocalForm, only } from "@/storage/create/parts";
import { SanLunFinder } from "@/storage/create/SanLunFinder";
import { CEPH_FS, clusterHas, ISCSI_CHAP, SAN_CONNECT } from "@/storage/san";
import { ChapFields, NvmeKeyFields, PortalList } from "@/storage/SanParts";
import { VOLUME_WIPE, WIPE_MODES } from "@/storage/wipe";
import { holdsFiles } from "@/storage/pools";

interface World {
  nodes: Node[] | undefined;
  nodesError: unknown;
  taken: string[];
  folders: ReturnType<typeof useNewFolder>["options"];
  /** 모든 노드가 `iscsi-chap`을 앎(계획 91 — 추가 포털·CHAP 칸) */
  san: boolean;
  /** 모든 노드가 `ceph-fs`를 앎(계획 194 — CephFS 종류) */
  cephfs: boolean;
  /** 모든 노드가 `san-connect`를 앎(계획 181 — NVMe/TCP, LUN 찾기) */
  connect: boolean;
  /** 모든 노드가 `volume-wipe`를 앎(계획 127-5 — 지울 때 데이터 지우기 칸) */
  wipe: boolean;
}

/** 칸 → 패널·요소 id */
const FIELDS: Record<string, [panel: string, id: string]> = {
  name: ["name", "pool-name"],
  path: ["connection", "pool-path"],
  server: ["connection", "pool-server"],
  export: ["connection", "pool-export"],
  options: ["connection", "pool-options"],
  vg: ["connection", "pool-vg"],
  thinpool: ["connection", "pool-thinpool"],
  portal: ["connection", "pool-portal"],
  target: ["connection", "pool-target"],
  nvmePortals: ["connection", "pool-nvme-portals"],
  nqn: ["connection", "pool-nqn"],
  nvmeKey: ["connection", "pool-nvme-key"],
  nvmeMutualKey: ["connection", "pool-nvme-mutual-key"],
  "chap.user": ["connection", "pool-chap-user"],
  "chap.secret": ["connection", "pool-chap-secret"],
  "chap.mutualUser": ["connection", "pool-chap-mutual-user"],
  "chap.mutualSecret": ["connection", "pool-chap-mutual-secret"],
  dataset: ["connection", "pool-dataset"],
  cephPool: ["connection", "pool-ceph-pool"],
  namespace: ["connection", "pool-namespace"],
  cephFs: ["connection", "pool-ceph-fs"],
  cephfsPath: ["connection", "pool-cephfs-path"],
  cephUser: ["connection", "pool-ceph-user"],
  cephConf: ["connection", "pool-ceph-conf"],
  nodes: ["nodes", "pool-nodes"],
};
const CONNECTION = Object.keys(FIELDS).filter((k) => FIELDS[k]![0] === "connection");

const known = (w: World) => (w.nodes ?? []).map((n) => n.id);

/** 연결 한 줄(목록의 "위치"와 같은 꼴) */
function where(v: PoolForm): string {
  switch (v.kind) {
    case "dir":
      return v.path;
    case "nfs":
      return v.nfsServer && v.nfsExport ? `${v.nfsServer}:${v.nfsExport}` : "";
    case "lvm-thin":
      return v.vg && v.thinpool ? `${v.vg}/${v.thinpool}` : "";
    case "zfs":
      return v.dataset;
    case "rbd":
      return v.cephPool && (v.namespace ? `${v.cephPool}/${v.namespace}` : v.cephPool);
    case "cephfs":
      return v.cephFs && (v.cephfsPath ? `${v.cephFs}:${v.cephfsPath}` : v.cephFs);
    case "lvm-shared":
      return v.vg && [v.vg, v.iscsi ? v.target : v.nvme ? v.nqn : ""].filter(Boolean).join(" · ");
  }
}

export function PoolCreate({
  from,
  preset,
  onClose,
  onCreated,
}: {
  /** 비슷하게 만들기의 원본 */
  from?: StoragePool;
  preset?: string;
  onClose(): void;
  /** 다른 화면 위에서 연 것(VM 만들기): 만든 풀 이름을 받고 닫는다 */
  onCreated?(name: string): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const nodes = useList("node");
  const pools = useList("storage-pool");
  const folder = useNewFolder("storage", "storage.config");
  const world: World = {
    nodes: nodes.data,
    nodesError: nodes.error,
    taken: (pools.data ?? []).map((p) => p.name),
    folders: folder.options,
    san: clusterHas(nodes.data, ISCSI_CHAP),
    cephfs: clusterHas(nodes.data, CEPH_FS),
    connect: clusterHas(nodes.data, SAN_CONNECT),
    wipe: clusterHas(nodes.data, VOLUME_WIPE),
  };
  const ctx: CreateCtx<World> = { world, perms, folder: folder.value, ready: !pools.isPending };
  const spec = useMemo(() => poolSpec(api, t, from, preset), [api, t, from, preset]);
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

type T = ReturnType<typeof useTranslation>["t"];

function poolSpec(
  api: ApiClient,
  t: T,
  from: StoragePool | undefined,
  preset: string | undefined,
): ComposerSpec<PoolForm, CreatePoolRequest, World> {
  const nodeName = (w: World, id: string) => w.nodes?.find((n) => n.id === id)?.name ?? id;
  const panels: PanelSpec<PoolForm, World>[] = [
    {
      id: "kind",
      title: t("pools.kind"),
      required: true,
      at: { col: 1, row: 1 },
      wide: "xl",
      summary: (v) => t(`pools.kinds.${v.kind}`),
      picker: ({ v, ctx, choose }) => (
        <ChoiceCards
          label={t("pools.kind")}
          choices={POOL_KINDS.filter(
            (kind) => kind !== "cephfs" || ctx.world.cephfs || v.kind === kind,
          ).map((kind) => ({
            id: kind,
            picture: <KindDiagram kind={kind} className="mx-auto h-auto w-full max-w-[300px]" />,
            label: t(`pools.kinds.${kind}`),
            description: t(`storageCreate.pool.kindShort.${kind}`),
            current: v.kind === kind,
            onChoose: () => choose(withKind(v, kind, ctx.world.taken)),
          }))}
        />
      ),
    },
    {
      id: "connection",
      title: t("storageCreate.pools.connection"),
      required: true,
      at: { col: 2, row: 1 },
      wide: true,
      summary: (v) => {
        const text = where(v);
        return text && v.kind === "dir" && v.shared ? `${text} · ${t("pools.shared")}` : text;
      },
      picker: ({ v, ctx, choose }) => (
        <LocalForm
          v={v}
          choose={choose}
          check={(next) => only(poolErrors(next, known(ctx.world), ctx.world.san), CONNECTION)}
        >
          {(l, set, errors, show) => (
            <Connection
              v={l}
              set={set}
              errors={errors}
              show={show}
              san={ctx.world.san}
              connect={ctx.world.connect}
            />
          )}
        </LocalForm>
      ),
    },
    {
      id: "name",
      title: t("common.name"),
      required: true,
      at: { col: 1, row: 2 },
      summary: (v) => v.name,
      auto: (v) => (v.nameAuto ? t("storageCreate.pool.why.name") : null),
      picker: ({ v, ctx, choose }) => (
        <LocalForm
          v={v}
          choose={(next) => choose({ ...next, nameAuto: next.name === v.name && v.nameAuto })}
          check={(next) => only(poolErrors(next, known(ctx.world)), ["name"])}
        >
          {(l, set, errors) => (
            <Field
              id="pool-name"
              label={t("common.name")}
              error={errors.name}
              help={t("storageCreate.help.pools.name")}
            >
              {(a11y) => (
                <Input
                  id="pool-name"
                  value={l.name}
                  onChange={(e) => set({ name: e.target.value })}
                  {...a11y}
                />
              )}
            </Field>
          )}
        </LocalForm>
      ),
    },
    {
      id: "nodes",
      title: t("storageCreate.pools.nodes"),
      at: { col: 2, row: 2 },
      wide: true,
      summary: (v, ctx) =>
        v.nodes.length === 0
          ? t("storageCreate.pool.allNodes")
          : v.nodes.map((id) => nodeName(ctx.world, id)).join(", "),
      auto: (v) => (v.nodes.length === 0 ? t("storageCreate.pool.why.allNodes") : null),
      picker: (p) => <NodesPicker {...p} />,
    },
    {
      id: "uses",
      title: t("pools.uses"),
      at: { col: 1, row: 3 },
      summary: (v) =>
        [
          t("pools.useVmDisks"),
          ...(holdsFiles(v.kind) ? [t("storageCreate.pool.useIso")] : []),
          ...(holdsFiles(v.kind) && v.backups ? [t("pools.useBackups")] : []),
        ].join(" · "),
      picker: ({ v, set }) =>
        holdsFiles(v.kind) ? (
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center gap-2">
              <Checkbox
                id="pool-backups"
                data-autofocus=""
                checked={v.backups}
                onCheckedChange={(on) => set({ ...v, backups: on === true })}
                aria-describedby="pool-backups-hint"
              />
              <Label htmlFor="pool-backups">{t("pools.storeBackups")}</Label>
            </div>
            <p id="pool-backups-hint" className="text-xs text-muted-foreground">
              {t("pools.storeBackupsHint")}
            </p>
          </div>
        ) : (
          <p className="text-sm text-muted-foreground">{t("storageCreate.pool.onlyDisks")}</p>
        ),
    },
    {
      // 계획 127-5: 디스크를 지울 때 남은 데이터를 지우는 방법(모든 노드가 알 때만 — 비슷하게 만들기로 온 값은 보인다)
      id: "wipe",
      title: t("pools.wipe.title"),
      at: { col: 1, row: 4 },
      visible: (v, ctx) => ctx.world.wipe || v.wipe !== "none",
      summary: (v) => t(`pools.wipe.mode.${v.wipe}`),
      picker: ({ v, choose }) => (
        <div className="flex flex-col gap-2">
          <ChoiceList
            label={t("pools.wipe.title")}
            choices={WIPE_MODES.map((mode) => ({
              id: mode,
              label: t(`pools.wipe.mode.${mode}`),
              detail: t(`pools.wipe.detail.${mode}`),
              current: v.wipe === mode,
              onChoose: () => choose({ ...v, wipe: mode }),
            }))}
          />
          <p className="text-xs text-muted-foreground">{t("pools.wipe.help")}</p>
        </div>
      ),
    },
    {
      id: "folder",
      title: t("folders.folder"),
      at: { col: 2, row: 3 },
      visible: (_, ctx) => ctx.world.folders.any,
      summary: (v, ctx) =>
        v.folder === ""
          ? t("folders.root")
          : (ctx.world.folders.inside.find((f) => f.id === v.folder)?.path ?? v.folder),
      auto: (v, ctx) =>
        v.folder !== "" && v.folder === ctx.folder ? t("storageCreate.pool.why.folder") : null,
      picker: ({ v, ctx, choose }) => (
        <ChoiceList
          label={t("folders.folder")}
          choices={[
            ...(ctx.world.folders.root ? [{ id: "", path: t("folders.root") }] : []),
            ...ctx.world.folders.inside,
          ].map((f) => ({
            id: f.id || "root",
            label: f.path,
            current: v.folder === f.id,
            onChoose: () => choose({ ...v, folder: f.id }),
          }))}
        />
      ),
    },
  ];

  return {
    id: "pool",
    title: () => t("pools.createTitle"),
    initial: (ctx) => {
      const start = from
        ? poolFormFrom(from, ctx.world.taken)
        : emptyPoolForm(ctx.world.taken, ctx.folder);
      const chosen = POOL_PRESETS.find((p) => p.id === preset);
      // 종류 안내의 [이 종류로 풀 만들기](계획 116): `preset=kind:<종류>`
      const kind = POOL_KINDS.find((k) => preset === `kind:${k}`);
      return chosen
        ? chosen.apply(start, ctx.world.taken)
        : kind
          ? withKind(start, kind, ctx.world.taken)
          : start;
    },
    panels,
    links: [{ from: "kind", to: "connection" }],
    problems: (v, ctx) =>
      Object.entries(poolErrors(v, known(ctx.world), ctx.world.san)).map(
        ([field, key]): Problem => ({
          at: FIELDS[field]![0],
          field: FIELDS[field]![1],
          key,
          level: "error",
          source: "browser",
        }),
      ),
    request: (v, ctx) => poolRequest(v, known(ctx.world), ctx.world.san),
    // 요청 보기에서 CHAP 비밀은 가린다(계획 91)
    mask: maskChap,
    submit: async (req) => {
      await call(api.POST("/storage-pools", { body: req }));
      toast.success(t("storageCreate.pools.created", { name: req.name }));
      return { name: req.name };
    },
    sentence: (v, ctx) =>
      t("storageCreate.pool.sentence", {
        kind: t(`pools.kinds.${v.kind}`),
        name: v.name || "…",
        where:
          v.nodes.length === 0
            ? t("storageCreate.pool.everyNode")
            : t("storageCreate.pool.someNodes", { count: v.nodes.length }),
        place: where(v) || "…",
        nodes: ctx.world.nodes?.length ?? 0,
      }),
    presets: POOL_PRESETS.map((p) => ({
      id: p.id,
      label: t(`storageCreate.pool.preset.${p.id}`),
      apply: (v, ctx) => p.apply(v, ctx.world.taken),
    })),
  };
}

/** 종류별 연결 칸(옛 서랍의 칸 그대로 — 같은 id·이름표·설명) */
function Connection({
  v,
  set,
  errors,
  show,
  san,
  connect,
}: {
  v: PoolForm;
  set(patch: Partial<PoolForm>, clear?: readonly string[]): void;
  errors: Record<string, string>;
  show(errors: Record<string, string>): void;
  /** 추가 포털·CHAP 칸(계획 91) */
  san: boolean;
  /** NVMe/TCP와 LUN 찾기(계획 181) */
  connect: boolean;
}) {
  const { t } = useTranslation();
  const text = (
    id: string,
    key: keyof PoolForm,
    label: string,
    error: string | undefined,
    help: string,
    placeholder?: string,
    info?: string,
  ) => (
    <Field key={id} id={id} label={label} error={error} help={help} info={info}>
      {(a11y) => (
        <Input
          id={id}
          placeholder={placeholder}
          value={v[key] as string}
          onChange={(e) => set({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  const check = (id: string, key: "shared" | "iscsi" | "nvmeAuth", label: string, hint: string) => (
    <div key={id} className="flex flex-col gap-1.5">
      <div className="flex items-center gap-2">
        <Checkbox
          id={id}
          checked={v[key]}
          // iSCSI를 바꾸면 포털·타깃의 앞 오류는 맞지 않으므로 지운다.
          onCheckedChange={(on) =>
            set({ [key]: on === true }, key === "iscsi" ? ["portal", "target"] : [])
          }
          aria-describedby={`${id}-hint`}
        />
        <Label htmlFor={id}>{label}</Label>
      </div>
      <p id={`${id}-hint`} className="text-xs text-muted-foreground">
        {hint}
      </p>
    </div>
  );
  const sharedVg = text(
    "pool-vg",
    "vg",
    t("storageCreate.pools.vg"),
    errors.vg,
    t("storageCreate.help.pools.sharedVg"),
    "san",
  );
  const cephClient = [
    text(
      "pool-ceph-user",
      "cephUser",
      t("storageCreate.pools.cephUser"),
      errors.cephUser,
      t("storageCreate.pools.cephUserHint"),
    ),
    text(
      "pool-ceph-conf",
      "cephConf",
      t("storageCreate.pools.cephConf"),
      errors.cephConf,
      t("storageCreate.pools.cephConfHint"),
    ),
  ];
  const fields = {
    dir: [
      text(
        "pool-path",
        "path",
        t("storageCreate.pools.path"),
        errors.path,
        t("storageCreate.pools.pathHint"),
        "/var/lib/orbivisor/pool",
      ),
      // 밖에서 마운트한 공유 디렉터리. 공유가 아닌 풀의 VM은 볼륨이 있는 노드에서만 돈다.
      check("pool-shared", "shared", t("pools.shared"), t("storageCreate.pools.sharedHint")),
    ],
    nfs: [
      text(
        "pool-server",
        "nfsServer",
        t("storageCreate.pools.server"),
        errors.server,
        t("storageCreate.pools.serverHint"),
        "nas.lan",
      ),
      text(
        "pool-export",
        "nfsExport",
        t("storageCreate.pools.export"),
        errors.export,
        t("storageCreate.pools.exportHint"),
        "/srv/vm",
      ),
      text(
        "pool-options",
        "nfsOptions",
        t("storageCreate.pools.options"),
        errors.options,
        t("storageCreate.pools.optionsHint"),
      ),
    ],
    "lvm-thin": [
      text(
        "pool-vg",
        "vg",
        t("storageCreate.pools.vg"),
        errors.vg,
        t("storageCreate.help.pools.vg"),
        "vg0",
      ),
      text(
        "pool-thinpool",
        "thinpool",
        t("storageCreate.pools.thinpool"),
        errors.thinpool,
        t("storageCreate.help.pools.thinpool"),
        "thinpool",
        "storageCreate.pools.thinpool",
      ),
    ],
    zfs: [
      text(
        "pool-dataset",
        "dataset",
        t("storageCreate.pools.dataset"),
        errors.dataset,
        t("storageCreate.help.pools.dataset"),
        "tank/opl",
      ),
    ],
    rbd: [
      text(
        "pool-ceph-pool",
        "cephPool",
        t("storageCreate.pools.cephPool"),
        errors.cephPool,
        t("storageCreate.help.pools.cephPool"),
        "rbd",
      ),
      text(
        "pool-namespace",
        "namespace",
        t("storageCreate.pools.namespace"),
        errors.namespace,
        t("storageCreate.help.pools.namespace"),
      ),
      ...cephClient,
    ],
    cephfs: [
      text(
        "pool-ceph-fs",
        "cephFs",
        t("storageCreate.pools.cephFs"),
        errors.cephFs,
        t("storageCreate.help.pools.cephFs"),
        "files",
      ),
      text(
        "pool-cephfs-path",
        "cephfsPath",
        t("storageCreate.pools.cephfsPath"),
        errors.cephfsPath,
        t("storageCreate.help.pools.cephfsPath"),
        "/orbivisor",
      ),
      ...cephClient,
    ],
    "lvm-shared": [
      ...(connect ? [] : [sharedVg]),
      // FC·멀티패스처럼 노드가 이미 LUN을 보면 로그인하지 않는다.
      connect ? (
        <LinkChoice key="pool-link" v={v} set={set} />
      ) : (
        check(
          "pool-iscsi",
          "iscsi",
          t("storageCreate.pools.iscsi"),
          t("storageCreate.pools.iscsiHint"),
        )
      ),
      ...(v.iscsi
        ? [
            text(
              "pool-portal",
              "portal",
              t("storageCreate.pools.portal"),
              errors.portal,
              t("storageCreate.pools.portalHint"),
              "san.lan:3260",
            ),
            text(
              "pool-target",
              "target",
              t("storageCreate.pools.target"),
              errors.target,
              t("storageCreate.pools.targetHint"),
              "iqn.2003-01.org.example:storage",
            ),
            ...(san
              ? [
                  <PortalList
                    key="pool-portals"
                    id="pool-portals"
                    portals={v.portals}
                    primary={v.portal}
                    onChange={(portals) => set({ portals })}
                  />,
                  <div key="pool-chap" className="flex flex-col gap-1.5">
                    <div className="flex items-center gap-2">
                      <Checkbox
                        id="pool-chap"
                        checked={v.chapOn}
                        onCheckedChange={(on) =>
                          set(
                            { chapOn: on === true },
                            CHAP_ERRORS.map((f) => `chap.${f}`),
                          )
                        }
                        aria-describedby="pool-chap-hint"
                      />
                      <Label htmlFor="pool-chap">{t("san.chap.enable")}</Label>
                    </div>
                    <p id="pool-chap-hint" className="text-xs text-muted-foreground">
                      {t("san.chap.enableHint")}
                    </p>
                  </div>,
                  ...(v.chapOn
                    ? [
                        <ChapFields
                          key="pool-chap-fields"
                          value={v.chap}
                          onChange={(chap) => set({ chap })}
                          errors={Object.fromEntries(
                            CHAP_ERRORS.flatMap((f) =>
                              errors[`chap.${f}`] ? [[f, errors[`chap.${f}`]]] : [],
                            ),
                          )}
                        />,
                      ]
                    : []),
                ]
              : []),
          ]
        : []),
      ...(v.nvme
        ? [
            <PortalList
              key="pool-nvme-portals"
              id="pool-nvme-portals"
              portals={v.nvmePortals}
              primary=""
              nvme
              missing={v.nvmePortals.length === 0 ? errors.nvmePortals : undefined}
              onChange={(nvmePortals) => set({ nvmePortals })}
            />,
            text(
              "pool-nqn",
              "nqn",
              t("san.nvme.nqn"),
              errors.nqn,
              t("san.nvme.nqnHint"),
              "nqn.2014-08.org.example:storage",
            ),
            check(
              "pool-nvme-auth",
              "nvmeAuth",
              t("san.nvme.auth"),
              t(v.nvmeAuth ? "san.nvme.authHint" : "san.nvme.authOff"),
            ),
            ...(v.nvmeAuth
              ? [
                  <NvmeKeyFields
                    key="pool-nvme-keys"
                    id="pool-nvme"
                    value={v.nvmeKey}
                    mutual={v.nvmeMutualKey}
                    errors={{ key: errors.nvmeKey, mutual: errors.nvmeMutualKey }}
                    onChange={(k) =>
                      set({
                        ...(k.key !== undefined && { nvmeKey: k.key }),
                        ...(k.mutual !== undefined && { nvmeMutualKey: k.mutual }),
                      })
                    }
                  />,
                ]
              : []),
          ]
        : []),
      ...(connect
        ? [
            <SanLunFinder
              key={`luns-${sanLink(v)}`}
              vg={v.vg}
              request={() => {
                const found = sanLinkErrors(v, san);
                show(found);
                return Object.keys(found).length > 0 ? undefined : sanLinkBody(v, san);
              }}
              onChoose={(vg) => set({ vg }, ["vg"])}
            />,
            sharedVg,
          ]
        : []),
    ],
  }[v.kind];
  return (
    <>
      <p className="text-xs text-muted-foreground">{t(`pools.kindHint.${v.kind}`)}</p>
      {fields}
    </>
  );
}

/** 공유 LVM의 접속 고르기(계획 181): 이미 보임 / iSCSI / NVMe/TCP */
function LinkChoice({
  v,
  set,
}: {
  v: PoolForm;
  set(patch: Partial<PoolForm>, clear?: readonly string[]): void;
}) {
  const { t } = useTranslation();
  const now = sanLink(v);
  return (
    <div role="radiogroup" aria-labelledby="pool-link" className="flex flex-col gap-2">
      <span id="pool-link" className="text-sm font-medium">
        {t("san.link.label")}
      </span>
      {(["none", "iscsi", "nvme"] as const).map((link) => (
        <label key={link} className="flex items-start gap-2 text-sm">
          <input
            type="radio"
            name="pool-link"
            value={link}
            checked={now === link}
            // 접속을 바꾸면 앞 접속 칸의 오류는 맞지 않으므로 지운다.
            onChange={() =>
              set({ iscsi: link === "iscsi", nvme: link === "nvme" }, Object.keys(FIELDS))
            }
            className="mt-1"
          />
          <span className="flex flex-col">
            <span className="font-medium">{t(`san.link.${link}`)}</span>
            <span className="text-xs text-muted-foreground">{t(`san.link.${link}Hint`)}</span>
          </span>
        </label>
      ))}
    </div>
  );
}

/** CHAP 칸 이름(오류 `chap.<칸>`) */
const CHAP_ERRORS = ["user", "secret", "mutualUser", "mutualSecret"] as const;

/** 노드 고르기: "모두"(빈 목록 — 기본)나 고른 노드. "모두"를 끄고 아직 고르지 않았으면 그대로 모든 노드다. */
function NodesPicker({ v, ctx, set }: PickerProps<PoolForm, World>) {
  const { t } = useTranslation();
  const [all, setAll] = useState(v.nodes.length === 0);
  const ids = known(ctx.world);
  return (
    <div id="pool-nodes" tabIndex={-1} className="flex flex-col gap-2 outline-none">
      {ctx.world.nodes === undefined ? (
        <ListPending error={ctx.world.nodesError} />
      ) : (
        <MultiPick
          label={t("storageCreate.pools.nodes")}
          items={ctx.world.nodes.map((n) => ({ id: n.id, label: n.name }))}
          value={v.nodes.filter((id) => ids.includes(id))}
          all={all}
          onAll={(on) => {
            setAll(on);
            set({ ...v, nodes: [] });
          }}
          onChange={(nodes) => set({ ...v, nodes })}
        />
      )}
      <p className="text-xs text-muted-foreground">{t("storageCreate.pools.nodesHint")}</p>
    </div>
  );
}
