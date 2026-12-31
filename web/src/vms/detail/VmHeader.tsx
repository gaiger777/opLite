import { ChevronDown } from "lucide-react";
import { lazy, type RefObject, Suspense, useId, useMemo, useRef } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";

import { useList } from "@/api/live";
import { useTaskIndex } from "@/api/taskIndex";
import type { Vm } from "@/api/types";
import { usePermissions, useVmCan } from "@/auth/usePermissions";
import { useVisit } from "@/components/PinButton";
import { ReasonButton, ReasonList, ReasonMenuItem } from "@/components/Reason";
import { ResourceHeader } from "@/components/ResourceHeader";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { TerraformChip, useConfigMenu } from "@/declarative/ConfigMenu";
import { diagnoseHref } from "@/diagnose/link";
import { LockChip } from "@/encryption/LockChip";
import { exportReason } from "@/exports/exports";
import { folderLabel, folderTree } from "@/folders/folders";
import { AskAiMenuItem } from "@/layout/assistantEntry";
import { KubernetesChip } from "@/kubernetes/chip";
import { formatMib } from "@/lib/format";
import { describeProgress } from "@/tasks/tasks";
import { isTemplate } from "@/templates/templates";
import { useVmActionHost } from "@/vms/actionHost";
import { useVmAddresses } from "@/vms/addresses";
import {
  availability,
  isStopped,
  moveAvailability,
  useVmActions,
  type VmAction,
  type VmOperation,
} from "@/vms/actions";
import { techLabel } from "@/vms/confidential";
import { strongContainer } from "@/vms/container";
import { ftItem, holdsFt } from "@/vms/ft/model";
import { haEnabled } from "@/vms/ha";
import { haProtection } from "@/vms/haList";
import { needsRestart } from "@/vms/hotplug";
import { fleetReady } from "@/vms/migrate";
import { useEncryptItem, useTemplateReasons, type VmDialog } from "@/vms/VmMenu";
import { VmPhaseBadge } from "@/vms/VmPhaseBadge";

// 다른 클러스터로 옮기는 중·받는 중의 단계 줄(계획 90-9): 그때만 부품과 문구(`fleet/i18n`)를 받는다.
const FleetMoveStatus = lazy(() =>
  Promise.all([
    import("@/fleet/FleetMoveProgress"),
    import("@/fleet/strings").then((m) => m.loadFleetStrings()),
  ]).then(([m]) => ({ default: m.FleetMoveStatus })),
);

/** 전원 단추 옆 화살표 메뉴의 동작 */
const SECONDARY: readonly VmAction[] = ["reboot", "force-stop"];

/**
 * VM 상세의 머리(계획 85-2 틀 T2): 이름·상태 칩, 사실 한 줄(노드 · vCPU · 메모리 · 주소 · 폴더 — 탭마다 되풀이하던 요약 카드 넉 장
 * 대신), 상태에 따라 하나만 강조한 주 동작(돌면 콘솔, 멈췄으면 시작), 시작/정지 한 단추 + 화살표 메뉴(재시작·강제 정지),
 * 마이그레이션, 케밥(편집·복제·템플릿·내보내기·변경 기록·YAML·원본·삭제). 정지·재시작·강제 정지·삭제는 확인을 받는다.
 */
export function VmHeader({ vm, onRaw }: { vm: Vm; onRaw(): void }) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const navigate = useNavigate();
  const nodes = useList("node");
  const folders = useList("folder");
  const tree = useMemo(() => folderTree(folders.data, "vm"), [folders.data]);
  const vmTasks = useTaskIndex().get(vm.id) ?? [];
  const hint = useId();
  const { run } = useVmActions();
  const host = useVmActionHost();
  // 케밥에서 연 대화상자가 닫히면 케밥 단추로 포커스를 돌린다.
  const kebab = useRef<HTMLButtonElement>(null);
  const powerButton = useRef<HTMLButtonElement>(null);
  const powerMore = useRef<HTMLButtonElement>(null);
  const config = useConfigMenu({ kind: "vm", id: vm.id, name: vm.name });
  const setConfirm = (which: VmDialog) =>
    host.open({ vm, which, returnFocus: kebab, afterRemove: () => void navigate("/vms") });
  const template = isTemplate(vm);
  useVisit({ kind: "vm", id: vm.id, name: vm.name });
  const { convert, revert } = useTemplateReasons(vm);
  const migration = vm.status.migration;
  // 옮기는 중이면 QEMU가 도는 원본(확정하며 spec.node가 먼저 대상이 될 수 있다). 아니면 고정한 노드가
  // 있으면 그 노드, 없으면 스케줄러가 놓은 노드
  const nodeId = (migration ? vm.status.node : null) ?? vm.spec.node ?? vm.status.node;
  const node = nodes.data?.find((n) => n.id === nodeId);
  // 옮기는 중이면 옮겨 갈 노드(지금 노드면 보이지 않는다)
  const target =
    migration && migration.node !== nodeId
      ? nodes.data?.find((n) => n.id === migration.node)
      : undefined;
  // 옮기는 중이면 그 마이그레이션 Task의 진행률(디스크 복사, 메모리)
  const migrationTask = migration && vmTasks.find((task) => task.id === migration.task);
  const progress = migrationTask ? describeProgress(migrationTask, t) : null;
  // 이 VM의 권한(폴더·객체 grant). 없는 동작은 숨긴다.
  const can = useVmCan(vm);
  // 다른 클러스터로 옮기기(계획 90-9): 이 VM의 `vm.fleet_move`와 이 클러스터의 기능. 꺼진 VM도 옮길 수 있다(꺼서 옮기기).
  const fleetMove = can("vm.fleet_move") && fleetReady(nodes.data);
  // 옮기기는 대상 노드를 골라야 한다: 노드를 읽지 못하면(루트 `cluster.read` 없음) 보이지 않는다.
  const migrate = (can("vm.migrate") && perms.reads("node")) || fleetMove;
  const operate = can("vm.power");
  const write = can("vm.config");
  // Task 목록을 아직 모르면 Task 때문에는 막지 않는다(서버에 맡긴다). 옮기기는 이 클러스터 안에서 라이브든 콜드든
  // 되면 연다(대화상자가 방식을 고른다). 멈춘 VM도 다른 클러스터로는 옮길 수 있다.
  const reasonOf = (action: VmOperation) => {
    const able =
      action === "migrate" ? moveAvailability(vm, vmTasks) : availability(vm, action, vmTasks);
    if (!able.ok && action === "migrate" && fleetMove && able.reason === "vms.reason.stopped") {
      return null;
    }
    return able.ok ? null : able.reason;
  };
  const consoleReason = reasonOf("console");
  // 짝 동작(시작/정지)은 한 단추다: 멈춘 VM은 "시작", 아니면 "정지" — 나머지 전원 동작은 옆 화살표 메뉴에.
  const power: VmAction = isStopped(vm) ? "start" : "stop";
  const powerReason = reasonOf(power);
  // 강조(파랑)는 상태에 따라 하나만: 멈췄으면 시작, 돌고 있으면 콘솔
  const primary =
    operate && power === "start" && !powerReason
      ? "power"
      : can("vm.console") && !consoleReason
        ? "console"
        : null;
  // 보이는 버튼의 막힌 이유만 모은다(메뉴 항목은 항목 옆에 이유를 보인다).
  const reasons = [
    ...(operate ? [powerReason] : []),
    ...(can("vm.console") ? [consoleReason] : []),
    ...(migrate ? [reasonOf("migrate")] : []),
  ];
  // 정지·재시작·강제 정지는 확인을 받는다(게스트의 일을 끊는다). 시작은 바로 한다.
  const doPower = (action: VmAction, from: RefObject<HTMLElement | null>) =>
    action === "start"
      ? void run(vm, "start")
      : host.open({ vm, which: action, returnFocus: from });
  const ips = useVmAddresses()(vm);
  const vcpus = (vm.spec.cpu.sockets ?? 1) * vm.spec.cpu.cores;
  const exportable = can("vm.export");
  const encryptItem = useEncryptItem(vm);
  const ft = ftItem(vm, nodes.data);
  // 설정 기록·YAML 내보내기(계획 73)·원본 보기는 VM을 읽을 수 있으면 늘 있으므로 케밥도 늘 있다.
  const menu = (
    <>
      {write && (
        <DropdownMenuItem
          onSelect={() => void navigate(`/vms/${encodeURIComponent(vm.name)}/edit`)}
        >
          {t("vms.action.edit")}
        </DropdownMenuItem>
      )}
      {can("vm.clone") && perms.anywhere("vm.create") && (
        <ReasonMenuItem
          reason={holdsFt(vm) ? "vms.reason.ft" : null}
          onSelect={() => setConfirm(template ? "deploy" : "clone")}
        >
          {template ? t("templates.deploy") : t("vms.action.clone")}
        </ReasonMenuItem>
      )}
      {write && (
        <ReasonMenuItem
          reason={template ? revert : convert}
          onSelect={() => setConfirm(template ? "untemplate" : "template")}
        >
          {template ? t("templates.revert") : t("templates.convert")}
        </ReasonMenuItem>
      )}
      {write && encryptItem && (
        <ReasonMenuItem reason={encryptItem.reason} onSelect={() => setConfirm(encryptItem.which)}>
          {t(`encryption.${encryptItem.which}`)}
        </ReasonMenuItem>
      )}
      {write && ft && (
        <DropdownMenuItem onSelect={() => setConfirm(ft)}>{t(`vms.action.${ft}`)}</DropdownMenuItem>
      )}
      {/* OVA로 내보내기(계획 72): 꺼진 VM(템플릿도), 그 VM의 vm.export. 대화상자는 내보내기 보기가 연다(진행과
          내려받기가 거기 있다 — 이 메뉴가 내보내기 조각을 읽지 않아 첫 화면 묶음이 커지지 않는다). */}
      {exportable && (
        <ReasonMenuItem
          reason={exportReason(vm)}
          onSelect={() => void navigate(`/vm-exports?export=${encodeURIComponent(vm.name)}`)}
        >
          {t("vms.action.export")}
        </ReasonMenuItem>
      )}
      {/* 원인 찾기(계획 138-3) — VM을 볼 수 있으면 늘 */}
      <DropdownMenuItem onSelect={() => void navigate(diagnoseHref("vm", vm.id))}>
        {t("diagnoseEntry.open")}
      </DropdownMenuItem>
      {config.items}
      <DropdownMenuItem onSelect={onRaw}>{t("vms.raw.open")}</DropdownMenuItem>
      {/* 이 VM을 맥락으로 AI 도우미를 연다(계획 84) — `assistant.use`가 없으면 없다 */}
      <AskAiMenuItem context={{ kind: "vm", name: vm.name }} />
      {can("vm.delete") && (
        <>
          <DropdownMenuSeparator />
          <ReasonMenuItem
            variant="destructive"
            reason={reasonOf("delete")}
            onSelect={() => setConfirm("delete")}
          >
            {t("vms.action.delete")}
          </ReasonMenuItem>
        </>
      )}
    </>
  );
  return (
    <ResourceHeader
      name={vm.name}
      pin={{ kind: "vm", id: vm.id, name: vm.name }}
      status={
        <>
          <VmPhaseBadge vm={vm} />
          {haEnabled(vm.spec) &&
            (haProtection(vm) === "pending" ? (
              <Badge variant="outline" title={t("vms.haList.pendingTitle")}>
                {t("vms.haPending")}
              </Badge>
            ) : (
              <Badge variant="outline">{t("vms.ha")}</Badge>
            ))}
          {template && <Badge variant="secondary">{t("vms.template")}</Badge>}
          <LockChip item={vm} />
          {vm.spec.hardened && (
            <Badge variant="outline" title={t("vms.hardenedTitle")}>
              {t("vms.hardened")}
            </Badge>
          )}
          {vm.spec.appliance && (
            <Badge variant="outline" title={t("vms.lbProxyTitle")}>
              {t("vms.lbProxy")}
            </Badge>
          )}
          {vm.spec.container && (
            <Badge
              variant="outline"
              title={t(strongContainer(vm) ? "vms.containerStrongTitle" : "vms.containerTitle")}
            >
              {t(strongContainer(vm) ? "vms.containerStrong" : "vms.container")}
            </Badge>
          )}
          {vm.spec.confidential && (
            <Badge variant="outline" title={t("vms.confidentialTitle")}>
              {t("vms.confidential", { tech: techLabel(vm.spec.confidential) })}
            </Badge>
          )}
          {/* 실행 중에 적용하지 못한 하드웨어 변경이 있다. */}
          {needsRestart(vm) && <Badge variant="secondary">{t("vms.restartNeeded")}</Badge>}
          <TerraformChip labels={vm.labels} />
          <KubernetesChip labels={vm.labels} />
        </>
      }
      meta={
        vm.status.fleet_move || vm.status.incoming ? (
          <Suspense fallback={null}>
            <FleetMoveStatus vm={vm} />
          </Suspense>
        ) : (
          (target || progress) && (
            <>
              {target && node && (
                <span>{t("vms.migratingTo", { from: node.name, to: target.name })}</span>
              )}
              {progress && <span className="ml-2">{progress}</span>}
            </>
          )
        )
      }
      facts={[
        { label: t("common.node"), value: node?.name },
        { label: t("vms.vcpus"), value: t("vms.facts.vcpus", { count: vcpus }) },
        { label: t("vms.memory"), value: formatMib(vm.spec.memory_mib) },
        {
          label: t("table.addresses"),
          value: ips.length > 0 && <span className="font-mono text-[13px]">{ips.join(", ")}</span>,
        },
        {
          label: t("folders.folder"),
          value: tree.folders.length > 0 && folderLabel(t, tree, vm.spec.folder),
          showLabel: true,
        },
      ]}
      actions={
        (operate || can("vm.console") || migrate) && (
          <>
            {/* 막혀도 같은 링크로 두어 상태가 바뀔 때 포커스를 잃지 않는다. 막히면 눌러도 열리지 않는다. */}
            {can("vm.console") && (
              <ReasonButton
                variant={primary === "console" ? "default" : "outline"}
                size="sm"
                reason={consoleReason}
                reasons={hint}
                asChild
              >
                <Link to={`/vms/${encodeURIComponent(vm.name)}/console`} target="_blank">
                  {t("vms.openConsole")}
                </Link>
              </ReasonButton>
            )}
            {operate && (
              <div role="group" aria-label={t("vms.powerGroup")} className="flex">
                <ReasonButton
                  ref={powerButton}
                  variant={primary === "power" ? "default" : "outline"}
                  size="sm"
                  className="rounded-r-none"
                  reason={powerReason}
                  reasons={hint}
                  onClick={() => doPower(power, powerButton)}
                >
                  {t(`vms.action.${power}`)}
                </ReasonButton>
                <DropdownMenu modal={false}>
                  <DropdownMenuTrigger asChild>
                    <Button
                      ref={powerMore}
                      variant={primary === "power" ? "default" : "outline"}
                      size="icon-sm"
                      className="rounded-l-none border-l-0"
                      aria-label={t("vms.powerMore")}
                    >
                      <ChevronDown />
                    </Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    {SECONDARY.map((action) => (
                      <ReasonMenuItem
                        key={action}
                        reason={reasonOf(action)}
                        onSelect={() => doPower(action, powerMore)}
                      >
                        {t(`vms.action.${action}`)}
                      </ReasonMenuItem>
                    ))}
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
            )}
            {migrate && (
              <ReasonButton
                variant="outline"
                size="sm"
                reason={reasonOf("migrate")}
                reasons={hint}
                onClick={() => setConfirm("migrate")}
              >
                {t("vms.action.migrate")}
              </ReasonButton>
            )}
          </>
        )
      }
      menu={menu}
      menuRef={kebab}
    >
      <ReasonList base={hint} reasons={reasons} className="basis-full" />
      {config.host}
    </ResourceHeader>
  );
}
