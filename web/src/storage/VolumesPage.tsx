import { Download, Plus, Upload } from "lucide-react";
import { lazy, type RefObject, Suspense, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { Vm, Volume } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { PageHeader } from "@/components/PageHeader";
import { StatusChip } from "@/components/StatusChip";
import { ConfigRowActions } from "@/components/ConfigRowActions";
import { SplitButton } from "@/components/SplitButton";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import { LockChip } from "@/encryption/LockChip";
import { isImage } from "@/images/library";
import { isIso } from "@/isos/isos";
import { toast } from "sonner";
import { KubernetesChip, KubernetesDeleteWarning } from "@/kubernetes/chip";
import { formatBytes } from "@/lib/format";
import { errorMessage } from "@/i18n/errors";
import { useCreateParam } from "@/lib/createParam";
import { clusterHas, LVM_SHARED_QCOW2, onSharedLvm } from "@/storage/san";
import { CopyToQcow2Dialog } from "@/storage/SanParts";
import { MoveVolumeDialog } from "@/storage/MoveVolumeDialog";
import { isShared } from "@/storage/pools";
import { useSanStrings } from "@/storage/sanStrings";
import { poolWipe } from "@/storage/wipe";
import { trackTask } from "@/tasks/tasks";
import { isTemplate } from "@/templates/templates";
import { isStopped } from "@/vms/actions";
import { gibToBytes } from "@/vms/form";

const MIB = 1024 ** 2;

/** 빈 볼륨·디스크 이미지 빠른 카드(늦게 받는 조각 — 문구와 함께) */
const VolumeCard = lazy(() => import("@/storage/create/load").then((m) => m.loadVolumeCard()));
const ImageCard = lazy(() => import("@/storage/create/load").then((m) => m.loadImageCard()));

/** 주소 쿼리의 거름 키 */
const ISO_KEY = ["iso"];

export function VolumesPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const volumes = useList("volume");
  const vms = useList("vm");
  const nodes = useList("node");
  const pools = useList("storage-pool");
  // 목록 위 제자리 카드: 빈 볼륨·디스크 이미지(올리기·받기). null은 아직 연 적 없음 — 접어도 값은 카드에 남는다
  const [creating, setCreating] = useState<boolean | null>(null);
  const [adding, setAdding] = useState<boolean | null>(null);
  const create = () => {
    setAdding((a) => (a === null ? null : false));
    setCreating(true);
  };
  const add = () => {
    setCreating((c) => (c === null ? null : false));
    setAdding(true);
  };
  /** 접으면 머리의 단추로 */
  const back = () =>
    setTimeout(() => document.querySelector<HTMLElement>("#volumes-add button")?.focus());
  const state = useTableState("volumes", ISO_KEY);
  // ISO 이미지는 ISO 화면에서 다룬다. 거르기 칩(`?iso=1`)으로 함께 볼 수 있다.
  const showIsos = state.get("iso") === "1";
  const [deleting, setDeleting] = useState<Volume | null>(null);
  const [flattening, setFlattening] = useState<Volume | null>(null);
  // 공유 LVM qcow2 볼륨이 잡아 둔 스냅샷 공간 돌려주기(계획 190): 모든 노드가 알 때만
  const [reclaiming, setReclaiming] = useState<Volume | null>(null);
  const reclaims = clusterHas(nodes.data, "volume-reclaim");
  // 공유 LVM raw 볼륨 → 같은 풀 qcow2 사본(계획 91 §11). 모든 노드가 LV 위 qcow2를 알 때만.
  const [copying, setCopying] = useState<Volume | null>(null);
  const copies = useSanStrings() && clusterHas(nodes.data, LVM_SHARED_QCOW2);
  // 다른 풀로 옮기기·공유 볼륨(계획 121): 모든 노드가 알 때만
  const moves = clusterHas(nodes.data, "disk-move");
  const shares = clusterHas(nodes.data, "shared-disks");
  const [moving, setMoving] = useState<Volume | null>(null);
  const [sharing, setSharing] = useState<Volume | null>(null);
  // 볼륨 id. 대화상자는 살아 있는 목록에서 찾아 지금 크기를 최신으로 보인다.
  const [resizing, setResizing] = useState<string | null>(null);
  const resizingVolume = volumes.data?.find((v) => v.id === resizing);
  // 트리거 없이 연 대화상자는 닫힐 때 포커스를 돌려줄 곳을 모르므로 연 버튼을 기억한다.
  const opener = useRef<HTMLElement | null>(null);
  // 볼륨 권한은 그 VM·풀을 따른다(계획 62). 어딘가에 권한이 있으면 단추를 두고 서버가 막는다.
  const write = perms.anywhere("storage.allocate");
  useCreateParam(create, write);
  // 서버는 VM spec의 디스크와 CD-ROM 매체로 사용 중인지 판단한다(`attached_to`는 마지막으로 실행한 VM이다).
  const { userByVolume, usersOf } = useMemo(() => {
    const users = new Map<string, Vm>();
    // 공유 볼륨은 여러 VM이 쓴다 — 디스크로 쓰는 VM 수
    const counts = new Map<string, number>();
    for (const vm of vms.data ?? []) {
      for (const d of vm.spec.disks ?? []) {
        counts.set(d.volume, (counts.get(d.volume) ?? 0) + 1);
      }
    }
    for (const vm of vms.data ?? []) {
      const media = [...(vm.spec.cdroms ?? []), ...(vm.status.hardware?.cdroms ?? [])];
      for (const name of [
        ...(vm.spec.disks ?? []).map((d) => d.volume),
        ...media.flatMap((c) => (c.iso ? [c.iso] : [])),
      ]) {
        // 목록에서 먼저 나온 VM을 보인다.
        if (!users.has(name)) {
          users.set(name, vm);
        }
      }
    }
    return { userByVolume: users, usersOf: (name: string) => counts.get(name) ?? 0 };
  }, [vms.data]);
  const shown = (volumes.data ?? []).filter((v) => showIsos || !isIso(v));
  const nameById = useMemo(() => new Map(volumes.data?.map((v) => [v.id, v.name])), [volumes.data]);
  // 연결 복제의 기반인 볼륨(id). 복제를 지우거나 평탄화하기 전에는 지울 수 없다.
  const bases = useMemo(
    () => new Set(volumes.data?.flatMap((v) => (v.spec.base != null ? [v.spec.base] : []))),
    [volumes.data],
  );
  const nodeById = useMemo(() => new Map(nodes.data?.map((n) => [n.id, n])), [nodes.data]);

  /** 이미지로 표시(계획 116 — `PUT /volumes/{key}/role`) */
  const markImage = async (volume: Volume) => {
    try {
      await call(
        api.PUT("/volumes/{key}/role", {
          params: { path: { key: volume.id } },
          body: { image: true },
        }),
      );
      toast.success(t("volumes.markedImage", { name: volume.name }));
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  };

  /** 행 동작을 막는 까닭 */
  const info = (volume: Volume) => {
    const vm = userByVolume.get(volume.name);
    const ready = volume.status.phase === "ready";
    // 만드는 중인 볼륨은 서버가 크기를 바꾸지 않는다(volume_not_ready).
    // 템플릿의 디스크는 크기를 바꾸거나 지울 수 없다(배포 때 크기를 준다).
    const ofTemplate = vm !== undefined && isTemplate(vm);
    const replica = volume.spec.replica_of !== undefined;
    const resizeReason = !ready
      ? "volumes.reason.notReady"
      : replica
        ? "volumes.reason.replica"
        : isIso(volume)
          ? "volumes.reason.iso"
          : ofTemplate
            ? "volumes.reason.template"
            : null;
    // 서버는 VM이 쓰거나 아직 만드는 볼륨을 지우지 않는다. VM 목록을 다 읽어야 안다.
    const deleteReason = !ready
      ? "volumes.reason.notReady"
      : replica
        ? "volumes.reason.replica"
        : !vms.isSuccess
          ? "volumes.reason.vmsUnknown"
          : ofTemplate
            ? "volumes.reason.template"
            : vm
              ? "volumes.reason.inUse"
              : bases.has(volume.id)
                ? "volumes.reason.hasClones"
                : null;
    // 평탄화와 스냅샷 공간 회수는 꺼진 VM의 디스크만(실행 중에는 없다).
    const busyReason = !ready
      ? "volumes.reason.notReady"
      : replica
        ? "volumes.reason.replica"
        : null;
    const flattenReason = busyReason ?? (vm && !isStopped(vm) ? "volumes.reason.vmRunning" : null);
    return { resizeReason, deleteReason, flattenReason, busyReason };
  };
  /** 공유 켜기·끄기를 막는 까닭(서버도 같은 규칙으로 409) */
  const shareReason = (volume: Volume) => {
    const pool = pools.data?.find((p) => p.name === volume.spec.pool);
    if (!volume.spec.shared && (volume.spec.format !== "raw" || (pool && !isShared(pool)))) {
      return t("volumes.reason.sharedPool");
    }
    const running = (vms.data ?? []).some(
      (vm) => (vm.spec.disks ?? []).some((d) => d.volume === volume.name) && !isStopped(vm),
    );
    return running ? t("volumes.reason.sharedRunning") : null;
  };
  const columns: Column<Volume>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (volume) => volume.name,
      className: "font-medium",
      // 긴 이름은 말줄임(전체는 풍선) — 표를 옆으로 밀지 않게
      cell: (volume) => (
        <span className="flex min-w-0 items-center gap-2">
          <span title={volume.name} className="max-w-48 truncate">
            {volume.name}
          </span>
          {isIso(volume) && <Badge variant="outline">ISO</Badge>}
          {isImage(volume) && <Badge variant="outline">{t("volumes.imageBadge")}</Badge>}
          {volume.spec.shared && <Badge variant="outline">{t("volumes.shared")}</Badge>}
          {volume.spec.replica_of && <Badge variant="outline">{t("volumes.replica")}</Badge>}
          <LockChip item={volume} />
          <KubernetesChip labels={volume.labels} compact />
        </span>
      ),
    },
    {
      id: "pool",
      header: t("volumes.pool"),
      value: (volume) => volume.spec.pool,
      cell: (volume) => (
        <span title={volume.spec.pool} className="block max-w-40 truncate">
          {volume.spec.pool}
        </span>
      ),
    },
    {
      id: "size",
      header: t("volumes.size"),
      value: (volume) => volume.spec.size_bytes,
      // 가져오는 볼륨은 끝나기 전까지 크기를 모른다.
      cell: (volume) => (volume.spec.size_bytes > 0 ? formatBytes(volume.spec.size_bytes) : "—"),
    },
    {
      id: "allocated",
      header: t("volumes.allocated"),
      value: (volume) => volume.status.allocated_bytes ?? -1,
      priority: 2,
      cell: (volume) =>
        volume.status.allocated_bytes !== null ? formatBytes(volume.status.allocated_bytes) : "—",
    },
    {
      id: "format",
      header: t("volumes.format"),
      priority: 3,
      cell: (volume) => volume.spec.format,
    },
    {
      id: "base",
      header: t("volumes.base"),
      priority: 3.5,
      cell: (volume) =>
        volume.spec.base != null
          ? (nameById.get(volume.spec.base) ?? volume.spec.base.slice(-8))
          : "—",
    },
    {
      id: "state",
      header: t("common.state"),
      value: (volume) => volume.status.phase,
      cell: (volume) => (
        <StatusChip
          tone={volume.status.phase === "ready" ? "success" : "info"}
          busy={volume.status.phase !== "ready"}
        >
          {t(`volumes.phase.${volume.status.phase}`)}
        </StatusChip>
      ),
    },
    {
      id: "node",
      header: t("common.node"),
      priority: 3.5,
      cell: (volume) =>
        (volume.status.node ? nodeById.get(volume.status.node)?.name : undefined) ??
        volume.status.node?.slice(-8) ??
        "—",
    },
    {
      id: "vm",
      header: t("volumes.vm"),
      priority: 2,
      cell: (volume) => {
        const vm = userByVolume.get(volume.name);
        const more = usersOf(volume.name) - 1;
        return vm ? (
          <span>
            <Link
              to={`/vms/${encodeURIComponent(vm.name)}`}
              className="underline-offset-4 hover:underline"
            >
              {vm.name}
            </Link>
            {more > 0 && (
              <span
                className="text-muted-foreground"
                title={t("volumes.sharedUsers", { count: more + 1 })}
              >
                {" "}
                +{more}
              </span>
            )}
          </span>
        ) : (
          "—"
        );
      },
    },
  ];
  if (write) {
    columns.push({
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (volume) => {
        const { resizeReason, deleteReason, flattenReason, busyReason } = info(volume);
        return (
          <ConfigRowActions
            target={{ kind: "volume", id: volume.id, name: volume.name }}
            primary={{
              id: "resize",
              label: t("volumes.resize"),
              reason: resizeReason && t(resizeReason),
              onSelect: (el) => {
                opener.current = el;
                setResizing(volume.id);
              },
            }}
            items={[
              moves &&
                !isIso(volume) && {
                  id: "move",
                  label: t("volumes.move"),
                  reason: busyReason && t(busyReason),
                  onSelect: (el) => {
                    opener.current = el;
                    setMoving(volume);
                  },
                },
              shares &&
                !isIso(volume) && {
                  id: "share",
                  label: volume.spec.shared ? t("volumes.unshare") : t("volumes.share"),
                  reason: busyReason ? t(busyReason) : shareReason(volume),
                  onSelect: (el) => {
                    opener.current = el;
                    setSharing(volume);
                  },
                },
              copies &&
                volume.spec.format === "raw" &&
                !isIso(volume) &&
                onSharedLvm(volume, pools.data ?? []) && {
                  id: "copy-qcow2",
                  label: t("san.volumes.copy"),
                  reason: flattenReason && t(flattenReason),
                  onSelect: (el) => {
                    opener.current = el;
                    setCopying(volume);
                  },
                },
              // 이미지 라이브러리(계획 116): VM이 쓰지 않는 준비된 디스크를 이미지로
              !isIso(volume) &&
                !isImage(volume) &&
                !userByVolume.get(volume.name) && {
                  id: "mark-image",
                  label: t("volumes.markImage"),
                  reason: busyReason && t(busyReason),
                  onSelect: () => void markImage(volume),
                },
              reclaims &&
                volume.spec.format === "qcow2" &&
                onSharedLvm(volume, pools.data ?? []) && {
                  id: "reclaim",
                  label: t("volumes.reclaim"),
                  reason: flattenReason && t(flattenReason),
                  onSelect: (el) => {
                    opener.current = el;
                    setReclaiming(volume);
                  },
                },
              volume.spec.base != null && {
                id: "flatten",
                label: t("volumes.flatten"),
                reason: flattenReason && t(flattenReason),
                onSelect: (el) => {
                  opener.current = el;
                  setFlattening(volume);
                },
              },
              {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                reason: deleteReason && t(deleteReason),
                onSelect: (el) => {
                  opener.current = el;
                  setDeleting(volume);
                },
              },
            ]}
          />
        );
      },
    });
  }

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="volumes-title"
        nav="/volumes"
        intro={t("help.volumes.intro")}
        actions={
          write && (
            <div id="volumes-add">
              <SplitButton
                icon={<Plus />}
                label={t("volumes.createTitle")}
                onClick={create}
                items={[
                  {
                    id: "upload",
                    icon: <Upload />,
                    label: t("volumes.uploadData"),
                    onSelect: add,
                  },
                  {
                    id: "download",
                    icon: <Download />,
                    label: t("downloads.open"),
                    onSelect: add,
                  },
                ]}
              />
            </div>
          )
        }
      />
      {creating !== null && (
        <Suspense fallback={null}>
          <VolumeCard
            open={creating}
            onOpenChange={(o) => {
              setCreating(o);
              if (!o) {
                back();
              }
            }}
          />
        </Suspense>
      )}
      {adding !== null && (
        <Suspense fallback={null}>
          <ImageCard
            content="disk"
            open={adding}
            onOpenChange={(o) => {
              setAdding(o);
              if (!o) {
                back();
              }
            }}
          />
        </Suspense>
      )}
      <DataTable
        id="volumes"
        rows={shown}
        columns={columns}
        rowId={(volume) => volume.id}
        rowName={(volume) => volume.name}
        query={volumes}
        empty={t("volumes.empty")}
        emptyState={
          // ISO만 숨겨 비었으면 표(와 "ISO 이미지" 거르기 칩)를 그대로 둔다.
          volumes.isSuccess && volumes.data.length === 0 ? (
            <EmptyState
              title={t("volumes.empty")}
              description={t("help.volumes.empty")}
              help="volumes.page"
            />
          ) : undefined
        }
        labelledBy="volumes-title"
        state={state}
        search={(volume) => `${volume.name} ${volume.spec.pool}`}
        keys
        chips
        filters={[
          {
            // ISO 이미지는 ISO 화면에서 다룬다 — 이 칩(`?iso=1`)으로 함께 볼 수 있다
            id: "iso",
            label: t("volumes.isoFilter"),
            options: [{ value: "1", label: t("volumes.isoInclude") }],
            test: () => true,
          },
        ]}
      />
      {copying && (
        <CopyToQcow2Dialog volume={copying} returnFocus={opener} onClose={() => setCopying(null)} />
      )}
      {moving && (
        <MoveVolumeDialog volume={moving} returnFocus={opener} onClose={() => setMoving(null)} />
      )}
      <ConfirmDialog
        open={sharing !== null}
        onOpenChange={(open) => !open && setSharing(null)}
        returnFocus={opener}
        title={t(sharing?.spec.shared ? "volumes.unshareTitle" : "volumes.shareTitle", {
          name: sharing?.name,
        })}
        description={t(
          sharing?.spec.shared ? "volumes.unshareDescription" : "volumes.shareDescription",
        )}
        confirmLabel={sharing?.spec.shared ? t("volumes.unshare") : t("volumes.share")}
        onConfirm={async () => {
          const volume = sharing!;
          const shared = !volume.spec.shared;
          await call(
            api.PUT("/volumes/{key}/shared", {
              params: { path: { key: volume.id } },
              body: { shared },
            }),
          );
          toast.success(
            t(shared ? "volumes.sharedOn" : "volumes.sharedOff", { name: volume.name }),
          );
        }}
      />
      {resizingVolume && (
        <ResizeVolumeDialog
          volume={resizingVolume}
          returnFocus={opener}
          onClose={() => setResizing(null)}
        />
      )}
      <ConfirmDialog
        open={flattening !== null}
        onOpenChange={(open) => !open && setFlattening(null)}
        returnFocus={opener}
        title={t("volumes.flattenTitle", { name: flattening?.name })}
        description={t("volumes.flattenDescription")}
        confirmLabel={t("volumes.flatten")}
        onConfirm={async () => {
          const volume = flattening!;
          const task = await call(
            api.POST("/volumes/{key}/flatten", { params: { path: { key: volume.id } } }),
          );
          trackTask(task, t("tasks.op.volume-flatten", { target: volume.name }));
        }}
      />
      <ConfirmDialog
        open={reclaiming !== null}
        onOpenChange={(open) => !open && setReclaiming(null)}
        returnFocus={opener}
        title={t("volumes.reclaimTitle", { name: reclaiming?.name })}
        description={t("volumes.reclaimDescription")}
        confirmLabel={t("volumes.reclaimConfirm")}
        onConfirm={async () => {
          const volume = reclaiming!;
          const task = await call(
            api.POST("/volumes/{key}/reclaim", { params: { path: { key: volume.id } } }),
          );
          trackTask(task, t("tasks.op.volume-reclaim", { target: volume.name }));
        }}
      />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener}
        title={t("volumes.deleteTitle", { name: deleting?.name })}
        description={t("volumes.deleteDescription")}
        confirmLabel={t("common.delete")}
        typeToConfirm={deleting?.name}
        onConfirm={async () => {
          const volume = deleting!;
          const task = await call(
            api.DELETE("/volumes/{key}", { params: { path: { key: volume.id } } }),
          );
          trackTask(task, t("tasks.op.volume-delete", { target: volume.name }));
        }}
      >
        {deleting && <KubernetesDeleteWarning labels={deleting.labels} what="volume" />}
        {deleting && <DeleteWipeNote volume={deleting} />}
      </ConfirmDialog>
    </div>
  );
}

/** 지우기 확인의 한 줄: 풀이 지울 때 데이터를 지우면 그 방법(계획 127-5) */
function DeleteWipeNote({ volume }: { volume: Volume }) {
  const { t } = useTranslation();
  const pools = useList("storage-pool");
  const mode = poolWipe(pools.data?.find((p) => p.name === volume.spec.pool));
  if (mode === "none") {
    return null;
  }
  return (
    <p data-delete-wipe className="text-sm text-muted-foreground">
      {t("volumes.deleteWipe", { pool: volume.spec.pool, mode: t(`pools.wipe.mode.${mode}`) })}
    </p>
  );
}

/** 볼륨 크기 늘리기. 서버는 지금보다 크고 512 바이트 배수인 크기만 받는다. */
function ResizeVolumeDialog({
  volume,
  returnFocus,
  onClose,
}: {
  volume: Volume;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const [sizeGib, setSizeGib] = useState("");
  const [error, setError] = useState<string>();

  async function submit() {
    // qcow2는 512 배수가 아닌 크기로 늘리지 못하므로 1 MiB 단위로 올린 값을 비교하고 보낸다.
    const bytes = gibToBytes(sizeGib);
    const size = bytes === undefined ? undefined : Math.ceil(bytes / MIB) * MIB;
    const found =
      size === undefined
        ? "vmForm.errors.size"
        : size <= volume.spec.size_bytes
          ? "volumes.errors.grow"
          : undefined;
    setError(found);
    if (found) {
      return false;
    }
    const task = await call(
      api.POST("/volumes/{key}/resize", {
        params: { path: { key: volume.id } },
        body: { size_bytes: size! },
      }),
    );
    trackTask(task, t("tasks.op.volume-resize", { target: volume.name }));
  }

  return (
    <FormDialog
      title={t("volumes.resizeTitle", { name: volume.name })}
      description={t("volumes.resizeDescription")}
      submitLabel={t("volumes.resize")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <p className="text-sm">
        {t("volumes.currentSize", { size: formatBytes(volume.spec.size_bytes) })}
      </p>
      <Field
        id="volume-new-size"
        label={t("volumes.newSize")}
        error={error}
        help={t("help.volumes.newSize")}
      >
        {(a11y) => (
          <Input
            id="volume-new-size"
            inputMode="decimal"
            value={sizeGib}
            onChange={(e) => setSizeGib(e.target.value)}
            {...a11y}
          />
        )}
      </Field>
    </FormDialog>
  );
}
