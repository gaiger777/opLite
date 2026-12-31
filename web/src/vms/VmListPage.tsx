import { Copy, Monitor, Plus } from "lucide-react";
import { lazy, type ReactNode, Suspense, useCallback, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { useTaskIndex } from "@/api/taskIndex";
import { usePrincipal } from "@/auth/AuthProvider";
import type { Vm } from "@/api/types";
import { objectTarget, type Privilege } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import {
  type Column,
  DataTable,
  type Filter,
  type Priority,
  useIsPhone,
} from "@/components/data-table/DataTable";
import { type Sort, useTableState } from "@/components/data-table/state";
import { EmptyState } from "@/components/EmptyState";
import { Stamp } from "@/components/Stamp";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { PageHeader } from "@/components/PageHeader";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cpuPending } from "@/cpu/cpu";
import { useVmUsageSupport, type VmUsage } from "@/dashboard/usage";
import { LockChip } from "@/encryption/LockChip";
import { folderLabel, folderPath, folderTree, membersOf } from "@/folders/folders";
import { vmGpuText, vmHasGpu } from "@/gpu/use/gate";
import { MoveButton } from "@/folders/MoveButton";
import { formatBytes, formatMib, formatStamp } from "@/lib/format";
import { readUserPref, writeUserPref } from "@/lib/prefs";
import { useRefs } from "@/lib/recent";
import { pairText, type VmDisks, vmDisks } from "@/physical/disks";
import { isTemplate } from "@/templates/templates";
import { strongContainer } from "@/vms/container";
import {
  createdOf,
  disksOf,
  ipFacts,
  type IpFacts,
  networksOf,
  osOf,
  startedOf,
  tagsOf,
  useGuestInfos,
} from "@/vms/facts";
import { FtRole } from "@/vms/ft/FtRole";
import { agentChannel, type GuestInfoResponse } from "@/vms/guest";
import {
  type BulkAction,
  BULK_ACTIONS,
  BULK_PRIVILEGE,
  bulkPossible,
  HA_ACTIONS,
  snapshotVms,
} from "@/vms/bulk";
import { techLabel } from "@/vms/confidential";
import { ftCopyCells } from "@/vms/ft/copyRow";
import { ftCopyNode, holdsFt } from "@/vms/ft/model";
import { HaCell } from "@/vms/HaCell";
import { haBlock, haCaution, haProtection, haToggleReady } from "@/vms/haList";
import { USAGE_SORT, useListUsage, useUsageRank } from "@/vms/listUsage";
import { IpText } from "@/vms/IpText";
import { UsageCell } from "@/vms/UsageCell";
import { VmBulkDialog } from "@/vms/VmBulkDialog";
import { VmMenu } from "@/vms/VmMenu";
import { VmPeek } from "@/vms/VmPeek";
import { vcpus } from "@/vms/vcpus";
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

const PHASES = ["running", "stopped", "failed", "starting", "stopping", "migrating"] as const;
/** HA 칸 정렬: 꺼짐 < 보호 준비 중 < 보호 중 */
const HA_ORDER = { off: 0, pending: 1, protected: 2 } as const;
/** 한 쪽에 보일 VM 수(계획 77-6 — 131행을 한 쪽 5600px로 그리던 것) */
const PAGE_SIZE = 50;
/** 주소 쿼리의 거름 키 */
const KEYS = ["phase", "node", "network", "template", "folder", "cpu", "pin"];
/** 정렬을 고르지 않았을 때: 새로 만든 VM부터 */
const DEFAULT_SORT: Sort = { id: "created", desc: true };
/** "실시간 사용량" 스위치(사용자별) */
const USAGE_PREF = "vms.liveUsage";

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
  const { user } = usePrincipal();
  const { pins } = useRefs(user);
  const pinned = useMemo(
    () => new Set(pins.filter((p) => p.kind === "vm").map((p) => p.id)),
    [pins],
  );
  const volumes = useList("volume");
  // HA 칸(계획 135): 로컬 풀의 ISO(켤 수 없음)·복제 없는 로컬 디스크(알림)
  const pools = useList("storage-pool");
  const volumeSize = useMemo(
    () => new Map((volumes.data ?? []).map((v) => [v.name, v.spec.size_bytes])),
    [volumes.data],
  );

  // 사용(실시간): 접속한 노드가 VM 사용 목록을 알면 지금 쪽의 도는 VM만 묻는다(계획 80-6). 사용 열은 도구 줄의 "실시간
  // 사용량" 스위치로 켠다(VM 목록 2차 — 기본 꺼짐, 사용자별로 기억). 홈의 "모두 보기"처럼 사용 열로 정렬해 열면 켜진다.
  const live = useVmUsageSupport(perms.has("cluster.read")) === "yes";
  const [usagePref, setUsagePref] = useState(() => readUserPref(user, USAGE_PREF) === "1");
  const usageSorted = state.sort !== null && USAGE_SORT[state.sort.id] !== undefined;
  const usageOn = live && (usagePref || usageSorted);
  const setUsageOn = (on: boolean) => {
    setUsagePref(on);
    writeUserPref(user, USAGE_PREF, on ? "1" : "0");
    // 끄면 사용 열의 정렬도 지운다(없는 열로 정렬된 채 남지 않게 — 만든 시각 차례로 돌아간다)
    if (!on && usageSorted) state.setSort(null);
  };
  // 쪽의 VM id만 받아 두고, 그중 지금 도는 VM은 그릴 때 실시간 목록으로 고른다 — 쪽에서 VM을 켜면 다음 폴링부터 그 VM도
  // 묻는다(쪽의 id가 같으면 표가 `onPageRows`를 다시 부르지 않는다, 리뷰 C3).
  const [pageIds, setPageIds] = useState<string[]>([]);
  const onPageRows = useCallback((rows: readonly Vm[]) => setPageIds(rows.map((vm) => vm.id)), []);
  const pageRows = useMemo(() => {
    const byId = new Map((vms.data ?? []).map((vm) => [vm.id, vm]));
    return pageIds.flatMap((id) => byId.get(id) ?? []);
  }, [pageIds, vms.data]);
  const pageVms = useMemo(
    () => pageRows.filter((vm) => vm.status.phase === "running").map((vm) => vm.id),
    [pageRows],
  );
  const usage = useListUsage(pageVms, usageOn);
  const usageOf = (vm: Vm): VmUsage | undefined => usage.data?.get(vm.id);
  const rankSort = state.sort ? USAGE_SORT[state.sort.id] : undefined;
  const rank = useUsageRank(rankSort, usageOn);
  const rankOf = (vm: Vm) => rank.data?.get(vm.id) ?? 0;

  // 주소·OS: 지금 쪽의 도는(에이전트 채널이 있는) VM의 게스트 정보를 노드 캐시에서 읽는다. 그 밖은 이미 읽어 둔 것.
  const guestOf = useGuestInfos(pageRows);
  const ipOf = (vm: Vm) => ipFacts(vm, guestOf(vm));
  // OS 열은 에이전트 채널이 있거나 OS 기록(`status.guest_os`)이 있는 VM이 하나라도 있을 때만(답이 올 때 열이 생겨 표가
  // 움직이지 않게)
  const anyAgent = (vms.data ?? []).some((vm) => agentChannel(vm) || !!vm.status.guest_os);
  const anyTags = (vms.data ?? []).some((vm) => tagsOf(vm).length > 0);
  // GPU 열(계획 94-8b)은 GPU를 청했거나 받은 VM이 하나라도 있을 때만 — 없는 클러스터는 계획 94 전과 같은 표
  const anyFt = (vms.data ?? []).some(holdsFt);
  const anyGpu = (vms.data ?? []).some(vmHasGpu);
  // 열의 폭 단계: 사용 열을 켜면 정적인 열이 일찍 접혀 사용 열에 자리를 내준다(1440에서 표 안 가로 스크롤 없이)
  const pri = (off: Priority, on: Priority): Priority => (usageOn ? on : off);

  // 목록의 HA 켜기·끄기(계획 135)는 모든 노드가 `ha-live-enable`을 알 때만
  const haReady = haToggleReady(nodes.data, perms.reads("node"));

  const nodeName = useMemo(() => {
    const names = new Map(nodes.data?.map((n) => [n.id, n.name]));
    return (id: string | null | undefined) => (id ? (names.get(id) ?? id.slice(-8)) : "—");
  }, [nodes.data]);
  // 디스크 크기 = 디스크 볼륨 크기의 합(서버 `VmAlloc.disk_bytes`와 같다). 볼륨을 읽을 수 없으면 모른다.
  const sizes = volumes.data ? volumeSize : null;

  const columns: Column<Vm>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (vm) => vm.name,
      cell: (vm) => (
        <>
          <Link
            to={`/vms/${encodeURIComponent(vm.name)}`}
            title={vm.name}
            className="inline-block max-w-44 truncate align-bottom font-medium underline-offset-4 hover:underline"
          >
            {vm.name}
          </Link>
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
          <LockChip item={vm} className="ml-2" />
          {vm.spec.hardened && (
            <Badge variant="outline" className="ml-2" title={t("vms.hardenedTitle")}>
              {t("vms.hardened")}
            </Badge>
          )}
          {vm.spec.appliance && (
            <Badge variant="outline" className="ml-2" title={t("vms.lbProxyTitle")}>
              {t("vms.lbProxy")}
            </Badge>
          )}
          {vm.spec.container && (
            <Badge
              variant="outline"
              className="ml-2"
              title={t(strongContainer(vm) ? "vms.containerStrongTitle" : "vms.containerTitle")}
            >
              {t(strongContainer(vm) ? "vms.containerStrong" : "vms.container")}
            </Badge>
          )}
          {vm.spec.confidential && (
            <Badge variant="outline" className="ml-2" title={t("vms.confidentialTitle")}>
              {t("vms.confidential", { tech: techLabel(vm.spec.confidential) })}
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
    {
      id: "node",
      header: t("common.node"),
      value: (vm) => nodeName(vm.spec.node ?? vm.status.node),
      cell: (vm) => nodeName(vm.spec.node ?? vm.status.node),
      priority: pri(2, 3),
    },
    // 무중단 이중화(계획 177): 이중화한 VM이 하나라도 있을 때만. Primary는 VM 줄, Secondary는 그 아래 딸린 줄이다.
    ...(anyFt
      ? [
          {
            id: "ft",
            header: t("vms.ftList.header"),
            value: (vm: Vm) => (holdsFt(vm) ? (vm.status.ft?.state.kind ?? "none") : ""),
            cell: (vm: Vm) => <FtRole vm={vm} role="primary" />,
            priority: pri(2, 3),
          } satisfies Column<Vm>,
        ]
      : []),
    // 운영자가 먼저 찾는 주소(진단 §2.2): 늘 열이다. 모르면 "—" 대신 까닭(올리면 주소를 보이게 하는 길).
    {
      id: "ip",
      header: t("vms.ip.header"),
      value: (vm) => ipOf(vm).addresses[0] ?? "",
      cell: (vm) => <IpText facts={ipOf(vm)} />,
    },
    {
      id: "network",
      header: t("vms.network"),
      value: (vm) => networksOf(vm).join(","),
      cell: (vm) => <ListText items={networksOf(vm)} />,
      priority: pri(3.5, 4),
    },
    {
      id: "cpu",
      header: t("vms.vcpus"),
      value: vcpus,
      cell: vcpus,
      priority: pri(3, 3.5),
      group: "alloc",
      numeric: true,
    },
    {
      id: "memory",
      header: t("vms.memory"),
      value: (vm) => vm.spec.memory_mib,
      cell: (vm) => formatMib(vm.spec.memory_mib),
      priority: pri(3, 3.5),
      group: "alloc",
      numeric: true,
    },
    {
      id: "disk",
      header: t("vms.disks"),
      value: (vm) => disksOf(vm, sizes).bytes ?? -1,
      cell: (vm) => (
        <DisksText
          disks={disksOf(vm, sizes)}
          use={vmDisks(
            (vm.spec.disks ?? []).map((d) => d.volume),
            volumes.data,
            pools.data,
          )}
        />
      ),
      priority: pri(3.5, 4),
      group: "alloc",
      numeric: true,
    },
    ...(anyGpu
      ? [
          {
            id: "gpu",
            header: t("vms.gpu"),
            value: vmGpuText,
            cell: (vm: Vm) => vmGpuText(vm) || <span className="text-muted-foreground">—</span>,
            priority: pri(3.5, 4),
            group: "alloc",
          } satisfies Column<Vm>,
        ]
      : []),
    ...(anyAgent
      ? [
          {
            id: "os",
            header: t("vms.os"),
            value: (vm: Vm) => osOf(vm, guestOf(vm)) ?? "",
            cell: (vm: Vm) => {
              const os = osOf(vm, guestOf(vm));
              return os ? (
                <span className="block max-w-40 truncate" title={os}>
                  {os}
                </span>
              ) : (
                <span className="text-muted-foreground" title={t("vms.osUnknown")}>
                  —
                </span>
              );
            },
            priority: pri(5, 4),
          } satisfies Column<Vm>,
        ]
      : []),
    // 계획 62: 폴더가 하나라도 보이면 폴더 열을 둔다.
    ...(tree.folders.length > 0
      ? [
          {
            id: "folder",
            header: t("folders.folder"),
            value: (vm: Vm) => folderLabel(t, tree, vm.spec.folder),
            cell: (vm: Vm) => folderLabel(t, tree, vm.spec.folder),
            priority: pri(3.5, 4),
          } satisfies Column<Vm>,
        ]
      : []),
    ...(anyTags
      ? [
          {
            id: "tags",
            header: t("vms.tags"),
            value: (vm: Vm) => tagsOf(vm).join(","),
            cell: (vm: Vm) => <ListText items={tagsOf(vm)} chip />,
            priority: pri(5, 4),
          } satisfies Column<Vm>,
        ]
      : []),
    // HA(계획 135): 보호 중·보호 준비 중·꺼짐과 켤 수 없는 까닭. `vm.config`가 있으면 칸에서 켜고 끈다.
    {
      id: "ha",
      header: t("vms.ha"),
      value: (vm) => HA_ORDER[haProtection(vm)],
      cell: (vm) => {
        const block = haBlock(vm, nodes.data, volumes.data, pools.data);
        const caution = haCaution(vm, volumes.data, pools.data);
        return (
          <HaCell
            vm={vm}
            block={block && t(block.key, block.values)}
            caution={caution && t(caution.key, caution.values)}
            canToggle={haReady && allowed(vm, "vm.config")}
          />
        );
      },
      // 1280px부터 열로(목록에서 켜고 끄는 칸이라 1440 화면에서 보여야 한다)
      priority: pri(3, 3.5),
    },
    ...(usageOn
      ? (["cpu", "mem", "io", "net"] as const).map((resource): Column<Vm> => ({
          id: `use_${resource}`,
          header: t(`vms.use.${resource}`),
          value: rankOf,
          cell: (vm) => (
            <UsageCell vm={vm} usage={usageOf(vm)} guest={guestOf(vm)} resource={resource} />
          ),
          // CPU·메모리는 1024px부터, 디스크 I/O·네트워크는 1920px부터 열로(1440에서 표 안 가로 스크롤 없이)
          priority: resource === "io" || resource === "net" ? 5 : 2,
          group: "use",
        }))
      : []),
    {
      id: "started",
      header: t("vms.started"),
      value: (vm) => startedOf(vm)?.getTime() ?? -1,
      cell: (vm) => {
        const started = startedOf(vm);
        return started ? (
          <Stamp time={started} className="text-muted-foreground" />
        ) : (
          <span className="text-muted-foreground" title={t("vms.startedUnknown")}>
            —
          </span>
        );
      },
      numeric: true,
      // 이중화 열이 있으면 1440에서 표가 옆으로 밀리지 않게 먼저 접는다
      priority: anyFt ? 4 : pri(3.25, 4),
    },
    {
      id: "created",
      header: t("vms.created"),
      value: (vm) => createdOf(vm).getTime(),
      cell: (vm) => <Stamp time={createdOf(vm)} className="text-muted-foreground" />,
      numeric: true,
      priority: pri(2, 3.25),
    },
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
      // Secondary가 있는 노드로도 찾는다
      test: (vm, value) => (vm.spec.node ?? vm.status.node) === value || ftCopyNode(vm) === value,
    },
    // 네트워크(VM 목록 2차): VM이 붙은 네트워크만 고른다
    {
      id: "network",
      label: t("vms.network"),
      options: [...new Set((vms.data ?? []).flatMap(networksOf))]
        .sort()
        .map((name) => ({ value: name, label: name })),
      test: (vm, value) => networksOf(vm).includes(value),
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
    (a) =>
      perms.anywhere(BULK_PRIVILEGE[a]) &&
      (a !== "migrate" || perms.reads("node")) &&
      (!HA_ACTIONS.includes(a) || haReady),
  );
  const mover = perms.anywhere("inventory.move") && tree.folders.length > 0;
  const bulkBar = (chosen: Vm[], clear: () => void) => [
    ...actions.map((action) => {
      const able = chosen.filter((vm) => bulkPossible(vm, action, ctx)).length;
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
        intro={t("help.vms.intro")}
        description={usageOn ? t("vms.liveNote") : undefined}
        actions={
          <>
            {create && (
              <Button asChild variant="outline">
                <Link to="/templates">
                  <Copy />
                  {t("vms.fromTemplate")}
                </Link>
              </Button>
            )}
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
          />
        }
        labelledBy="vms-title"
        state={state}
        search={(vm) => [vm.name, ...ipOf(vm).addresses].join(" ")}
        searchLabel={t("vms.search")}
        filters={filters}
        views={views}
        bulk={actions.length > 0 || mover ? bulkBar : undefined}
        rowHref={(vm) => `/vms/${encodeURIComponent(vm.name)}`}
        peek={(vm) => <VmPeek vm={vm} nodeName={nodeName} />}
        // 넓은 창: 줄을 누르면 목록 옆에 상세 판(계획 110-5)
        dock
        expand={false}
        defaultSort={DEFAULT_SORT}
        toolbarEnd={live && <UsageSwitch on={usageOn} onChange={setUsageOn} />}
        keys
        pageSize={PAGE_SIZE}
        groups={[
          { id: "alloc", label: t("vms.group.alloc"), tone: "alloc" },
          ...(usageOn ? [{ id: "use", label: t("vms.group.use"), tone: "use" as const }] : []),
        ]}
        viewTabs
        chips
        densityToggle
        onPageRows={onPageRows}
        sortVersion={rank.data}
        // 이중화한 VM의 Secondary: 다른 노드의 자원을 쓰므로 VM 아래에 한 줄 더 보인다
        companion={(vm) => {
          const copy = ftCopyNode(vm);
          return copy
            ? {
                ...ftCopyCells(t, vm),
                name: (
                  <span className="inline-flex gap-2 pl-4" title={t("vms.ftList.about")}>
                    <span aria-hidden>↳</span>
                    {vm.name}
                  </span>
                ),
                node: nodeName(copy),
                ft: <FtRole vm={vm} role="secondary" />,
              }
            : null;
        }}
        phoneCard={(vm) => (
          <VmCard
            vm={vm}
            node={nodeName(vm.spec.node ?? vm.status.node)}
            ft={
              holdsFt(vm) && (
                <>
                  <FtRole vm={vm} role="primary" />
                  {ftCopyNode(vm) && (
                    <span>
                      {t("vms.ftList.secondary")} {nodeName(ftCopyNode(vm))}
                    </span>
                  )}
                </>
              )
            }
            ip={ipOf(vm)}
            disk={disksOf(vm, sizes).bytes}
            usage={usageOn ? usageOf(vm) : undefined}
            guest={guestOf(vm)}
            live={usageOn}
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
 * 행의 주 동작(계획 85-2 틀 T1 규칙 3): 돌고 있는 VM은 "콘솔" — 운영자가 가장 자주 여는 것. 상세 머리·개요와 같이 새 탭으로
 * 연다. 멈춘 VM에는 자리만 남긴다(동작 열 폭이 VM을 켜고 끌 때 흔들리지 않게).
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
        target="_blank"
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
  ft,
  ip,
  disk,
  usage,
  guest,
  live,
}: {
  vm: Vm;
  node: string;
  ft: ReactNode;
  ip: IpFacts;
  disk: number | null;
  usage?: VmUsage;
  guest: GuestInfoResponse | undefined;
  live: boolean;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2 text-sm">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
        <VmPhaseBadge vm={vm} />
        <span>{node}</span>
        {ft}
        <IpText facts={ip} />
        {vmHasGpu(vm) && (
          <span>
            {t("vms.gpu")} {vmGpuText(vm)}
          </span>
        )}
      </div>
      <p className="flex flex-wrap justify-between gap-x-3 text-xs text-muted-foreground tabular-nums">
        <span>
          {t("vms.allocLine", {
            vcpus: vcpus(vm),
            memory: formatMib(vm.spec.memory_mib),
            disk: disk === null ? "—" : formatBytes(disk),
          })}
        </span>
        <span>
          <span className="sr-only">{t("vms.created")} </span>
          <Stamp time={createdOf(vm)} />
        </span>
      </p>
      {live && vm.status.phase === "running" && (
        <div className="grid grid-cols-2 gap-3">
          {(["cpu", "mem", "net"] as const).map((resource) => (
            <UsageCell
              key={resource}
              vm={vm}
              usage={usage}
              guest={guest}
              resource={resource}
              stacked
            />
          ))}
        </div>
      )}
    </div>
  );
}

/** 도구 줄의 "실시간 사용량" 스위치: 켜면 사용 열(CPU·메모리·디스크 I/O·네트워크)이 생기고 5초마다 묻는다. */
function UsageSwitch({ on, onChange }: { on: boolean; onChange(on: boolean): void }) {
  const { t } = useTranslation();
  const id = useId();
  return (
    <div className="flex h-8 items-center gap-2 rounded-md border px-2.5">
      <Switch id={id} checked={on} onCheckedChange={onChange} />
      <Label htmlFor={id} className="text-[13px] font-normal whitespace-nowrap">
        {t("vms.liveUsage")}
      </Label>
    </div>
  );
}

/** 이름 여럿(네트워크·레이블): 첫 것과 "+n", 올리거나 포커스하면 모두. 없으면 "—" */
function ListText({ items, chip = false }: { items: readonly string[]; chip?: boolean }) {
  const { t } = useTranslation();
  const [first, ...rest] = items;
  if (first === undefined) {
    return <span className="text-muted-foreground">—</span>;
  }
  const text = (
    <span className="inline-flex max-w-full items-center gap-1 whitespace-nowrap">
      {chip ? (
        <Badge variant="secondary" className="max-w-40 truncate font-normal">
          {first}
        </Badge>
      ) : (
        <span className="max-w-40 truncate">{first}</span>
      )}
      {rest.length > 0 && <span className="text-xs text-muted-foreground">+{rest.length}</span>}
    </span>
  );
  if (rest.length === 0) return text;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          tabIndex={0}
          aria-label={t("vms.listAll", { list: items.join(", ") })}
          className="rounded-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          {text}
        </span>
      </TooltipTrigger>
      <TooltipContent className="flex-col items-start">
        {items.map((item) => (
          <span key={item}>{item}</span>
        ))}
      </TooltipContent>
    </Tooltip>
  );
}

/**
 * 디스크 수 · 실제 사용 / 크기 합("2개 · 1.2 / 2 GiB"). 볼륨의 실제 사용을 모르면(옛 서버·한 볼륨이라도 모름) 크기 합만("2개 ·
 * 2 GiB"). 디스크가 없으면 "없음". 올리면 실제 사용·할당과 가장 오래된 측정 시각.
 */
function DisksText({
  disks,
  use,
}: {
  disks: { count: number; bytes: number | null };
  use?: VmDisks;
}) {
  const { t } = useTranslation();
  if (disks.count === 0) {
    return <span className="text-muted-foreground">{t("vms.disksNone")}</span>;
  }
  const known = use?.known ? use : undefined;
  return (
    <span
      className="whitespace-nowrap"
      title={
        known
          ? [
              t("disk.useOf", {
                used: formatBytes(known.used),
                size: formatBytes(known.provisioned),
              }),
              known.measuredAt !== undefined &&
                t("disk.measuredAt", { time: formatStamp(new Date(known.measuredAt)) }),
            ]
              .filter(Boolean)
              .join(" · ")
          : undefined
      }
    >
      <span className="text-muted-foreground">{t("vms.diskCount", { count: disks.count })} · </span>
      {disks.bytes === null
        ? "—"
        : known
          ? pairText(known.used, disks.bytes)
          : formatBytes(disks.bytes)}
    </span>
  );
}
