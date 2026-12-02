import { useQueryClient } from "@tanstack/react-query";
import { Copy, Monitor, Plus } from "lucide-react";
import { lazy, Suspense, useCallback, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { useTaskIndex } from "@/api/taskIndex";
import { usePrincipal } from "@/auth/AuthProvider";
import type { Vm } from "@/api/types";
import { objectTarget, type Privilege } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { type Column, DataTable, type Filter, useIsPhone } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { PageHeader } from "@/components/PageHeader";
import { ViewToggle } from "@/layout/PageTabs";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cpuPending } from "@/cpu/cpu";
import { FirstSteps } from "@/dashboard/FirstSteps";
import { useVmUsageSupport, type VmUsage } from "@/dashboard/usage";
import { folderPath, folderTree, membersOf } from "@/folders/folders";
import { MoveButton } from "@/folders/MoveButton";
import { formatBytes, formatMib } from "@/lib/format";
import { useRefs } from "@/lib/recent";
import { isTemplate } from "@/templates/templates";
import { type BulkAction, BULK_ACTIONS, BULK_PRIVILEGE, bulkReason, snapshotVms } from "@/vms/bulk";
import { haEnabled } from "@/vms/ha";
import { type GuestInfoResponse, guestAddresses, guestKey } from "@/vms/guest";
import { USAGE_SORT, useListUsage, useUsageRank } from "@/vms/listUsage";
import { UsageCell } from "@/vms/UsageCell";
import { VmBulkDialog } from "@/vms/VmBulkDialog";
import { VmMenu } from "@/vms/VmMenu";
import { VmPeek } from "@/vms/VmPeek";
import { VmPhaseBadge } from "@/vms/VmPhaseBadge";
import { VmPowerButton } from "@/vms/VmPowerButton";

/** 폴더로 옮기기 확인(미리 보기 — 계획 83)은 열 때 받는다(첫 화면 묶음 밖). 그 문구(`inventory.move.*`)도 함께. */
const MoveDialog = lazy(async () => {
  const [m, strings] = await Promise.all([
    import("@/folders/MoveDialog"),
    import("@/inventory/strings"),
  ]);
  await strings.loadInventoryStrings();
  return { default: m.MoveDialog };
});

export function vcpus(vm: Vm): number {
  return (vm.spec.cpu.sockets ?? 1) * vm.spec.cpu.cores;
}

const PHASES = ["running", "stopped", "failed", "starting", "stopping", "migrating"] as const;
/** 한 쪽에 보일 VM 수(계획 77-6 — 131행을 한 쪽 5600px로 그리던 것) */
const PAGE_SIZE = 50;
/** 주소 쿼리의 거름 키 */
const KEYS = ["phase", "node", "template", "folder", "cpu", "pin"];

export function VmListPage() {
  const { t } = useTranslation();
  const perms = usePermissions();
  const vms = useList("vm");
  const nodes = useList("node");
  const snapshots = useList("snapshot");
  const folders = useList("folder");
  const tree = useMemo(() => folderTree(folders.data, "vm"), [folders.data]);
  const taskIndex = useTaskIndex();
  const state = useTableState("vms", KEYS);
  // 고른 VM은 id로만 둔다. 대화상자가 실시간 목록에서 지금 값을 찾는다.
  const [bulk, setBulk] = useState<{ action: BulkAction; ids: string[]; clear(): void } | null>(
    null,
  );
  const [moving, setMoving] = useState<{ vms: Vm[]; clear(): void } | null>(null);
  // VM마다 권한이 다르다(계획 62 폴더·객체 grant). 어딘가에 그 권한이 있으면 단추를 두고 VM마다 센다.
  const allowed = (vm: Vm, privilege: Privilege) => perms.has(privilege, objectTarget("vm", vm));
  const create = perms.anywhere("vm.create");
  const phone = useIsPhone();
  const { pins } = useRefs(usePrincipal().user);
  const pinned = useMemo(
    () => new Set(pins.filter((p) => p.kind === "vm").map((p) => p.id)),
    [pins],
  );
  const volumes = useList("volume");
  const volumeSize = useMemo(
    () => new Map((volumes.data ?? []).map((v) => [v.name, v.spec.size_bytes])),
    [volumes.data],
  );
  // 디스크 할당 = 디스크 볼륨 크기의 합(서버 `VmAlloc.disk_bytes`와 같다). 볼륨을 읽을 수 없으면 모른다.
  const diskBytes = (vm: Vm): number | null =>
    volumes.data
      ? (vm.spec.disks ?? []).reduce((sum, d) => sum + (volumeSize.get(d.volume) ?? 0), 0)
      : null;

  // 사용(실시간): 접속한 노드가 VM 사용 목록을 알면 지금 쪽의 도는 VM만 묻는다(계획 80-6).
  const live = useVmUsageSupport(perms.has("cluster.read")) === "yes";
  // 쪽의 VM id만 받아 두고, 그중 지금 도는 VM은 그릴 때 실시간 목록으로 고른다 — 쪽에서 VM을 켜면 다음 폴링부터 그 VM도
  // 묻는다(쪽의 id가 같으면 표가 `onPageRows`를 다시 부르지 않는다, 리뷰 C3).
  const [pageIds, setPageIds] = useState<string[]>([]);
  const onPageRows = useCallback((rows: readonly Vm[]) => setPageIds(rows.map((vm) => vm.id)), []);
  const pageVms = useMemo(() => {
    const running = new Set(
      (vms.data ?? []).filter((vm) => vm.status.phase === "running").map((vm) => vm.id),
    );
    return pageIds.filter((id) => running.has(id));
  }, [pageIds, vms.data]);
  const usage = useListUsage(pageVms, live);
  const usageOf = (vm: Vm): VmUsage | undefined => usage.data?.get(vm.id);
  const rankSort = state.sort ? USAGE_SORT[state.sort.id] : undefined;
  const rank = useUsageRank(rankSort, live);
  const rankOf = (vm: Vm) => rank.data?.get(vm.id) ?? 0;

  // 게스트 에이전트가 알린 주소는 이미 읽은 것만(VM 상세·팔레트가 읽어 둔 캐시) — 행마다 묻지 않는다. 지금 노드·상태의
  // 키 하나만 읽는다(꺼지거나 옮겨진 뒤 남은 옛 키의 주소를 보이지 않게). 캐시를 구독하지 않으므로 상세에서 막 읽은 주소는
  // 목록이 다시 그려질 때(실시간 목록이 바뀔 때) 보인다 — 일부러 그렇다.
  const queryClient = useQueryClient();
  const guestIps = (vm: Vm): string[] => {
    if (vm.status.phase !== "running") {
      return [];
    }
    const info = queryClient.getQueryData<GuestInfoResponse>(guestKey(vm))?.info;
    return info ? guestAddresses(info) : [];
  };
  const addresses = (vm: Vm): string[] => {
    const statics = (vm.spec.cloud_init?.networks ?? []).flatMap((net) =>
      [net.ipv4, net.ipv6].flatMap((c) => (c?.mode === "static" ? [c.address] : [])),
    );
    return [...new Set([...statics, ...guestIps(vm)].map((a) => a.split("/")[0] ?? a))];
  };

  const anyAddress = (vms.data ?? []).some((vm) => addresses(vm).length > 0);

  const nodeName = useMemo(() => {
    const names = new Map(nodes.data?.map((n) => [n.id, n.name]));
    return (id: string | null | undefined) => (id ? (names.get(id) ?? id.slice(-8)) : "—");
  }, [nodes.data]);

  const columns: Column<Vm>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (vm) => vm.name,
      cell: (vm) => (
        <>
          <Link
            to={`/vms/${encodeURIComponent(vm.name)}`}
            className="font-medium underline-offset-4 hover:underline"
          >
            {vm.name}
          </Link>
          {haEnabled(vm.spec) && (
            <Badge variant="outline" className="ml-2">
              {t("vms.ha")}
            </Badge>
          )}
          {isTemplate(vm) && (
            <Badge variant="secondary" className="ml-2">
              {t("vms.template")}
            </Badge>
          )}
          {cpuPending(vm) && (
            <Badge variant="outline" className="ml-2" title={cpuPending(vm)?.detail}>
              {t("cpu.pending.badge")}
            </Badge>
          )}
        </>
      ),
    },
    {
      id: "phase",
      header: t("common.state"),
      value: (vm) => vm.status.phase,
      cell: (vm) => <VmPhaseBadge vm={vm} />,
    },
    // 계획 62: 폴더가 하나라도 보이면 폴더 열을 둔다. 이름 뒤에 둔다(휴대폰 카드 제목은 첫 열이다).
    ...(tree.folders.length > 0
      ? [
          {
            id: "folder",
            header: t("folders.folder"),
            value: (vm: Vm) => folderPath(tree, vm.spec.folder),
            cell: (vm: Vm) => folderPath(tree, vm.spec.folder),
            priority: 2 as const,
          },
        ]
      : []),
    {
      id: "node",
      header: t("common.node"),
      value: (vm) => nodeName(vm.spec.node ?? vm.status.node),
      cell: (vm) => nodeName(vm.spec.node ?? vm.status.node),
    },
    // 운영자가 먼저 찾는 주소(진단 §2.2): cloud-init 고정 주소와 이미 읽은 게스트 정보(새로 묻지 않는다)
    {
      id: "ip",
      header: t("vms.addresses"),
      value: (vm) => addresses(vm)[0] ?? "",
      cell: (vm) => {
        const list = addresses(vm);
        return list.length > 0 ? (
          <span className="font-mono text-xs" title={list.join(", ")}>
            {list[0]}
            {list.length > 1 && ` +${list.length - 1}`}
          </span>
        ) : (
          <span className="text-muted-foreground">—</span>
        );
      },
      // 주소를 아는 VM이 하나도 없으면(게스트 에이전트·고정 주소 없음) 빈 열을 접는다 — 줄을 펼치면 보인다(계획 85-2).
      priority: anyAddress ? 2 : 4,
    },
    {
      id: "cpu",
      header: t("vms.vcpus"),
      value: vcpus,
      cell: vcpus,
      priority: 2,
      group: "alloc",
      numeric: true,
    },
    {
      id: "memory",
      header: t("vms.memory"),
      value: (vm) => vm.spec.memory_mib,
      cell: (vm) => formatMib(vm.spec.memory_mib),
      priority: 2,
      group: "alloc",
      numeric: true,
    },
    {
      id: "disk",
      header: t("vms.disk"),
      value: (vm) => diskBytes(vm) ?? -1,
      cell: (vm) => {
        const bytes = diskBytes(vm);
        return bytes === null ? "—" : formatBytes(bytes);
      },
      priority: 3,
      group: "alloc",
      numeric: true,
    },
    ...(live
      ? (["cpu", "mem", "io", "net"] as const).map((resource): Column<Vm> => ({
          id: `use_${resource}`,
          header: t(`vms.use.${resource}`),
          value: rankOf,
          cell: (vm) => <UsageCell vm={vm} usage={usageOf(vm)} resource={resource} />,
          // 디스크 I/O·네트워크는 1536px부터 열로(그 아래에서는 줄을 펼치면 보인다 — 1440에서 표 안 가로 스크롤이 없게, 계획 85-2)
          priority: resource === "io" || resource === "net" ? 3.5 : 2,
          group: "use",
        }))
      : []),
    {
      id: "menu",
      header: t("vms.actions"),
      actions: true,
      // 휴대폰 카드(당직 보기)에는 전원 단추 하나를 앞에 둔다(설계 §5.9).
      cell: (vm) =>
        phone ? (
          <div className="flex items-center gap-1">
            <VmPowerButton vm={vm} />
            <VmMenu vm={vm} />
          </div>
        ) : (
          <span className="inline-flex items-center justify-end gap-1">
            <ConsoleLink vm={vm} allowed={allowed(vm, "vm.console")} />
            <VmMenu vm={vm} />
          </span>
        ),
    },
  ];

  const filters: Filter<Vm>[] = [
    {
      id: "phase",
      label: t("common.state"),
      options: PHASES.map((p) => ({ value: p, label: t(`vms.phase.${p}`) })),
      test: (vm, value) => vm.status.phase === value,
    },
    {
      id: "node",
      label: t("common.node"),
      options: (nodes.data ?? []).map((n) => ({ value: n.id, label: n.name })),
      test: (vm, value) => (vm.spec.node ?? vm.status.node) === value,
    },
    {
      id: "folder",
      label: t("folders.folder"),
      options: tree.folders.map((f) => ({ value: f.id, label: folderPath(tree, f.id) })),
      // 하위 폴더의 VM도 보인다.
      test: (vm, value) => membersOf(tree, [vm], value, true).length > 0,
    },
    // 보류 `cpu`(다음 전원 껐다 켜기에 CPU가 바뀜, 계획 63). 설정의 숨김 목록 저장 뒤 이 거름으로 온다.
    {
      id: "cpu",
      label: t("cpu.pending.filter"),
      options: [{ value: "pending", label: t("cpu.pending.badge") }],
      test: (vm, value) => value !== "pending" || cpuPending(vm) !== undefined,
    },
    {
      id: "pin",
      label: t("vms.view.pinned"),
      options: [],
      test: (vm, value) => value !== "1" || pinned.has(vm.id),
    },
    {
      id: "template",
      label: t("vms.templatesOnly"),
      options: [],
      test: (vm, value) => value !== "1" || isTemplate(vm),
    },
  ];
  const views = [
    { name: t("vms.view.running"), query: "phase=running" },
    { name: t("vms.view.stopped"), query: "phase=stopped" },
    { name: t("vms.view.failed"), query: "phase=failed" },
    { name: t("vms.view.pinned"), query: "pin=1" },
    { name: t("cpu.pending.view"), query: "cpu=pending" },
  ];

  const withSnapshots = useMemo(() => snapshotVms(snapshots.data), [snapshots.data]);
  const ctx = { tasks: taskIndex, nodes: nodes.data ?? [], snapshotVms: withSnapshots, allowed };
  // 노드를 읽을 수 없으면(폴더 사용자) 옮길 노드를 고를 수 없다.
  const actions = BULK_ACTIONS.filter(
    (a) => perms.anywhere(BULK_PRIVILEGE[a]) && (a !== "migrate" || perms.reads("node")),
  );
  const mover = perms.anywhere("inventory.move") && tree.folders.length > 0;
  const bulkBar = (chosen: Vm[], clear: () => void) => [
    ...actions.map((action) => {
      // 옮기기는 대상 노드를 대화상자에서 고르므로 노드와 상관없는 까닭만 센다.
      const able = chosen.filter((vm) => {
        const reason = bulkReason(vm, action, ctx);
        return reason === null || reason === "vms.bulk.reason.noTarget";
      }).length;
      const label = t(`vms.bulk.action.${action}`);
      return (
        <Button
          key={action}
          size="sm"
          variant={action === "delete" ? "destructive" : "outline"}
          disabled={able === 0}
          aria-label={t("vms.bulk.button", {
            action: label,
            able,
            blocked: chosen.length - able,
          })}
          onClick={() => setBulk({ action, ids: chosen.map((vm) => vm.id), clear })}
        >
          {label}
          <span aria-hidden className="text-xs tabular-nums opacity-70">
            {able}/{chosen.length}
          </span>
        </Button>
      );
    }),
    ...(mover
      ? [
          <MoveButton
            key="move"
            items={chosen}
            allowed={(vm) => allowed(vm, "inventory.move")}
            onClick={() => setMoving({ vms: chosen, clear })}
          />,
        ]
      : []),
  ];

  return (
    <div className="flex flex-col gap-4">
      <PageHeader
        id="vms-title"
        nav="/vms"
        help="vms"
        intro={t("help.vms.intro")}
        description={live ? t("vms.liveNote") : undefined}
        actions={
          <>
            <ViewToggle />
            {create && (
              // 머리줄의 "만들기 ▾"(모든 것)와 겹치지 않게 이 화면 단추는 무엇을 만드는지 말한다(계획 77-6).
              <Button asChild>
                <Link to="/vms/-new">
                  <Plus />
                  {t("vms.createVm")}
                </Link>
              </Button>
            )}
          </>
        }
      />
      <FirstSteps />
      <DataTable
        id="vms"
        rows={vms.data ?? []}
        columns={columns}
        rowId={(vm) => vm.id}
        rowName={(vm) => vm.name}
        query={vms}
        empty={t("vms.empty")}
        emptyState={
          <EmptyState
            icon={Monitor}
            title={t("vms.empty")}
            description={t("help.vms.empty")}
            help="vms.page"
            action={
              create && (
                <div className="flex flex-wrap justify-center gap-2">
                  <Button asChild>
                    <Link to="/vms/-new">
                      <Plus />
                      {t("vms.createFirst")}
                    </Link>
                  </Button>
                  <Button asChild variant="outline">
                    <Link to="/templates">
                      <Copy />
                      {t("vms.fromTemplate")}
                    </Link>
                  </Button>
                </div>
              )
            }
          />
        }
        labelledBy="vms-title"
        state={state}
        search={(vm) => vm.name}
        searchLabel={t("vms.search")}
        filters={filters}
        views={views}
        bulk={actions.length > 0 || mover ? bulkBar : undefined}
        rowHref={(vm) => `/vms/${encodeURIComponent(vm.name)}`}
        peek={(vm) => <VmPeek vm={vm} nodeName={nodeName} />}
        keys
        pageSize={PAGE_SIZE}
        groups={[
          { id: "alloc", label: t("vms.group.alloc"), tone: "alloc" },
          ...(live ? [{ id: "use", label: t("vms.group.use"), tone: "use" as const }] : []),
        ]}
        viewTabs
        chips
        densityToggle
        onPageRows={onPageRows}
        sortVersion={rank.data}
        phoneCard={(vm) => (
          <VmCard
            vm={vm}
            node={nodeName(vm.spec.node ?? vm.status.node)}
            address={addresses(vm)[0]}
            disk={diskBytes(vm)}
            usage={live ? usageOf(vm) : undefined}
            live={live}
          />
        )}
      />
      {moving && (
        <Suspense fallback={null}>
          <MoveDialog
            items={moving.vms.map((vm) => ({
              kind: "vm",
              key: vm.name,
              id: vm.id,
              name: vm.name,
              folder: vm.spec.folder ?? null,
            }))}
            onClose={() => setMoving(null)}
            onDone={moving.clear}
          />
        </Suspense>
      )}
      {bulk && (
        <VmBulkDialog
          action={bulk.action}
          ids={bulk.ids}
          onClose={() => setBulk(null)}
          onStarted={bulk.clear}
        />
      )}
    </div>
  );
}

/**
 * 행의 주 동작(계획 85-2 틀 T1 규칙 3): 돌고 있는 VM은 "콘솔" — 운영자가 가장 자주 여는 것. 멈춘 VM에는 자리만 남긴다(동작 열
 * 폭이 VM을 켜고 끌 때 흔들리지 않게).
 */
function ConsoleLink({ vm, allowed }: { vm: Vm; allowed: boolean }) {
  const { t } = useTranslation();
  if (!allowed) {
    return null;
  }
  const live = vm.status.phase === "running" || vm.status.phase === "migrating";
  return (
    <Button
      variant="outline"
      size="sm"
      asChild
      className={live ? undefined : "invisible"}
      aria-hidden={live ? undefined : true}
    >
      <Link
        to={`/vms/${encodeURIComponent(vm.name)}/console`}
        tabIndex={live ? undefined : -1}
        aria-label={t("rowActions.named", { action: t("vms.action.console"), name: vm.name })}
      >
        {t("vms.action.console")}
      </Link>
    </Button>
  );
}

/** 휴대폰 카드 몸통(설계 §4): 상태·노드·주소 한 줄, 할당 한 줄, CPU·메모리 미니 차트 */
function VmCard({
  vm,
  node,
  address,
  disk,
  usage,
  live,
}: {
  vm: Vm;
  node: string;
  address?: string;
  disk: number | null;
  usage?: VmUsage;
  live: boolean;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2 text-sm">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
        <VmPhaseBadge vm={vm} />
        <span>{node}</span>
        {address && <span className="font-mono">{address}</span>}
      </div>
      <p className="text-xs text-muted-foreground tabular-nums">
        {t("vms.allocLine", {
          vcpus: vcpus(vm),
          memory: formatMib(vm.spec.memory_mib),
          disk: disk === null ? "—" : formatBytes(disk),
        })}
      </p>
      {live && vm.status.phase === "running" && (
        <div className="grid grid-cols-2 gap-3">
          {(["cpu", "mem", "net"] as const).map((resource) => (
            <UsageCell key={resource} vm={vm} usage={usage} resource={resource} stacked />
          ))}
        </div>
      )}
    </div>
  );
}
