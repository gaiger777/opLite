// "VM별 사용량"의 무중단 이중화 대기 VM 줄. VM은 하나지만 대기 VM도 자기 노드의 자원을 예약하므로(vCPU, 메모리의 2배, 디스크 사본)
// 그 노드에 정보로 보인다. 사용량은 활성 VM의 줄에만 있다.
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import type { StoragePool, Vm, Volume } from "@/api/types";
import { Badge } from "@/components/ui/badge";
import { TableCell, TableRow } from "@/components/ui/table";
import { formatBytes, formatMib } from "@/lib/format";
import { vmDisks } from "@/physical/disks";
import { ftCopyCells } from "@/vms/ft/copyRow";
import { ftCopyMib } from "@/vms/ft/model";
import { vcpus } from "@/vms/vcpus";

interface CopyProps {
  vm: Vm;
  /** 활성 노드 이름 */
  active: string;
  /** 대기 노드 이름("전체" 보기) — "노드별" 보기는 머리 줄이 말한다 */
  node?: string;
  volumes: readonly Volume[] | undefined;
  pools: readonly StoragePool[] | undefined;
}

/** 대기 노드가 예약하는 vCPU · 메모리와 디스크 사본의 크기(볼륨을 읽을 수 없으면 없다) */
function reserved(t: TFunction, { vm, volumes, pools }: CopyProps) {
  const ids = vm.status.ft?.replicas ?? [];
  const names = volumes?.filter((v) => ids.includes(v.id)).map((v) => v.name) ?? [];
  const disk = vmDisks(names, volumes, pools ?? []);
  return {
    size: t("home.allocShort", { vcpus: vcpus(vm), memory: formatMib(ftCopyMib(vm)) }),
    disk: disk?.provisioned
      ? t("home.diskAlloc", { size: formatBytes(disk.provisioned) })
      : undefined,
  };
}

function Name({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  return (
    <>
      <span aria-hidden className="size-2 shrink-0 rounded-full border border-success" />
      <Link
        to={`/vms/${encodeURIComponent(vm.name)}`}
        className="truncate font-medium underline-offset-4 hover:underline"
      >
        {vm.name}
      </Link>
      <Badge variant="outline" title={t("vms.ftList.about")}>
        {t("vms.ftList.secondary")}
      </Badge>
    </>
  );
}

function About({ vm, active }: Pick<CopyProps, "vm" | "active">) {
  const { t } = useTranslation();
  return (
    <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-xs break-keep">
      {ftCopyCells(t, vm).phase}
      <span>{t("home.ftCopy", { node: active })}</span>
    </span>
  );
}

export function FtCopyRow({ cols, ...props }: CopyProps & { /** 사용 열 수 */ cols: number }) {
  const { t } = useTranslation();
  const { size, disk } = reserved(t, props);
  return (
    <TableRow data-ft-copy="" className="h-14 text-muted-foreground">
      <TableCell className="py-1.5">
        <span className="flex min-w-0 items-center gap-1.5">
          <Name vm={props.vm} />
        </span>
        {props.node && <span className="block truncate pl-3.5 text-xs">{props.node}</span>}
      </TableCell>
      <TableCell className="py-1.5 text-xs leading-5 tabular-nums" title={t("vms.ftList.memory")}>
        <span className="block truncate">{size}</span>
        {disk && <span className="block truncate">{disk}</span>}
      </TableCell>
      <TableCell colSpan={cols} className="px-2 py-1.5">
        <About {...props} />
      </TableCell>
    </TableRow>
  );
}

/** 휴대폰·좁은 칸의 카드 */
export function FtCopyCard(props: CopyProps) {
  const { t } = useTranslation();
  const { size, disk } = reserved(t, props);
  return (
    <li
      data-ft-copy=""
      className="flex flex-col gap-2 border-t py-3 text-muted-foreground first:border-t-0"
    >
      <div className="flex flex-wrap items-center gap-x-2 gap-y-0.5">
        <Name vm={props.vm} />
        {props.node && <span className="text-xs">{props.node}</span>}
        <span className="ml-auto text-xs tabular-nums" title={t("vms.ftList.memory")}>
          {disk ? `${size} · ${disk}` : size}
        </span>
      </div>
      <About {...props} />
    </li>
  );
}
