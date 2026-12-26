import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Download, Plus } from "lucide-react";
import { lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { EmptyState } from "@/components/EmptyState";
import { RowActions, useOpener } from "@/components/RowActions";
import { type Column, DataTable } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import type { DownloadValues } from "@/images/create/download";
import { activeDownloads, type Arch, ARCHES, type CatalogEntry } from "@/images/images";
import { useCreateParam } from "@/lib/createParam";
import { describeProgress } from "@/tasks/tasks";

// 만들기 조각(만들기 개편 CX-9 — 빠른 카드 둘과 받기 작성기)은 처음 열 때 받는다.
const CatalogCard = lazy(() => import("@/templates/create/load").then((m) => m.loadCatalogCard()));
const DownloadCard = lazy(() =>
  import("@/templates/create/load").then((m) => m.loadDownloadCard()),
);
const DownloadCreate = lazy(() =>
  import("@/templates/create/load").then((m) => m.loadDownloadCreate()),
);

/** 카탈로그 질의 키(아키텍처마다) */
export const CATALOG_KEY = ["image-catalog"] as const;

/** 주소 쿼리의 거름 키 */
const ARCH_KEY = ["arch"];
/** 이미지 칸은 이름 + id 두 줄이다 */
const FIT = { rowHeight: 52 };

/**
 * 이미지 화면의 카탈로그 탭(계획 116 — 옛 `/images` 이미지 라이브러리): 내장 카탈로그와 관리자 항목(아키텍처로 거름), 이미 받은 볼륨,
 * 받는 중 진행률. 항목을 풀에 받고 원하면 템플릿 VM까지 만든다(`POST /image-catalog/{id}/download` — 템플릿 없이 받으면 디스크
 * 이미지 탭의 이미지가 된다). 관리자는 항목을 더하고 지운다(이미 받은 볼륨·템플릿은 남는다). 머리(`header`)는 이미지 화면이 그린다.
 */
export function CatalogView({ header }: { header(actions: React.ReactNode): React.ReactNode }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const state = useTableState("images", ARCH_KEY);
  // 아키텍처 거름은 주소(`?arch=`)의 칩이고, 서버도 그 아키텍처만 준다
  const chosen = state.get("arch");
  const arch = (ARCHES as readonly string[]).includes(chosen) ? (chosen as Arch) : null;
  // 카탈로그 목록은 루트 `system.read`다(서버 `Root(SystemRead)`). 없으면 묻지 않고 한 줄로 알린다.
  const readable = perms.has("system.read");
  const catalog = useQuery({
    queryKey: [...CATALOG_KEY, arch],
    queryFn: () => call(api.GET("/image-catalog", { params: { query: arch ? { arch } : {} } })),
    enabled: readable,
  });
  const tasks = useList("task");
  const [downloading, setDownloading] = useState<CatalogEntry | null>(null);
  // "자세히…": 카드의 값을 들고 받기 작성기 서랍으로
  const [detailed, setDetailed] = useState<{ entry: CatalogEntry; values: DownloadValues } | null>(
    null,
  );
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<CatalogEntry | null>(null);
  const opener = useOpener();
  const write = perms.anywhere("storage.allocate");
  const admin = perms.can("write", "settings");
  const items = catalog.data?.items ?? [];
  // 만들기 판·첫 걸음의 `?create=1`은 항목 더하기 카드를 편다(관리자만)
  useCreateParam(() => setAdding(true), admin);
  // 받기가 끝나면 받은 볼륨(`volumes`)을 다시 읽는다.
  const finished = (tasks.data ?? []).filter(
    (task) => task.spec.op.kind === "volume-download" && task.status.state === "succeeded",
  ).length;
  useEffect(() => {
    void queryClient.invalidateQueries({ queryKey: CATALOG_KEY });
  }, [finished, queryClient]);

  if (!readable) {
    return (
      <div className="flex flex-col gap-4">
        {header(null)}
        <p className="text-sm text-muted-foreground">{t("images.needsRead")}</p>
      </div>
    );
  }

  const labelOf = (entry: CatalogEntry) => `${entry.title} (${entry.arch})`;
  const columns: Column<CatalogEntry>[] = [
    {
      id: "image",
      header: t("images.image"),
      value: (entry) => entry.title,
      cell: (entry) => (
        <span className="flex min-w-0 flex-col">
          <span className="truncate font-medium">{entry.title}</span>
          <span className="truncate font-mono text-xs text-muted-foreground">{entry.id}</span>
        </span>
      ),
    },
    { id: "arch", header: t("images.arch"), value: (e) => e.arch, cell: (e) => e.arch },
    {
      id: "firmware",
      header: t("vms.firmware"),
      priority: 2,
      cell: (entry) => entry.firmware.toUpperCase(),
    },
    {
      id: "checksum",
      header: t("images.checksum"),
      priority: 3,
      cell: (entry) => t(`images.checksums.${entry.checksum.kind}`),
    },
    {
      id: "source",
      header: t("images.source"),
      priority: 2,
      cell: (entry) => (
        <Badge variant={entry.source === "builtin" ? "outline" : "secondary"}>
          {t(`images.sources.${entry.source}`)}
        </Badge>
      ),
    },
    {
      id: "volumes",
      header: t("images.volumes"),
      className: "whitespace-normal",
      cell: (entry) => (
        <>
          {entry.volumes.length > 0 ? entry.volumes.join(", ") : "—"}
          {activeDownloads(entry, tasks.data ?? []).map((task) => (
            <span key={task.id} className="block text-xs text-muted-foreground">
              {describeProgress(task, t) ?? t("images.queued")}
            </span>
          ))}
        </>
      ),
    },
  ];
  if (write || admin) {
    columns.push({
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      cell: (entry) => (
        <RowActions
          name={labelOf(entry)}
          primary={
            entry.kind === "rootfs"
              ? {
                  // 루트 묶음은 볼륨이 아니라 컨테이너로 만든다(계획 175)
                  id: "container",
                  label: t("tasks.kind.container-create"),
                  reason: perms.anywhere("vm.container")
                    ? undefined
                    : t("vmBuilder.container.needsPrivilege"),
                  onSelect: () => void navigate("/vms/-new?kind=container"),
                }
              : write && {
                  id: "download",
                  label: t("images.download"),
                  onSelect: (el) => opener.from(el, () => setDownloading(entry)),
                }
          }
          items={[
            admin &&
              entry.source === "custom" && {
                id: "delete",
                label: t("common.delete"),
                destructive: true,
                onSelect: (el) => opener.from(el, () => setRemoving(entry)),
              },
          ]}
        />
      ),
    });
  }

  return (
    <div className="flex flex-col gap-4">
      {header(
        admin && !adding && (
          <Button onClick={() => setAdding(true)}>
            <Plus />
            {t("images.add")}
          </Button>
        ),
      )}
      {adding && (
        <Suspense fallback={null}>
          <CatalogCard open onOpenChange={(o) => setAdding(o)} />
        </Suspense>
      )}
      {downloading && (
        <Suspense fallback={null}>
          <DownloadCard
            key={`${downloading.id}/${downloading.arch}`}
            entry={downloading}
            onClose={() => {
              setDownloading(null);
              opener.back();
            }}
            onMore={(values) => {
              setDetailed({ entry: downloading, values });
              setDownloading(null);
            }}
          />
        </Suspense>
      )}
      <DataTable
        id="images"
        labelledBy="images-title"
        rows={items}
        columns={columns}
        rowId={(entry) => `${entry.id}/${entry.arch}`}
        rowName={labelOf}
        query={catalog}
        state={state}
        search={(entry) => `${entry.title} ${entry.id} ${entry.os}`}
        chips
        filters={[
          {
            id: "arch",
            label: t("images.arch"),
            options: ARCHES.map((a) => ({ value: a, label: a })),
            test: (entry, value) => entry.arch === value,
          },
        ]}
        pageSize="fit"
        fit={FIT}
        empty={t("images.empty")}
        emptyState={
          arch === null ? (
            <EmptyState
              icon={Download}
              title={t("images.empty")}
              description={t("help.images.empty")}
              help="images.page"
            />
          ) : undefined
        }
      />
      {detailed && (
        <Suspense fallback={null}>
          <DownloadCreate
            entry={detailed.entry}
            start={detailed.values}
            onClose={() => {
              setDetailed(null);
              opener.back();
            }}
          />
        </Suspense>
      )}
      <ConfirmDialog
        open={removing !== null}
        onOpenChange={(open) => !open && setRemoving(null)}
        returnFocus={opener.ref}
        title={t("images.removeTitle", { name: removing?.title, arch: removing?.arch })}
        description={t("images.removeDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const entry = removing!;
          await call(
            api.DELETE("/image-catalog/{id}", {
              params: { path: { id: entry.id }, query: { arch: entry.arch } },
            }),
          );
          await queryClient.invalidateQueries({ queryKey: CATALOG_KEY });
        }}
      />
    </div>
  );
}
