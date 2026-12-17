import { useQueryClient } from "@tanstack/react-query";
import { HardDrive, Upload } from "lucide-react";
import { lazy, Suspense, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";

import { api, call } from "@/api/client";
import { useList, useSettings } from "@/api/live";
import { useTaskIndex } from "@/api/taskIndex";
import type { Volume } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { RowActions, useOpener } from "@/components/RowActions";
import { ChipSlot, StatusChip } from "@/components/StatusChip";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { imageStore, imageVolumes, storeRank, vmsFromImage, whereOf } from "@/images/library";
import { useCreateParam } from "@/lib/createParam";
import { formatBytes } from "@/lib/format";
import { patchSettings, settingsError } from "@/settings/save";
import { clusterHas } from "@/storage/san";
import { describeProgress, trackTask } from "@/tasks/tasks";
import { toast } from "sonner";

/** 올리기·받기 카드(늦게 받는 조각 — 문구와 함께) */
const ImageCard = lazy(() => import("@/storage/create/load").then((m) => m.loadImageCard()));

/** 서버 기능(계획 116): 설정 `images`를 받는다 */
export const IMAGE_LIBRARY = "image-library";

const PHASES = ["pending", "ready"] as const;

/**
 * 이미지 화면의 디스크 이미지 보기(계획 116 — 설계 §2): 풀의 이미지 볼륨(레이블 `orbivisor.io/role=image`)과 저장 위치(공유 / 어느
 * 노드), 크기·형식, 이 이미지로 만든 VM. 올리기는 조각 업로드·이어 올리기·가져오기 폴더·URL(내부 HTTP)을 쓰는 같은 카드에 이미지
 * 표시를 붙인 것이고, 저장 풀의 첫 후보는 이미지 저장소(설정 — 없으면 공유 파일 → 공유 블록 → 로컬 차례의 추천)다. 줄의 주 동작은
 * [VM 만들기](이미지를 복사한 디스크로 VM 만들기 화면을 연다).
 */
export function DiskImagesView({
  header,
  unreachable,
}: {
  header(actions: React.ReactNode): React.ReactNode;
  /** 인터넷 카탈로그에 닿지 않는다(폐쇄망 설정 또는 닿음 확인) */
  unreachable: boolean;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const volumes = useList("volume");
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const vms = useList("vm");
  const settings = useSettings();
  const tasksByTarget = useTaskIndex();
  const state = useTableState("disk-images");
  const opener = useOpener();
  const [adding, setAdding] = useState<boolean | null>(null);
  const [unmarking, setUnmarking] = useState<Volume | null>(null);
  const [deleting, setDeleting] = useState<Volume | null>(null);
  const write = perms.anywhere("storage.allocate");
  const add = () => setAdding(true);
  useCreateParam(add, write);
  const images = useMemo(() => imageVolumes(volumes.data ?? []), [volumes.data]);
  const store = imageStore(pools.data ?? [], settings.data?.spec.images?.pool);
  const poolOf = (v: Volume) => pools.data?.find((p) => p.name === v.spec.pool);

  const columns: Column<Volume>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (v) => v.name,
      className: "font-medium",
      cell: (v) => v.name,
    },
    {
      id: "where",
      header: t("imageLib.where.title"),
      cell: (v) => {
        const where = whereOf(v, pools.data ?? [], nodes.data ?? []);
        return (
          <span className="flex flex-col">
            <span>{v.spec.pool}</span>
            <span
              className={where.shared ? "text-xs text-muted-foreground" : "text-xs text-warning-fg"}
            >
              {where.shared
                ? t("imageLib.where.allNodes")
                : t("imageLib.where.onlyOn", { node: where.node ?? "—" })}
            </span>
          </span>
        );
      },
    },
    {
      id: "size",
      header: t("volumes.size"),
      numeric: true,
      value: (v) => v.spec.size_bytes,
      cell: (v) => (v.spec.size_bytes > 0 ? formatBytes(v.spec.size_bytes) : "—"),
    },
    {
      id: "format",
      header: t("volumes.format"),
      priority: 3,
      value: (v) => v.spec.format,
      cell: (v) => v.spec.format,
    },
    {
      id: "state",
      header: t("common.state"),
      value: (v) => v.status.phase,
      cell: (v) => {
        const ready = v.status.phase === "ready";
        const task = (tasksByTarget.get(v.id) ?? []).find(
          (x) => x.status.state !== "succeeded" && x.status.state !== "failed",
        );
        return (
          <div className="flex flex-col gap-1">
            <ChipSlot labels={PHASES.map((p) => t(`volumes.phase.${p}`))}>
              <StatusChip tone={ready ? "success" : "info"} busy={!ready}>
                {t(`volumes.phase.${v.status.phase}`)}
              </StatusChip>
            </ChipSlot>
            {task && (
              <span className="text-xs text-muted-foreground">{describeProgress(task, t)}</span>
            )}
          </div>
        );
      },
    },
    {
      id: "vms",
      header: t("imageLib.madeVms"),
      priority: 2,
      className: "whitespace-normal",
      cell: (v) => {
        const made = vmsFromImage(v.name, vms.data ?? [], volumes.data ?? []);
        return made.length === 0
          ? "—"
          : made.map((name, i) => (
              <span key={name}>
                {i > 0 && ", "}
                <Link
                  to={`/vms/${encodeURIComponent(name)}`}
                  className="underline-offset-4 hover:underline"
                >
                  {name}
                </Link>
              </span>
            ));
      },
    },
  ];
  if (write || perms.anywhere("vm.create")) {
    columns.push({
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (v) => {
        const ready = v.status.phase === "ready";
        return (
          <RowActions
            name={v.name}
            primary={
              perms.anywhere("vm.create") && {
                id: "create-vm",
                label: t("imageLib.createVm"),
                reason: ready ? null : t("volumes.reason.notReady"),
                onSelect: () =>
                  navigate(`/vms/-new?purpose=image&image=${encodeURIComponent(v.name)}`),
              }
            }
            items={[
              write && {
                id: "unmark",
                label: t("imageLib.unmark"),
                reason: ready ? null : t("volumes.reason.notReady"),
                onSelect: (el) => opener.from(el, () => setUnmarking(v)),
              },
              write && {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                reason: ready ? null : t("volumes.reason.notReady"),
                onSelect: (el) => opener.from(el, () => setDeleting(v)),
              },
            ]}
          />
        );
      },
    });
  }

  return (
    <>
      {header(
        // 목록이 비었으면 올리기 단추는 빈 화면 가운데 하나만 둔다
        write && !volumes.isPending && !(volumes.isSuccess && images.length === 0) && (
          <Button id="images-add" onClick={add}>
            <Upload />
            {t("imageLib.upload")}
          </Button>
        ),
      )}
      <StoreBar store={store} unreachable={unreachable} />
      {adding !== null && (
        <Suspense fallback={null}>
          <ImageCard
            content="disk"
            image
            preferPool={store?.pool.name}
            open={adding}
            onOpenChange={(o) => {
              setAdding(o);
              if (!o) {
                setTimeout(() => document.querySelector<HTMLElement>("#images-add")?.focus());
              }
            }}
          />
        </Suspense>
      )}
      <DataTable
        id="disk-images"
        labelledBy="images-title"
        rows={images}
        columns={columns}
        rowId={(v) => v.id}
        rowName={(v) => v.name}
        query={volumes}
        state={state}
        search={(v) => `${v.name} ${v.spec.pool}`}
        pageSize="fit"
        empty={t("imageLib.empty")}
        emptyState={
          <EmptyState
            icon={HardDrive}
            title={t("imageLib.empty")}
            description={t("imageLib.emptyHint")}
            help="images.page"
            action={
              write && (
                <Button onClick={add}>
                  <Upload />
                  {t("imageLib.upload")}
                </Button>
              )
            }
          />
        }
      />
      <ConfirmDialog
        open={unmarking !== null}
        onOpenChange={(open) => !open && setUnmarking(null)}
        returnFocus={opener.ref}
        title={t("imageLib.unmarkTitle", { name: unmarking?.name })}
        description={t("imageLib.unmarkDescription")}
        confirmLabel={t("imageLib.unmark")}
        onConfirm={async () => {
          const v = unmarking!;
          await call(
            api.PUT("/volumes/{key}/role", {
              params: { path: { key: v.id } },
              body: { image: false },
            }),
          );
        }}
      />
      <ConfirmDialog
        open={deleting !== null}
        onOpenChange={(open) => !open && setDeleting(null)}
        returnFocus={opener.ref}
        title={t("imageLib.deleteTitle", { name: deleting?.name })}
        description={t("imageLib.deleteDescription")}
        confirmLabel={t("common.delete")}
        typeToConfirm={deleting?.name}
        onConfirm={async () => {
          const v = deleting!;
          const task = await call(
            api.DELETE("/volumes/{key}", { params: { path: { key: v.id } } }),
          );
          trackTask(task, t("tasks.op.volume-delete", { target: v.name }));
        }}
      />
      {/* 저장 위치를 알리는 데 쓰는 풀(로컬 풀이면 경고 색) — 표 밖 한 줄 */}
      {images.some((v) => {
        const pool = poolOf(v);
        return pool && storeRank(pool) === "local";
      }) && <p className="text-xs text-muted-foreground">{t("imageLib.localHint")}</p>}
    </>
  );
}

/**
 * 이미지 저장소 한 줄(계획 116): 지금 이미지 저장소(설정 또는 추천)와 그 종류의 뜻, 관리자는 풀을 바꾸고 폐쇄망을 켠다. 모든 노드가
 * `image-library`를 알 때만 바꿀 수 있다.
 */
function StoreBar({
  store,
  unreachable,
}: {
  store: ReturnType<typeof imageStore>;
  unreachable: boolean;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const queryClient = useQueryClient();
  const settings = useSettings();
  const pools = useList("storage-pool");
  const nodes = useList("node");
  const admin = perms.can("write", "settings");
  const able = clusterHas(nodes.data, IMAGE_LIBRARY);
  const offline = settings.data?.spec.images?.offline === true;
  const save = async (images: { pool?: string; offline?: boolean }) => {
    if (!settings.data) return;
    try {
      await patchSettings(queryClient, settings.data.revision, { images });
      toast.success(t("imageLib.store.saved"));
    } catch (err) {
      toast.error(settingsError(t, err));
    }
  };
  return (
    <div
      data-image-store
      className="flex flex-wrap items-center gap-x-4 gap-y-2 rounded-lg border bg-card px-3 py-2 text-sm"
    >
      <span className="flex min-w-0 flex-col">
        <span>
          <span className="text-muted-foreground">{t("imageLib.store.title")} </span>
          <span className="font-medium">{store?.pool.name ?? "—"}</span>
          {store && !store.configured && (
            <span className="text-muted-foreground"> · {t("imageLib.store.recommended")}</span>
          )}
        </span>
        {store && (
          <span className="text-xs text-muted-foreground">
            {t(`imageLib.store.rank.${storeRank(store.pool)}`)}
          </span>
        )}
      </span>
      {admin && able && settings.data && (
        <>
          <label className="flex items-center gap-2 text-xs">
            <span className="text-muted-foreground">{t("imageLib.store.change")}</span>
            <NativeSelect
              aria-label={t("imageLib.store.change")}
              value={settings.data.spec.images?.pool ?? ""}
              onChange={(e) => void save({ pool: e.target.value })}
            >
              <NativeSelectOption value="">{t("imageLib.store.auto")}</NativeSelectOption>
              {(pools.data ?? []).map((p) => (
                <NativeSelectOption key={p.id} value={p.name}>
                  {`${p.name} · ${t(`imageLib.store.short.${storeRank(p)}`)}`}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </label>
          <label className="flex items-center gap-2 text-xs">
            <Checkbox
              checked={offline}
              onCheckedChange={(on) => void save({ offline: on === true })}
            />
            {t("imageLib.store.offline")}
          </label>
        </>
      )}
      {unreachable && (
        <span className="text-xs text-muted-foreground" data-offline>
          {t(offline ? "imageLib.offlineNote" : "imageLib.unreachableNote")}
        </span>
      )}
    </div>
  );
}
