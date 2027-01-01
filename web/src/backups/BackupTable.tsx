import {
  CircleAlert,
  CircleCheck,
  CircleDashed,
  FolderSearch,
  Info,
  LoaderCircle,
  MoreHorizontal,
} from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { type RefObject, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { toast } from "sonner";

import { ApiError, call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { Backup, Task } from "@/api/types";
import { usePermissions } from "@/auth/usePermissions";
import { chainBytes, chainReplicas, storedBytes } from "@/backups/backups";
import {
  LockBadge,
  nowSecs,
  SuspectBadge,
  suspicionText,
  useLockText,
} from "@/backups/BackupGuard";
import { BackupSheet } from "@/backups/BackupSheet";
import { activeLock, isSuspicious, lastCleanBackup } from "@/backups/locks";
import { formatUtc } from "@/backups/jobs";
import { BootBadge } from "@/backups/recovery/BootBadge";
import { checkHref, refreshChecks } from "@/backups/recovery/points";
import { type RemoteTarget, RemoteTargetFields } from "@/backups/RemoteTargetFields";
import {
  type BackupStore,
  backupTarget,
  useBackupStores,
  verifyBadge,
} from "@/backupStores/stores";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { ConsistencyBadge } from "@/components/ConsistencyBadge";
import { Field } from "@/components/Field";
import { FormDialog } from "@/components/FormDialog";
import { HintText } from "@/components/Hint";
import { InfoButton } from "@/components/InfoButton";
import { ListPending } from "@/components/ListPending";
import { StatusChip } from "@/components/StatusChip";
import { type Column, DataTable, type Filter } from "@/components/data-table/DataTable";
import { useTableState } from "@/components/data-table/state";
import { Badge } from "@/components/ui/badge";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { fileRestoreAction, filesHref } from "@/fileRestore/availability";
import { codeMessage, errorMessage } from "@/i18n/errors";
import { useOpenParam } from "@/lib/createParam";
import { formatBytes, formatTime } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";
import { trackTask } from "@/tasks/tasks";
import { validName } from "@/vms/form";

/** 표 거름(주소 쿼리 키): 잠긴 것·의심 */
const FILTER_KEYS = ["guard"] as const;

/** 상태 칩의 색(계획 85 진단 C12 — 준비됨은 꽉 찬 파랑 배지가 아니라 다른 화면과 같은 연한 초록 칩) */
const PHASE_TONE = {
  pending: "info",
  ready: "success",
  failed: "danger",
  receiving: "info",
} as const;

type Replica = NonNullable<Backup["status"]["replicas"]>[number];

const REPLICA_ICON = {
  ready: CircleCheck,
  copying: LoaderCircle,
  failed: CircleAlert,
} as const;

/**
 * 원격 사본 하나: 상태 아이콘과 원격 이름. 풀·상태·오류는 툴팁(title)에, 풀과 상태는 화면 읽기용 글에도
 * 둔다(실패한 사본의 오류는 표가 사본 아래에 글로 보인다).
 */
/** 막힌 ⋯ 메뉴 항목의 까닭(작은 둘째 줄). */
function MenuWhy({ id, children }: { id: string; children: React.ReactNode }) {
  return (
    <span id={id} className="max-w-64 text-xs whitespace-normal text-muted-foreground">
      {children}
    </span>
  );
}

function ReplicaBadge({ replica }: { replica: Replica }) {
  const { t } = useTranslation();
  const Icon = REPLICA_ICON[replica.state];
  const state = t(`backups.replicaState.${replica.state}`);
  const title = t("backups.replicaTitle", { remote: replica.remote, pool: replica.pool, state });
  return (
    <span
      className={`inline-flex items-center gap-1 ${replica.state === "failed" ? "text-destructive" : ""}`}
      title={replica.error ? `${title}. ${replica.error}` : title}
    >
      <Icon className="size-4" aria-hidden />
      <span aria-hidden>{replica.remote}</span>
      <span className="sr-only">{title}</span>
    </span>
  );
}

/** 검증하지 않은 까닭: 준비 안 된 백업, 저장소에 검증 일정이 없음, 첫 일정이 아직 안 옴(저장소를 볼 수 없으면 할 일만) */
function neverVerified(backup: Backup, stores: readonly BackupStore[] | undefined) {
  if (backup.status.phase !== "ready") {
    return stateHint("backup.verifyNotReady");
  }
  const store = stores?.find((s) => s.name === backup.spec.store);
  return store
    ? stateHint(store.spec.verify ? "backup.verifyScheduled" : "backup.verifyUnscheduled", {
        store: store.name,
      })
    : stateHint("backup.verifyNever");
}

/**
 * 검증 배지(계획 68 §14 웹): 확인됨·실패(깨진 청크 수)·안 함. 시각과 오류, 검증하지 않은 까닭은 툴팁에 둔다. 풀 백업은 검증하지
 * 않으므로 "—"다.
 */
export function VerifyBadge({ backup }: { backup: Backup }) {
  const { t } = useTranslation();
  const stores = useBackupStores();
  const state = verifyBadge(backup);
  if (state === "none") {
    return <HintText hint={stateHint("backup.verifyPool")}>—</HintText>;
  }
  const verify = backup.status.verify;
  const at =
    verify &&
    t("backups.verify.at", { at: formatUtc(verify.at) }) +
      (verify.error ? `. ${verify.error}` : "");
  const label =
    state === "failed"
      ? t("backups.verify.failed", { count: verify?.bad_chunks ?? 0 })
      : t(`backups.verify.${state}`);
  return (
    <StatusChip
      tone={state === "ok" ? "success" : state === "failed" ? "danger" : "neutral"}
      icon={state === "ok" ? CircleCheck : state === "failed" ? CircleAlert : CircleDashed}
      hint={
        state === "never" ? (
          neverVerified(backup, stores.data)
        ) : state === "failed" ? (
          <>
            {at} {stateHint("backup.verifyFailed")}
          </>
        ) : (
          at
        )
      }
    >
      {label}
    </StatusChip>
  );
}

/**
 * 백업 표와 복원·원격 복제·지우기. VM 상세의 백업 탭과 백업 화면이 쓴다. `showVm`이면 VM 열을 보인다(VM을
 * 지웠으면 만든 때의 이름만). 작업 열은 백업을 만든 백업 작업이다(손으로 만든 백업은 비어 있다). 받은 사본은
 * 이름 옆에 보낸 클러스터를, 원격 사본 열은 원격으로 보낸 사본의 상태를 보이고 증분이면 원격 사본마다 체인의
 * 몇 백업이 원격에 있는지도 보인다(복제 중이 아니어도 보이는 상태, 다 있으면 뺀다). 종류 열은 전체·증분과
 * 증분의 부모(같은 표의 그 행으로 가는 링크), 증분을 청했는데 전체로 한 이유를 보이고, 증분의 크기 열은 자기
 * 파일 크기 아래에 복원에 드는 체인 전체 크기를 보인다(부모는 같은 VM의 백업이라 표에 있다). 저장소 백업(계획 68)은 대상 열에 저장소, 검증 열에 배지,
 * 크기 열에 "새 데이터 / 논리", 종류 열에 base 링크를 보이고, 동작에 "지금 검증"·"다른 저장소로 복사"가, 풀 백업에는
 * "저장소로 옮기기"가 있다(받을 저장소가 있을 때). 계획 78: 이름을 누르면 상세 서랍(잠금·의심), 이름 옆에 자물쇠(잠긴 동안)와
 * 의심 방패, 잠긴 백업은 지우기를 막고 까닭을 보이며, 주 목록에는 "잠긴 것"·"의심" 거름이 있다. 의심 백업의 복원 대화상자는
 * 경고와 마지막 깨끗한 백업으로 바꾸는 단추를 보인다.
 */
export function BackupTable({
  backups,
  query,
  labelledBy,
  showVm = false,
  url = false,
  emptyState,
}: {
  backups: Backup[];
  query: { isPending: boolean; isError: boolean; error: unknown };
  labelledBy: string;
  showVm?: boolean;
  /** 화면의 주 목록이면 검색·정렬을 주소에 두고 목록 단축키를 받는다. */
  url?: boolean;
  /** 정말 빈 목록일 때 표 대신 그릴 안내(EmptyState) */
  emptyState?: React.ReactNode;
}) {
  const api = useApi();
  const { t, i18n } = useTranslation();
  const perms = usePermissions();
  const vms = useList("vm");
  const jobs = useList("backup-job");
  const [restoring, setRestoring] = useState<Backup | null>(null);
  // 누른 부모·기준 백업: 다른 페이지에 있으면 그 페이지로 간다
  const [reveal, setReveal] = useState<{ id: string }>();
  const [replicating, setReplicating] = useState<Backup | null>(null);
  // 저장소로 옮기기(convert)·다른 저장소로 복사(copy)
  const [moving, setMoving] = useState<{ backup: Backup; kind: "convert" | "copy" } | null>(null);
  const stores = useBackupStores(perms.reads("backup-store"));
  // 백업을 받을 수 있는 저장소(준비됐고 읽기 전용이 아님)
  const writable = (stores.data ?? []).filter(
    (s) => s.status.phase === "ready" && !s.spec.read_only,
  );
  // 옮기거나 복사할 곳: 저장소 백업이면 그 저장소를 뺀다(풀과 저장소는 이름 공간이 달라 풀 백업은 다 된다).
  const targetsFor = (backup: Backup) => {
    const target = backupTarget(backup);
    return writable.filter((s) => target.kind !== "store" || s.name !== target.name);
  };
  // 닫히는 동안에도 대상을 남겨 두어 대화상자의 글이 바뀌지 않게 한다.
  const [deleting, setDeleting] = useState<Backup | null>(null);
  const [deleteOpen, setDeleteOpen] = useState(false);
  // 트리거 없이 연 대화상자는 닫힐 때 포커스를 돌려줄 곳을 모르므로 연 버튼을 기억한다.
  const opener = useRef<HTMLElement | null>(null);
  // 복원은 원래 VM의 backup.restore와 새 VM을 둘 곳의 vm.create다(계획 62, 폴더마다 다르므로 서버가 막는다).
  const restore = perms.anywhere("backup.restore") && perms.anywhere("vm.create");
  const remove = perms.anywhere("backup.delete");
  // 원격으로 보내기는 루트 `cluster.admin`이다(계획 62 리뷰 2, 서버도 같다). 원격 목록도 루트 권한이다.
  const replicate = perms.has("cluster.admin");
  // 검증·옮기기·복사는 백업의 `backup.create`다(서버가 VM마다 본다).
  const create = perms.anywhere("backup.create");
  // 파일 찾아보기(계획 69)는 백업의 `backup.file_restore`다(내장 operator에는 없다). 기능을 모르는 노드가 있으면 숨기고,
  // 도우미 이미지가 있는 노드가 없으면 막고 까닭을 보인다.
  const nodes = useList("node");
  const browseState = fileRestoreAction(nodes.data, perms.reads("node"));
  const browse = perms.anywhere("backup.file_restore") && browseState !== "hidden";
  const actions = restore || remove || replicate || create || browse;
  const state = useTableState("backups", FILTER_KEYS, url);
  // 이름을 누르면 여는 상세 서랍(잠금·의심 — 계획 78)
  const [openId, setOpenId] = useState<string | null>(null);
  const opened = backups.find((b) => b.id === openId);
  const lockText = useLockText();
  const now = nowSecs();
  const guard = state.get("guard");
  const filters: Filter<Backup>[] = [
    {
      id: "guard",
      label: t("backups.filter.label"),
      options: [
        { value: "locked", label: t("backups.filter.locked") },
        { value: "suspicious", label: t("backups.filter.suspicious") },
      ],
      test: (backup, value) =>
        value === "locked" ? activeLock(backup, now) !== undefined : isSuspicious(backup),
    },
  ];
  const vmById = new Map((vms.data ?? []).map((v) => [v.id, v]));
  const originHint = (origin: NonNullable<Backup["spec"]["origin"]>) =>
    t(origin.job ? "backups.originJobHint" : "backups.originHint", {
      cluster: origin.cluster,
      backup: origin.backup,
      job: origin.job,
    });
  const jobName = (id: string | null | undefined) => {
    if (!id) {
      return "—";
    }
    const job = (jobs.data ?? []).find((j) => j.id === id);
    // 작업을 지워도 백업은 작업 id를 그대로 가진다.
    return job ? job.name : jobs.isSuccess ? t("backups.jobDeleted") : "—";
  };

  /** 행 하나를 그릴 값 */
  const rowInfo = (backup: Backup) => {
    const { phase, created_at: created, error, replicas = [] } = backup.status;
    const { parent: parentId, full_reason: fullReason, base: baseId } = backup.status;
    return {
      target: backupTarget(backup),
      stats: backup.status.store_stats,
      baseId,
      base: baseId ? backups.find((b) => b.id === baseId) : undefined,
      vm: vmById.get(backup.spec.vm),
      size: storedBytes(backup),
      phase,
      created,
      error,
      replicas,
      origin: backup.spec.origin,
      parentId,
      fullReason,
      parent: parentId ? backups.find((b) => b.id === parentId) : undefined,
      chain: parentId ? chainBytes(backup, backups) : undefined,
      // 체인이 다 원격에 있으면 진행 줄을 뺀다.
      chainCopies: chainReplicas(backup, backups).filter((c) => c.sent < c.total),
    };
  };
  const columns: Column<Backup>[] = [
    {
      id: "name",
      header: t("common.name"),
      value: (backup) => backup.name,
      className: "font-medium",
      cell: (backup) => {
        const { origin } = rowInfo(backup);
        return (
          <>
            <button
              type="button"
              className="text-left underline-offset-4 hover:underline"
              aria-label={t("backups.sheet.openNamed", { name: backup.name })}
              onClick={(e) => {
                opener.current = e.currentTarget;
                setOpenId(backup.id);
              }}
            >
              {backup.name}
            </button>
            <LockBadge backup={backup} now={now} />
            <SuspectBadge backup={backup} />
            {/* 다른 클러스터에서 받은 사본 */}
            {origin && (
              <Badge variant="outline" className="ml-2" title={originHint(origin)}>
                {t("backups.origin", { cluster: origin.cluster })}
                <span className="sr-only">{originHint(origin)}</span>
              </Badge>
            )}
          </>
        );
      },
    },
    ...(showVm
      ? ([
          {
            id: "vm",
            header: t("backups.vm"),
            priority: 2,
            cell: (backup) => {
              const { vm } = rowInfo(backup);
              return (
                <>
                  {vm ? (
                    <Link
                      to={`/vms/${encodeURIComponent(vm.name)}`}
                      className="underline-offset-4 hover:underline"
                    >
                      {vm.name}
                    </Link>
                  ) : (
                    backup.spec.vm_name
                  )}
                </>
              );
            },
          },
        ] satisfies Column<Backup>[])
      : []),
    {
      id: "target",
      header: t("backups.target"),
      value: (backup) => `${backupTarget(backup).kind}:${backupTarget(backup).name}`,
      priority: 2,
      cell: (backup) => {
        const { target } = rowInfo(backup);
        return target.kind === "store" ? (
          <span className="flex flex-col">
            <span>{target.name}</span>
            <span className="text-xs text-muted-foreground">{t("backups.storeTarget")}</span>
          </span>
        ) : (
          target.name
        );
      },
    },
    {
      id: "job",
      header: t("backups.job"),
      priority: 3,
      cell: (backup) => jobName(backup.spec.job),
    },
    {
      id: "state",
      header: t("common.state"),
      value: (backup) => backup.status.phase,
      cell: (backup) => {
        const { phase, error } = rowInfo(backup);
        return (
          <>
            <StatusChip
              tone={PHASE_TONE[phase]}
              busy={phase !== "ready" && phase !== "failed"}
              hint={phase === "failed" && stateHint("backup.failed")}
            >
              {t(`backups.phase.${phase}`)}
            </StatusChip>
            {error && (
              <div className="max-w-xs text-xs whitespace-normal break-words text-destructive">
                {error}
              </div>
            )}
          </>
        );
      },
    },
    {
      id: "verified",
      header: t("backups.verified"),
      priority: 3,
      value: (backup) => verifyBadge(backup),
      cell: (backup) => <VerifyBadge backup={backup} />,
    },
    {
      id: "boot",
      header: t("recoveryChecks.boot.column"),
      priority: 3,
      value: (backup) => backup.status.boot_check?.state ?? "",
      cell: (backup) => <BootBadge backup={backup} />,
    },
    {
      id: "created",
      header: t("backups.created"),
      value: (backup) => backup.status.created_at ?? 0,
      cell: (backup) => {
        const { created } = rowInfo(backup);
        return (
          <>
            {created !== null ? formatTime(new Date(created * 1000), i18n.language) : "—"}
            <ConsistencyBadge value={backup.status.consistency} />
          </>
        );
      },
    },
    {
      id: "size",
      header: t("backups.size"),
      // 저장소 백업은 보이는 "새 데이터"로 정렬한다.
      value: (backup) => backup.status.store_stats?.new_bytes ?? storedBytes(backup) ?? -1,
      priority: 2,
      cell: (backup) => {
        const { size, chain, stats } = rowInfo(backup);
        // 저장소 백업은 이 백업이 저장소에 처음 쓴 것과 디스크의 논리 크기다(dedup — 계획 68 §6).
        if (stats) {
          return (
            <span className="flex flex-col" title={t("backups.newDataTitle")}>
              <span>{t("backups.newData", { size: formatBytes(stats.new_bytes) })}</span>
              <span className="text-xs text-muted-foreground">
                {t("backups.logical", { size: formatBytes(stats.logical_bytes) })}
              </span>
            </span>
          );
        }
        return (
          <>
            {size !== undefined ? formatBytes(size) : "—"}
            {chain !== undefined && (
              <div className="text-xs text-muted-foreground">
                {t("backups.chainSize", { size: formatBytes(chain) })}
              </div>
            )}
          </>
        );
      },
    },
    {
      id: "type",
      header: t("backups.type"),
      priority: 4,
      cell: (backup) => {
        const { parentId, fullReason, parent, target, baseId, base } = rowInfo(backup);
        // 저장소 백업은 체인이 없다: 바뀌지 않은 청크를 가져온 base만 보인다(복원은 따라가지 않는다).
        if (target.kind === "store") {
          return (
            <>
              <Badge variant="outline">{t("backups.kind.store")}</Badge>
              {baseId && (
                <div className="text-xs text-muted-foreground">
                  {t("backups.base")}{" "}
                  {base ? (
                    <a
                      href={`#backup-${base.id}`}
                      onClick={() => setReveal({ id: base.id })}
                      className="underline-offset-4 hover:underline"
                    >
                      {base.name}
                    </a>
                  ) : (
                    baseId
                  )}
                </div>
              )}
              {fullReason && (
                <div className="max-w-xs text-xs whitespace-normal break-words text-muted-foreground">
                  {t("backups.fullRead", { reason: fullReason })}
                </div>
              )}
            </>
          );
        }
        return (
          <>
            <Badge variant="outline">
              {t(parentId ? "backups.kind.incremental" : "backups.kind.full")}
            </Badge>
            {parentId && (
              <div className="text-xs text-muted-foreground">
                {t("backups.parent")}{" "}
                {parent ? (
                  <a
                    href={`#backup-${parent.id}`}
                    onClick={() => setReveal({ id: parent.id })}
                    className="underline-offset-4 hover:underline"
                  >
                    {parent.name}
                  </a>
                ) : (
                  parentId
                )}
              </div>
            )}
            {fullReason && (
              <div className="max-w-xs text-xs whitespace-normal break-words text-muted-foreground">
                {t("backups.fullReason", { reason: fullReason })}
              </div>
            )}
          </>
        );
      },
    },
    {
      id: "replicas",
      header: t("backups.replicas"),
      priority: 4,
      cell: (backup) => {
        const { replicas, chainCopies } = rowInfo(backup);
        return (
          <>
            {replicas.length === 0 && chainCopies.length === 0 ? (
              "—"
            ) : (
              <>
                {replicas.length > 0 && (
                  <div className="flex flex-wrap gap-2">
                    {replicas.map((r) => (
                      <ReplicaBadge key={`${r.remote}/${r.pool}`} replica={r} />
                    ))}
                  </div>
                )}
                {replicas
                  .filter((r) => r.state === "failed" && r.error)
                  .map((r) => (
                    <div
                      key={`${r.remote}/${r.pool}`}
                      className="max-w-xs text-xs whitespace-normal break-words text-destructive"
                    >
                      {t("backups.replicaError", {
                        remote: r.remote,
                        pool: r.pool,
                        error: r.error,
                      })}
                    </div>
                  ))}
                {/* 증분은 복제가 체인을 전체 백업부터 차례로 보낸다. */}
                {chainCopies.map((c) => (
                  <div
                    key={`chain-${c.remote}/${c.pool}`}
                    className="text-xs text-muted-foreground"
                  >
                    {t("backups.chainSent", {
                      remote: c.remote,
                      pool: c.pool,
                      sent: c.sent,
                      total: c.total,
                    })}
                  </div>
                ))}
              </>
            )}
          </>
        );
      },
    },
    ...(actions
      ? ([
          {
            id: "menu",
            header: t("vms.actions"),
            actions: true,
            cell: (backup) => {
              const { phase, target } = rowInfo(backup);
              const others = targetsFor(backup);
              // 라이브 복원(실패한 것도)이 바탕으로 쓰는 백업은 서버가 지우지 않는다(409 `backup_in_use`).
              const liveInto = (vms.data ?? []).find(
                (v) => v.status.live_restore?.backup === backup.id,
              );
              const ready = phase === "ready";
              // 잠긴 백업은 누구도 지우지 못한다(서버 409 `backup_locked`) — 막고 언제까지·왜를 보인다.
              const lock = activeLock(backup, now);
              const browsable = ready && browseState === "ready";
              const remember = (e: { currentTarget: HTMLElement }) => {
                opener.current = e.currentTarget;
              };
              // 주 동작 "복원" 하나 + ⋯ 메뉴(계획 77-6 — 단추 4~6개가 1440px에서도 표를 넘치던 것)
              const items = [
                // 상세 서랍(잠금·의심)을 이름 단추 말고도 메뉴에서 연다(리뷰 1 웹 작음 2).
                <DropdownMenuItem
                  key="details"
                  aria-label={t("backups.sheet.openNamed", { name: backup.name })}
                  onSelect={() => setOpenId(backup.id)}
                >
                  <Info />
                  {t("backups.sheet.menu")}
                </DropdownMenuItem>,
                browse && (
                  <DropdownMenuItem
                    key="browse"
                    aria-label={t("backups.browseNamed", { name: backup.name })}
                    asChild={browsable}
                    disabled={!browsable}
                    aria-describedby={ready && !browsable ? `${backup.id}-browse-why` : undefined}
                  >
                    {browsable ? (
                      <Link to={filesHref(backup.id)}>
                        <FolderSearch />
                        {t("backups.browse")}
                      </Link>
                    ) : (
                      <span className="flex items-start gap-2">
                        <FolderSearch />
                        {/* 막힌 메뉴 항목은 포인터를 받지 않아 `title`이 뜨지 않는다 — 까닭을 둘째 줄로 적는다. */}
                        <span className="flex flex-col">
                          {t("backups.browse")}
                          {ready && (
                            <MenuWhy id={`${backup.id}-browse-why`}>
                              {t("backups.browseUnavailable")}
                            </MenuWhy>
                          )}
                        </span>
                      </span>
                    )}
                  </DropdownMenuItem>
                ),
                // 원격 쪽 권한은 원격 토큰의 역할이다.
                replicate && (
                  <DropdownMenuItem
                    key="replicate"
                    aria-label={t("backups.replicateNamed", { name: backup.name })}
                    disabled={!ready}
                    onSelect={() => setReplicating(backup)}
                  >
                    {t("backups.replicate")}
                  </DropdownMenuItem>
                ),
                create && target.kind === "store" && (
                  <DropdownMenuItem
                    key="verify"
                    aria-label={t("backups.verifyNamed", { name: backup.name })}
                    disabled={!ready}
                    onSelect={() => void verifyNow(backup)}
                  >
                    {t("backups.verifyNow")}
                  </DropdownMenuItem>
                ),
                create && others.length > 0 && (
                  <DropdownMenuItem
                    key="move"
                    aria-label={t(
                      target.kind === "store" ? "backups.copyNamed" : "backups.convertNamed",
                      { name: backup.name },
                    )}
                    disabled={!ready}
                    onSelect={() =>
                      setMoving({ backup, kind: target.kind === "store" ? "copy" : "convert" })
                    }
                  >
                    {t(target.kind === "store" ? "backups.copy" : "backups.convert")}
                  </DropdownMenuItem>
                ),
                // 실패했거나 Task 없이 남은 백업도 지운다. 진행 중인 Task가 있으면 서버가 거절한다.
                remove && (
                  <DropdownMenuItem
                    key="delete"
                    aria-label={t("backups.deleteNamed", { name: backup.name })}
                    variant="destructive"
                    disabled={liveInto !== undefined || lock !== undefined}
                    aria-describedby={liveInto || lock ? `${backup.id}-delete-why` : undefined}
                    onSelect={() => {
                      setDeleting(backup);
                      setDeleteOpen(true);
                    }}
                  >
                    <span className="flex flex-col">
                      {t("common.delete")}
                      {lock ? (
                        <MenuWhy id={`${backup.id}-delete-why`}>
                          {t("backups.lock.cannotDelete", { lock: lockText(backup, lock) })}
                        </MenuWhy>
                      ) : (
                        liveInto && (
                          <MenuWhy id={`${backup.id}-delete-why`}>
                            {t("backups.liveRestoreInUse", { vm: liveInto.name })}
                          </MenuWhy>
                        )
                      )}
                    </span>
                  </DropdownMenuItem>
                ),
              ].filter(Boolean);
              return (
                <div className="inline-flex items-center gap-1">
                  {restore && (
                    <Button
                      variant="outline"
                      size="sm"
                      aria-label={t("backups.restoreNamed", { name: backup.name })}
                      disabled={!ready}
                      onClick={(e) => {
                        remember(e);
                        setRestoring(backup);
                      }}
                    >
                      {t("backups.restore")}
                    </Button>
                  )}
                  {items.length > 0 && (
                    <DropdownMenu modal={false}>
                      <DropdownMenuTrigger asChild>
                        <Button
                          variant="ghost"
                          size="icon-sm"
                          aria-label={t("vms.actionsFor", { name: backup.name })}
                          onPointerDown={remember}
                          onKeyDown={remember}
                        >
                          <MoreHorizontal />
                        </Button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end">{items}</DropdownMenuContent>
                    </DropdownMenu>
                  )}
                </div>
              );
            },
          },
        ] satisfies Column<Backup>[])
      : []),
  ];

  async function verifyNow(backup: Backup) {
    try {
      const task = await call(
        api.POST("/backups/{key}/actions/verify", { params: { path: { key: backup.id } } }),
      );
      trackTask(task, t("backups.op.verify", { name: backup.name }));
    } catch (err) {
      toast.error(errorMessage(t, err));
    }
  }

  return (
    <>
      {/* 막힌 "파일 찾아보기"의 까닭(버튼마다 두지 않고 표 위에 한 번) */}
      {browse && browseState === "unavailable" && (
        <p className="text-sm text-muted-foreground">{t("backups.browseUnavailable")}</p>
      )}
      <DataTable
        id="backups"
        fit={{ rowHeight: 48 }}
        reveal={reveal}
        rows={backups}
        columns={columns}
        rowId={(backup) => backup.id}
        rowName={(backup) => backup.name}
        query={query}
        empty={t("backups.empty")}
        emptyState={emptyState}
        labelledBy={labelledBy}
        state={url ? state : undefined}
        search={url ? (backup) => `${backup.name} ${backup.spec.vm_name}` : undefined}
        filters={url ? filters : undefined}
        toolbar={
          url && (
            <>
              <InfoButton topic="backups.guard" label={t("backups.filter.label")} />
              {(guard === "locked" || guard === "suspicious") && (
                <p className="order-last basis-full text-sm text-muted-foreground">
                  {t(`backups.filter.${guard}Hint`)}
                </p>
              )}
            </>
          )
        }
        keys={url}
        rowProps={(backup) => ({ id: `backup-${backup.id}` })}
      />
      {restoring && (
        <RestoreDialog
          key={restoring.id}
          backup={restoring}
          clean={isSuspicious(restoring) ? lastCleanBackup(restoring, backups) : undefined}
          onSwitch={setRestoring}
          returnFocus={opener}
          onClose={() => setRestoring(null)}
        />
      )}
      {/* 경보·작업의 백업 링크(`/backups?q=<이름>&open=<id>`)는 그 백업의 서랍을 연다. */}
      {url && <OpenParam onOpen={setOpenId} />}
      {opened && (
        <BackupSheet
          backup={opened}
          backups={backups}
          onRestore={
            restore
              ? (clean) => {
                  setOpenId(null);
                  setRestoring(clean);
                }
              : undefined
          }
          onClose={() => {
            setOpenId(null);
            opener.current?.focus();
          }}
        />
      )}
      {moving && (
        <StoreTargetDialog
          backup={moving.backup}
          kind={moving.kind}
          stores={targetsFor(moving.backup)}
          returnFocus={opener}
          onClose={() => setMoving(null)}
        />
      )}
      {replicating && (
        <ReplicateDialog
          backup={replicating}
          returnFocus={opener}
          onClose={() => setReplicating(null)}
        />
      )}
      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        returnFocus={opener}
        title={t("backups.deleteTitle", { name: deleting?.name })}
        description={t("backups.deleteDescription")}
        confirmLabel={t("common.delete")}
        onConfirm={async () => {
          const backup = deleting!;
          // `force` 없이 지우면 응답은 늘 Task다(200 `{ message }`는 force만).
          const task = (await call(
            api.DELETE("/backups/{key}", { params: { path: { key: backup.id } } }),
          )) as Task;
          trackTask(task, t("backups.op.delete", { name: backup.name }));
        }}
      />
    </>
  );
}

/** `?open=<id>`를 읽어 서랍을 연다(주 목록에서만 — VM 백업 탭은 주소를 쓰지 않는다). */
function OpenParam({ onOpen }: { onOpen(id: string): void }) {
  useOpenParam(onOpen);
  return null;
}

/**
 * 백업에서 새 VM을 만드는 대화상자. 열 때만 그린다. 보통은 꺼진 VM이고, "라이브 복원"(계획 68 §11)이면 디스크를 다 받기 전에
 * VM을 켜고 뒤에서 옮긴다(새 폴더의 `vm.power`도 든다 — 없으면 스위치를 보이지 않는다). 백업의 네트워크마다 이 클러스터의
 * 네트워크를 고른다(기본은 같은 이름 — 계획 76 §3.3). 바꾼 것만 `networks` 맵으로 보낸다(아무것도 바꾸지 않으면 옛 서버도 받는다).
 * 백업 NIC의 보안 그룹 가운데 이 클러스터에 없는 것만 대신할 그룹을 고르게 한다(`security_groups` — 다른 클러스터의 사본, 리뷰 1 웹 14).
 * "격리된 네트워크에서 켜 보기"(계획 108)를 켜면 이름·네트워크 대신 복구 시험(keep, 거품 네트워크)을 만들고 복구 시험 탭으로 간다.
 */
export function RestoreDialog({
  backup,
  clean,
  onSwitch,
  returnFocus,
  onClose,
}: {
  backup: Backup;
  /** 의심 백업이면 그 VM의 마지막 깨끗한 백업(없으면 undefined) — 계획 78 */
  clean?: Backup;
  /** 다른 백업으로 바꾸기(대화상자를 그 백업으로 다시 연다) */
  onSwitch(backup: Backup): void;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const perms = usePermissions();
  const vms = useList("vm");
  const pools = useList("storage-pool");
  const networks = useList("network");
  const securityGroups = useList("security-group");
  const [name, setName] = useState("");
  const [pool, setPool] = useState("");
  const [live, setLive] = useState(false);
  const canLive = perms.anywhere("vm.power");
  const [errors, setErrors] = useState<Record<string, string>>({});
  // 백업 VM이 쓰는 네트워크(user 네트워크는 노드 안 NAT라 바꿀 것이 없다)와 고른 대상(없으면 같은 이름)
  const sources = [...new Set((backup.spec.vm_spec.nics ?? []).map((n) => n.network))].filter(
    (n) => n !== "user",
  );
  const [targets, setTargets] = useState<Record<string, string>>({});
  const known = new Set((networks.data ?? []).map((n) => n.name));
  const targetOf = (from: string) => targets[from] ?? (known.has(from) ? from : "");
  // 이곳에 없는 보안 그룹(목록을 받은 뒤에만 — 받기 전에는 묻지 않는다)
  const groupNames = new Set((securityGroups.data ?? []).map((g) => g.name));
  const missingGroups = securityGroups.data
    ? [...new Set((backup.spec.vm_spec.nics ?? []).flatMap((n) => n.security_groups ?? []))].filter(
        (g) => !groupNames.has(g),
      )
    : [];
  const [groupTargets, setGroupTargets] = useState<Record<string, string>>({});
  const [isolated, setIsolated] = useState(false);
  const navigate = useNavigate();
  const queryClient = useQueryClient();

  async function submitIsolated() {
    if (pool === "") {
      setErrors({ pool: "backups.errors.pool" });
      return false;
    }
    const check = await call(
      api.POST("/recovery-checks", { body: { backups: [backup.id], pool, keep: true } }),
    );
    void refreshChecks(queryClient);
    void navigate(checkHref(check.id));
  }

  async function submit() {
    if (isolated) {
      return submitIsolated();
    }
    const found: Record<string, string> = {};
    if (!validName(name)) {
      found.name = "forms.name";
    } else if ((vms.data ?? []).some((v) => v.name === name)) {
      found.name = "backups.errors.vmExists";
    }
    if (pool === "") {
      found.pool = "backups.errors.pool";
    }
    for (const from of sources) {
      if (targetOf(from) === "") {
        found[`net-${from}`] = "backups.errors.network";
      }
    }
    for (const from of missingGroups) {
      if (!groupTargets[from]) {
        found[`sg-${from}`] = "backups.errors.securityGroup";
      }
    }
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    const groupMap = Object.fromEntries(missingGroups.map((from) => [from, groupTargets[from]!]));
    const map = Object.fromEntries(
      sources.filter((from) => targetOf(from) !== from).map((from) => [from, targetOf(from)]),
    );
    const task = await call(
      api.POST("/backups/{key}/restore", {
        params: { path: { key: backup.id } },
        // 라이브·네트워크 맵은 청할 때만 보낸다(옛 서버는 모르는 필드를 거절한다).
        body: {
          name,
          pool,
          ...(live && { live: true }),
          ...(Object.keys(map).length > 0 && { networks: map }),
          ...(Object.keys(groupMap).length > 0 && { security_groups: groupMap }),
        },
      }),
    );
    trackTask(
      task,
      t(live ? "backups.op.liveRestore" : "backups.op.restore", { backup: backup.name, name }),
    );
  }

  return (
    <FormDialog
      title={t("backups.restoreTitle", { name: backup.name })}
      description={t(live ? "liveRestore.dialogDescription" : "backups.restoreDescription")}
      submitLabel={t(isolated ? "recoveryChecks.isolatedRestore.submit" : "backups.restore")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      {isSuspicious(backup) && backup.status.suspicion && (
        <div
          role="alert"
          className="flex flex-col gap-2 rounded-md border border-danger/40 bg-danger-soft px-3 py-2 text-sm text-danger-fg"
        >
          <p className="font-medium">{t("backups.suspicion.restoreWarning")}</p>
          <p>{suspicionText(t, backup.status.suspicion)}</p>
          {clean ? (
            <div>
              <Button type="button" variant="outline" size="sm" onClick={() => onSwitch(clean)}>
                {t("backups.suspicion.useClean", { name: clean.name })}
              </Button>
            </div>
          ) : (
            <p>{t("backups.suspicion.noClean")}</p>
          )}
        </div>
      )}
      <div className="flex flex-col gap-1.5">
        <div className="flex items-center gap-2">
          <Switch
            id="restore-isolated"
            checked={isolated}
            aria-describedby="restore-isolated-hint"
            onCheckedChange={setIsolated}
          />
          <Label htmlFor="restore-isolated">{t("recoveryChecks.isolatedRestore.switch")}</Label>
        </div>
        <p id="restore-isolated-hint" className="text-xs text-muted-foreground">
          {t("recoveryChecks.isolatedRestore.hint")}
        </p>
      </div>
      {!isolated && (
        <Field
          id="restore-name"
          label={t("backups.newName")}
          error={errors.name}
          help={t("help.backups.restoreName")}
        >
          {(a11y) => (
            <Input
              id="restore-name"
              value={name}
              onChange={(e) => setName(e.target.value)}
              {...a11y}
            />
          )}
        </Field>
      )}
      {!pools.isSuccess && <ListPending error={pools.error} />}
      <Field
        id="restore-pool"
        label={t("backups.diskPool")}
        error={errors.pool}
        help={t("help.backups.restorePool")}
      >
        {(a11y) => (
          <NativeSelect
            id="restore-pool"
            className="w-full"
            value={pool}
            onChange={(e) => setPool(e.target.value)}
            {...a11y}
          >
            <NativeSelectOption value="">{t("backups.choosePool")}</NativeSelectOption>
            {(pools.data ?? []).map((p) => (
              <NativeSelectOption key={p.id} value={p.name}>
                {p.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {!isolated && sources.length > 0 && (
        <fieldset className="flex flex-col gap-2">
          <legend className="text-sm font-medium">{t("backups.networkMap")}</legend>
          <p className="text-xs text-muted-foreground">{t("backups.networkMapHint")}</p>
          {!networks.isSuccess && <ListPending error={networks.error} />}
          {sources.map((from, i) => (
            <Field
              key={from}
              id={`restore-net-${i}`}
              label={t("backups.networkFor", { name: from })}
              error={errors[`net-${from}`]}
              help={t("help.backups.restoreNetwork")}
            >
              {(a11y) => (
                <NativeSelect
                  id={`restore-net-${i}`}
                  className="w-full"
                  value={targetOf(from)}
                  onChange={(e) => setTargets({ ...targets, [from]: e.target.value })}
                  {...a11y}
                >
                  <NativeSelectOption value="">{t("backups.chooseNetwork")}</NativeSelectOption>
                  {(networks.data ?? []).map((n) => (
                    <NativeSelectOption key={n.id} value={n.name}>
                      {n.name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          ))}
        </fieldset>
      )}
      {!isolated && missingGroups.length > 0 && (
        <fieldset className="flex flex-col gap-2">
          <legend className="text-sm font-medium">{t("backups.securityGroupMap")}</legend>
          <p className="text-xs text-muted-foreground">{t("backups.securityGroupMapHint")}</p>
          {missingGroups.map((from, i) => (
            <Field
              key={from}
              id={`restore-sg-${i}`}
              label={t("backups.securityGroupFor", { name: from })}
              error={errors[`sg-${from}`]}
              help={t("help.backups.restoreSecurityGroup")}
            >
              {(a11y) => (
                <NativeSelect
                  id={`restore-sg-${i}`}
                  className="w-full"
                  value={groupTargets[from] ?? ""}
                  onChange={(e) => setGroupTargets({ ...groupTargets, [from]: e.target.value })}
                  {...a11y}
                >
                  <NativeSelectOption value="">
                    {t("backups.chooseSecurityGroup")}
                  </NativeSelectOption>
                  {(securityGroups.data ?? []).map((g) => (
                    <NativeSelectOption key={g.id} value={g.name}>
                      {g.name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              )}
            </Field>
          ))}
        </fieldset>
      )}
      {!isolated && canLive && (
        <div className="flex flex-col gap-1.5">
          <div className="flex items-center gap-2">
            <Switch
              id="restore-live"
              checked={live}
              aria-describedby="restore-live-hint"
              onCheckedChange={setLive}
            />
            <Label htmlFor="restore-live">{t("liveRestore.switch")}</Label>
          </div>
          <p id="restore-live-hint" className="text-xs text-muted-foreground">
            {t(live ? "liveRestore.switchOnHint" : "liveRestore.switchHint")}
          </p>
        </div>
      )}
    </FormDialog>
  );
}

/** 풀 백업을 저장소로 옮기기(convert)·저장소 백업을 다른 저장소로 복사(copy, 계획 68 §12.2·§12.5). 원본은 그대로 남는다. */
function StoreTargetDialog({
  backup,
  kind,
  stores,
  returnFocus,
  onClose,
}: {
  backup: Backup;
  kind: "convert" | "copy";
  stores: BackupStore[];
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const [store, setStore] = useState(stores[0]?.name ?? "");

  async function submit() {
    const params = { params: { path: { key: backup.id } }, body: { store } };
    const task = await call(
      kind === "convert"
        ? api.POST("/backups/{key}/actions/convert", params)
        : api.POST("/backups/{key}/actions/copy", params),
    );
    trackTask(task, t(`tasks.op.backup-${kind}`, { target: backup.name, store }));
  }

  return (
    <FormDialog
      title={t(kind === "convert" ? "backups.convertNamed" : "backups.copyNamed", {
        name: backup.name,
      })}
      description={t(kind === "convert" ? "backups.convertDescription" : "backups.copyDescription")}
      submitLabel={t(kind === "convert" ? "backups.convert" : "backups.copy")}
      submitDisabled={store === ""}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <Field
        id="move-store"
        label={t("backups.store")}
        help={t(kind === "convert" ? "help.backups.convertStore" : "help.backups.copyStore")}
      >
        {(a11y) => (
          <NativeSelect
            id="move-store"
            className="w-full"
            value={store}
            onChange={(e) => setStore(e.target.value)}
            {...a11y}
          >
            {stores.map((s) => (
              <NativeSelectOption key={s.id} value={s.name}>
                {s.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
    </FormDialog>
  );
}

/**
 * 백업을 원격 클러스터의 백업 풀에 사본으로 보내는 대화상자. 저장소 백업은 원격의 백업 저장소로 보낸다(계획 68
 * §12.4 — 서버는 `pool` 칸을 원격 저장소 이름으로 읽는다). 열 때만 그린다.
 */
function ReplicateDialog({
  backup,
  returnFocus,
  onClose,
}: {
  backup: Backup;
  returnFocus: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const api = useApi();
  const { t } = useTranslation();
  const [target, setTarget] = useState<RemoteTarget>({ remote: "", pool: "" });
  const [errors, setErrors] = useState<{ remote?: string; pool?: string }>({});
  const toStore = backup.spec.store != null;
  // 보내는 저장소의 키 지문(평문이면 null) — 키가 다른 원격 저장소는 받지 않는다(리뷰 2 N2). 모르면 가리지 않는다.
  const perms = usePermissions();
  const source = useBackupStores(toStore && perms.reads("backup-store")).data?.find(
    (s) => s.name === backup.spec.store,
  );
  const fingerprint = source ? (source.spec.encryption?.fingerprint ?? null) : undefined;

  async function submit() {
    const found: { remote?: string; pool?: string } = {};
    if (target.remote === "") {
      found.remote = "backups.errors.remote";
    } else if (target.pool === "") {
      found.pool = toStore ? "backups.errors.store" : "backups.errors.pool";
    }
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    let task;
    try {
      task = await call(
        api.POST("/backups/{key}/actions/replicate", {
          params: { path: { key: backup.id } },
          body: target,
        }),
      );
    } catch (err) {
      // 복제의 backup_busy는 체인의 다른 백업 복제일 수도 있어 이 동작의 문구로 보인다.
      throw err instanceof ApiError
        ? new Error(codeMessage(t, err.code, err.message, "backups.replicateErrors"))
        : err;
    }
    trackTask(task, t("tasks.op.backup-replicate", { target: backup.name, remote: target.remote }));
  }

  return (
    <FormDialog
      title={t("backups.replicateNamed", { name: backup.name })}
      description={t(
        toStore ? "backups.replicateStoreDescription" : "backups.replicateDescription",
      )}
      submitLabel={t("backups.replicateSubmit")}
      returnFocus={returnFocus}
      onClose={onClose}
      onSubmit={submit}
    >
      <RemoteTargetFields
        id="replicate"
        label={t("backups.remote")}
        none={t("backups.chooseRemote")}
        help={t("help.backups.replicateRemote")}
        kind={toStore ? "store" : "pool"}
        fingerprint={fingerprint}
        value={target}
        errors={errors}
        onChange={setTarget}
      />
    </FormDialog>
  );
}
