// 새 이전 작성기의 그릇(만들기 개편 CX-10): 원본마다 세상(지금 흐름이 읽던 목록 그대로)을 읽어 그 원본의 작성기를 화면 그릇으로
// 그린다. 원본을 바꾸면 화면(`NewMigrationPage`)이 다른 원본의 그릇으로 바꾼다 — 값은 화면이 원본마다 쥔다.
import { useQuery, useQueryClient } from "@tanstack/react-query";

import { postVolume } from "@/vms/form/submit";
import { lazy, Suspense, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { usePermissions } from "@/auth/usePermissions";
import { Composer } from "@/composer/Composer";
import { folderPath, folderTree } from "@/folders/folders";
import type { FlowHost } from "@/migrate/create/common";
import { diskSpec, type DiskWorld } from "@/migrate/create/disk";
import { esxiSpec } from "@/migrate/create/esxi";
import { ovaSpec } from "@/migrate/create/ova";
import { remoteSpec } from "@/migrate/create/remote";
import {
  type VmwareCheck,
  type VmwareDraft,
  vmwareSpec,
  type VmwareWorld,
} from "@/migrate/create/vmware";
import type { SourceId } from "@/migrate/sources";
import { settled } from "@/networks/create/common";
import { useRemotes } from "@/remotes/remotes";
import { UploadDialog } from "@/storage/UploadDialog";
import {
  type CreateMigrationRequest,
  fetchInventory,
  inventoryKey,
  type MigrationItem,
  refreshVmware,
  useInventory,
  useMigrations,
  useSources,
  vmwareErrorText,
} from "@/vmware/api";
import type { WizardForm } from "@/vmware/inventory";
import { fleetReady } from "@/vms/migrate";
import { SourceDialog } from "@/vmware/SourceDialog";

const LIST = "/migrations";

const VmMigrateDialog = lazy(() =>
  import("@/vms/VmMigrateDialog").then((m) => ({ default: m.VmMigrateDialog })),
);

function DiskCreate({ host }: { host: FlowHost }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const volumes = useList("volume");
  const networks = useList("network");
  const nodes = useList("node");
  const vms = useList("vm");
  const [uploading, setUploading] = useState(false);
  const world: DiskWorld = {
    volumes: volumes.data ?? [],
    networks: networks.data ?? [],
    nodes: nodes.data ?? [],
    vms: (vms.data ?? []).map((v) => v.name),
  };
  const spec = useMemo(
    () =>
      diskSpec(t, host, perms, {
        onUpload: () => setUploading(true),
        created: async (name) => {
          host.onDone();
          await queryClient.invalidateQueries({ queryKey: ["vm"] });
          toast.success(t("migrations.disk.created", { name }));
        },
        copyVolume: (body, signal) =>
          postVolume(queryClient, body, t("tasks.op.volume-create", { target: body.name }), signal),
      }),
    // 문구가 바뀌면 다시(값은 작성기가 쥔다)
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language],
  );
  const ready = settled(volumes) && settled(networks) && settled(nodes) && settled(vms);
  return (
    <>
      <Composer
        spec={spec}
        ctx={{ world, perms, folder: "", ready }}
        listHref={LIST}
        panel={host.panel}
        action={t("migrations.disk.create")}
        onChange={host.onChange}
      />
      {uploading && <UploadDialog onClose={() => setUploading(false)} />}
    </>
  );
}

function OvaCreate({ host, send }: { host: FlowHost; send(file: File, name: string): void }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const imports = useList("vm-import");
  // 파일은 접속한 노드로 간다(whoami가 알린다, 이미지 올리기와 같다).
  const node = useOptionalPrincipal()?.node?.name ?? null;
  const spec = useMemo(
    () => ovaSpec(t, host, perms, { send }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language],
  );
  return (
    <Composer
      spec={spec}
      ctx={{
        world: { imports: (imports.data ?? []).map((i) => i.name), node },
        perms,
        folder: "",
        ready: settled(imports),
      }}
      listHref={LIST}
      panel={host.panel}
      action={t("migrations.ova.submit")}
      onChange={host.onChange}
    />
  );
}

function EsxiCreate({ host }: { host: FlowHost }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const imports = useList("vm-import");
  const nodes = useList("node");
  // 연결과 가져오기는 접속한 노드에서 돈다(OVA 올리기와 같은 질의).
  const cluster = useQuery({ queryKey: ["cluster"], queryFn: () => call(api.GET("/cluster")) });
  const node = nodes.data?.find((n) => n.id === cluster.data?.node)?.name ?? "—";
  const spec = useMemo(
    () => esxiSpec(t, host, perms),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language],
  );
  return (
    <Composer
      spec={spec}
      ctx={{
        world: { imports: (imports.data ?? []).map((i) => i.name), node },
        perms,
        folder: "",
        ready: settled(imports),
      }}
      listHref={LIST}
      panel={host.panel}
      action={t("migrateCreate.esxi.create")}
      onChange={host.onChange}
    />
  );
}

function RemoteCreate({ host }: { host: FlowHost }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const remotes = useRemotes();
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const local = useList("vm");
  // 같은 id로 옮기기(계획 90-9)는 VM 옮기기 대화상자의 "다른 클러스터" 쪽을 그대로 연다(닫히면 작성기가 옮기기 목록으로).
  const [moving, setMoving] = useState<{
    vm: string;
    remote: string;
    mode: "live" | "cold";
    done(): void;
  } | null>(null);
  const [same, setSame] = useState(false);
  const spec = useMemo(
    () =>
      remoteSpec(t, host, perms, {
        created: async (name) => {
          host.onDone();
          await queryClient.invalidateQueries({ queryKey: ["dr-plans"] });
          toast.success(t("migrations.remote.created", { name }));
        },
        move: (req) => new Promise<void>((done) => setMoving({ ...req, done })),
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language],
  );
  const fleet = perms.anywhere("vm.fleet_move") && fleetReady(nodes.data);
  const movingVm = moving && local.data?.find((v) => v.name === moving.vm);
  return (
    <>
      <Composer
        spec={spec}
        ctx={{
          world: {
            remotes: remotes.data ?? [],
            pools: pools.data ?? [],
            nodes: nodes.data ?? [],
            fleet,
            local: local.data ?? [],
          },
          perms,
          folder: "",
          ready: settled(remotes) && settled(pools) && settled(nodes) && settled(local),
        }}
        listHref={LIST}
        panel={host.panel}
        action={t(same && fleet ? "migrations.remote.how.open" : "migrations.remote.create")}
        onChange={(v) => {
          setSame((v as { how?: string }).how !== "dr");
          host.onChange(v);
        }}
      />
      {movingVm && (
        <Suspense fallback={null}>
          <VmMigrateDialog
            vm={movingVm}
            initialWhere="remote"
            initialRemote={moving.remote}
            initialMode={moving.mode}
            onClose={() => {
              moving.done();
              setMoving(null);
            }}
          />
        </Suspense>
      )}
    </>
  );
}

/** 미리 확인이 만든 초안과 마지막 확인 — 초안 맞추기는 하나씩(rail의 확인과 "다시 확인"이 겹쳐 초안을 둘 만들지 않게) */
class DraftRun {
  chain: Promise<unknown> = Promise.resolve();
  draft: VmwareDraft | null = null;
  last: VmwareCheck | null = null;

  keep(d: VmwareDraft) {
    this.draft = d;
  }

  ran(r: VmwareCheck) {
    this.last = r;
  }

  queue(job: Promise<unknown>) {
    this.chain = job.catch(() => undefined);
  }
}

function draftOf(id: string, name: string, items: readonly MigrationItem[]): VmwareDraft {
  return { id, name, items: new Map(items.map((i) => [i.spec.source_ref, i.name])) };
}

function VmwareCreate({ host }: { host: FlowHost }) {
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const sources = useSources(perms.reads("vmware-source"));
  const migrations = useMigrations(perms.reads("vmware-migration"));
  const networks = useList("network");
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const folders = useList("folder");
  const volumes = useList("volume");
  // 고른 연결(인벤토리를 읽는다) — 작성기의 값에서
  const [source, setSource] = useState((host.kept as WizardForm | undefined)?.source ?? "");
  const inventory = useInventory(source || undefined);
  const [draft, setDraft] = useState<VmwareDraft | null>(null);
  const [preflight, setPreflight] = useState<VmwareCheck["vms"] | null>(null);
  const [adding, setAdding] = useState<((id: string) => void) | null>(null);
  const [mem] = useState(() => new DraftRun());
  const tree = folderTree(folders.data, "vm");
  const world: VmwareWorld = {
    sources: sources.data ?? [],
    sourcesRead: sources.isSuccess,
    taken: (migrations.data ?? []).map((m) => m.name).filter((n) => n !== draft?.name),
    inventory: inventory.data,
    inventoryError: inventory.isError ? vmwareErrorText(t, inventory.error) : null,
    inventoryBusy: inventory.isFetching,
    networks: (networks.data ?? []).map((n) => n.name).sort(),
    pools: (pools.data ?? []).map((p) => p.name).sort(),
    nodes: nodes.data ?? [],
    folders: tree.folders
      .filter((f) => perms.has("vm.create", { type: "object", kind: "vm", folder: f.id }))
      .map((f) => ({ id: f.id, path: folderPath(tree, f.id) }))
      .sort((a, b) => a.path.localeCompare(b.path)),
    isos: (volumes.data ?? [])
      .filter((v) => v.spec.content === "iso")
      .map((v) => v.name)
      .sort(),
    draft,
    preflight,
    admin: perms.has("cluster.admin"),
  };

  /** 초안을 만들거나(처음) 지금 값에 맞춘다(그 뒤) */
  async function sync(body: CreateMigrationRequest): Promise<VmwareDraft> {
    let d = mem.draft;
    if (!d) {
      const view = await call(api.POST("/vmware-migrations", { body }));
      d = draftOf(view.migration.id, view.migration.name, view.vms);
    } else {
      const refs = body.vms.map((vm) => vm.ref);
      const add = refs.filter((ref) => !d!.items.has(ref));
      const remove = [...d.items.keys()].filter((ref) => !refs.includes(ref));
      await call(
        api.PATCH("/vmware-migrations/{key}", {
          params: { path: { key: d.id } },
          body: {
            rules: body.rules,
            limits: body.limits,
            sync: body.sync,
            cutover: body.cutover,
            ...(add.length ? { add_vms: add.map((ref) => ({ ref })) } : {}),
            ...(remove.length ? { remove_vms: remove } : {}),
          },
        }),
      );
      const items = await call(api.GET("/vmware-vms", { params: { query: { migration: d.id } } }));
      d = draftOf(d.id, d.name, items.items);
    }
    mem.keep(d);
    setDraft(d);
    return d;
  }

  function check(body: CreateMigrationRequest, refresh = false): Promise<VmwareCheck> {
    const job = mem.chain.then(async () => {
      const d = await sync(body);
      const answer = await call(
        api.POST("/vmware-migrations/{key}/preflight", {
          params: { path: { key: d.id } },
          body: refresh ? { refresh: true } : {},
        }),
      );
      const result: VmwareCheck = { key: JSON.stringify(body), draft: d, vms: answer.vms };
      mem.ran(result);
      setPreflight(answer.vms);
      await refreshVmware(queryClient);
      return result;
    });
    mem.queue(job);
    return job.catch((err: unknown) => {
      throw new Error(vmwareErrorText(t, err), { cause: err });
    });
  }

  /** 막힌 VM을 계획에서 빼고 시작한다(설계 §13 ⑤ — 뺀 VM은 다른 계획에 넣을 수 있다). */
  async function start(body: CreateMigrationRequest) {
    let run = mem.last;
    if (!run || run.key !== JSON.stringify(body)) {
      run = await check(body);
    }
    try {
      const blocked = run.vms.filter((v) => v.level === "blocked").map((v) => v.item);
      if (run.vms.length === blocked.length) {
        throw new Error(t("migrateCreate.vmware.nothing"));
      }
      if (blocked.length > 0) {
        await call(
          api.PATCH("/vmware-migrations/{key}", {
            params: { path: { key: run.draft.id } },
            body: { remove_vms: blocked },
          }),
        );
        // 뺀 VM은 초안·확인 결과에서도 뺀다 — 시작이 실패해 다시 눌러도 이미 뺀 것을 또 빼지 않는다.
        const kept = new Map([...run.draft.items].filter(([, item]) => !blocked.includes(item)));
        const d = { ...run.draft, items: kept };
        mem.keep(d);
        setDraft(d);
        run = { ...run, draft: d, vms: run.vms.filter((v) => v.level !== "blocked") };
        mem.ran(run);
        setPreflight(run.vms);
      }
      await call(
        api.POST("/vmware-migrations/{key}/actions/start", {
          params: { path: { key: run.draft.id } },
        }),
      );
    } catch (err) {
      throw new Error(vmwareErrorText(t, err), { cause: err });
    }
    host.onDone();
    await refreshVmware(queryClient);
    toast.success(t("vmware.wizard.started", { name: run.draft.name }));
    return {
      name: run.draft.name,
      href: `/vmware-migrations/${encodeURIComponent(run.draft.name)}`,
    };
  }

  async function reload(id: string) {
    try {
      const fresh = await fetchInventory(id, true);
      queryClient.setQueryData(inventoryKey(id), fresh);
      return new Set(fresh.inventory.vms.map((vm) => vm.moref));
    } catch (err) {
      toast.error(vmwareErrorText(t, err));
      return null;
    }
  }

  // 그릇의 일은 화면 상태를 읽지 않는다(초안·확인은 `mem`에) — 작성기 명세는 문구가 바뀔 때만 다시
  const spec = useMemo(
    () =>
      vmwareSpec(t, host, perms, { addSource: (f) => setAdding(() => f), reload, check, start }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, i18n.language],
  );
  const ready =
    settled(sources) &&
    settled(migrations) &&
    settled(networks) &&
    settled(pools) &&
    settled(nodes) &&
    settled(folders);
  return (
    <>
      <Composer
        spec={spec}
        ctx={{ world, perms, folder: "", ready }}
        listHref={LIST}
        panel={host.panel}
        action={t("migrateCreate.vmware.start")}
        onChange={(v) => {
          setSource(v.source);
          host.onChange(v);
        }}
      />
      {adding && (
        <SourceDialog
          taken={(sources.data ?? []).map((s) => s.name)}
          onClose={() => setAdding(null)}
          onSaved={(id) => adding(id)}
        />
      )}
    </>
  );
}

/** 원본 `source`의 작성기 */
export function MigrationCreate({
  source,
  host,
  sendOva,
}: {
  source: SourceId;
  host: FlowHost;
  sendOva(file: File, name: string): void;
}) {
  switch (source) {
    case "disk":
      return <DiskCreate host={host} />;
    case "ova":
      return <OvaCreate host={host} send={sendOva} />;
    case "esxi":
      return <EsxiCreate host={host} />;
    case "orbivisor":
      return <RemoteCreate host={host} />;
    case "vmware":
      return <VmwareCreate host={host} />;
    default:
      return null;
  }
}
