import { type ReactNode, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import { useTaskIndex } from "@/api/taskIndex";
import type { Vm } from "@/api/types";
import { useVmCan } from "@/auth/usePermissions";
import { PeekFacts } from "@/components/data-table/PeekFacts";
import { ACTION_ICONS } from "@/components/icons";
import { PinButton } from "@/components/PinButton";
import { Stamp } from "@/components/Stamp";
import { Button } from "@/components/ui/button";
import { SheetDescription, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { formatBytes, formatMib } from "@/lib/format";
import { availability, useVmActions } from "@/vms/actions";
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
import { folderPath, folderTree } from "@/folders/folders";
import { ftCopyNode, holdsFt } from "@/vms/ft/model";
import { haEnabled } from "@/vms/ha";
import { haProtection } from "@/vms/haList";
import { IpText } from "@/vms/IpText";
import { useVmActionHost } from "@/vms/actionHost";
import { VmPhaseBadge } from "@/vms/VmPhaseBadge";

/** VM 미리 보기(설계 §5.3): 요약, 주 동작(시작·정지·콘솔), 열기 */
export function VmPeek({ vm, nodeName }: { vm: Vm; nodeName(id?: string | null): string }) {
  const { t } = useTranslation();
  const can = useVmCan(vm);
  const host = useVmActionHost();
  const { run } = useVmActions();
  const vmTasks = useTaskIndex().get(vm.id) ?? [];
  const operate = can("vm.power");
  const href = `/vms/${encodeURIComponent(vm.name)}`;
  // 목록에서 접힌 열(주소·네트워크·디스크·OS·HA·만든 시각)도 여기서 본다(VM 목록 2차 — 줄 펼침을 없앴다)
  const guest = useGuestInfos([vm])(vm);
  const volumes = useList("volume");
  const sizes = useMemo(
    () => (volumes.data ? new Map(volumes.data.map((v) => [v.name, v.spec.size_bytes])) : null),
    [volumes.data],
  );
  const disks = disksOf(vm, sizes);
  const folders = useList("folder");
  const folder = useMemo(
    () => (vm.spec.folder ? folderPath(folderTree(folders.data, "vm"), vm.spec.folder) : null),
    [folders.data, vm.spec.folder],
  );
  const tags = tagsOf(vm);
  const os = osOf(vm, guest);
  const started = startedOf(vm);
  // 무중단 이중화: 활성·대기 노드, 짝이 돌지 않으면 그 상태
  const ftText = () => {
    const standby = ftCopyNode(vm);
    return standby
      ? t("vms.ftList.pair", {
          active: nodeName(vm.status.node ?? vm.spec.node),
          standby: nodeName(standby),
        })
      : t(`vms.ftList.state.${vm.status.ft?.state.kind ?? "none"}`);
  };
  const ok = (action: "start" | "stop" | "console") => availability(vm, action, vmTasks).ok;
  const Start = ACTION_ICONS.start;
  const Stop = ACTION_ICONS.stop;
  const Console = ACTION_ICONS.console;
  return (
    <>
      <SheetHeader>
        <div className="flex items-center gap-2 pr-8">
          <SheetTitle className="truncate">{vm.name}</SheetTitle>
          <PinButton resource={{ kind: "vm", id: vm.id, name: vm.name }} shortcut={false} />
        </div>
        <SheetDescription asChild>
          <div>
            <VmPhaseBadge vm={vm} />
          </div>
        </SheetDescription>
      </SheetHeader>
      <PeekFacts
        facts={[
          [t("common.node"), nodeName(vm.spec.node ?? vm.status.node)],
          [t("vms.vcpus"), (vm.spec.cpu.sockets ?? 1) * vm.spec.cpu.cores],
          [t("vms.memory"), formatMib(vm.spec.memory_mib)],
          [
            t("vms.disks"),
            t("vms.disksLine", {
              count: disks.count,
              size: disks.bytes === null ? "—" : formatBytes(disks.bytes),
            }),
          ],
          [t("vms.ip.header"), <IpList key="ip" facts={ipFacts(vm, guest)} />],
          [t("vms.network"), networksOf(vm).join(", ") || "—"],
          ...(os ? [[t("vms.os"), os] as [string, ReactNode]] : []),
          ...(folder ? [[t("folders.folder"), folder] as [string, ReactNode]] : []),
          ...(tags.length > 0 ? [[t("vms.tags"), tags.join(", ")] as [string, ReactNode]] : []),
          [
            t("vms.ha"),
            haProtection(vm) === "pending"
              ? t("vms.haList.pending")
              : haEnabled(vm.spec)
                ? t("vms.on")
                : t("vms.haOff"),
          ],
          ...(holdsFt(vm) ? [[t("vms.ftList.header"), ftText()] as [string, ReactNode]] : []),
          ...(started
            ? [[t("vms.started"), <Stamp key="started" time={started} />] as [string, ReactNode]]
            : []),
          [t("vms.created"), <Stamp key="created" time={createdOf(vm)} />],
        ]}
      />
      <div className="flex flex-wrap gap-2 p-4">
        {operate && ok("start") && (
          <Button variant="outline" size="sm" onClick={() => void run(vm, "start")}>
            <Start />
            {t("vms.action.start")}
          </Button>
        )}
        {operate && ok("stop") && (
          <Button variant="outline" size="sm" onClick={() => host.open({ vm, which: "stop" })}>
            <Stop />
            {t("vms.action.stop")}
          </Button>
        )}
        {can("vm.console") && ok("console") && (
          <Button variant="outline" size="sm" asChild>
            <Link to={`${href}/console`} target="_blank">
              <Console />
              {t("vms.action.console")}
            </Link>
          </Button>
        )}
        <Button size="sm" asChild>
          <Link to={href}>{t("table.open")}</Link>
        </Button>
      </div>
    </>
  );
}

/** 서랍에서는 주소를 모두 늘어놓는다(모르면 까닭과 풀이) */
function IpList({ facts }: { facts: IpFacts }) {
  return facts.addresses.length > 0 ? (
    <span className="font-mono text-xs">{facts.addresses.join(", ")}</span>
  ) : (
    <IpText facts={facts} />
  );
}
