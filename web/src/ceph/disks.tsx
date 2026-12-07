// 노드의 디스크(계획 56 — 노드 화면의 디스크 대화상자와 Ceph OSD 고르기가 함께 씀): 디스크 목록 읽기, 상태 글, 표.
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import type { NodeDisk } from "@/api/types";
import { diskChoice } from "@/ceph/ceph";
import { Badge } from "@/components/ui/badge";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { formatBytes } from "@/lib/format";

/** 노드의 디스크 목록(`GET /nodes/{key}/disks`). 노드에 묻는 것이라 다시 시도하지 않고 오류를 곧바로 보인다. */
export function useNodeDisks(node: string) {
  const api = useApi();
  return useQuery({
    queryKey: ["node-disks", node],
    queryFn: () => call(api.GET("/nodes/{key}/disks", { params: { path: { key: node } } })),
    enabled: node !== "",
    retry: false,
  });
}

/** 디스크 상태의 글: 쓸 수 있음, 지워야 함(이유들), 쓰는 중(이유) */
export function DiskStateText({ disk }: { disk: NodeDisk }) {
  const { t } = useTranslation();
  const choice = diskChoice(disk);
  return (
    <>
      <Badge
        variant={
          choice.kind === "available" ? "default" : choice.kind === "wipe" ? "secondary" : "outline"
        }
      >
        {t(`ceph.disk.${choice.kind}`)}
      </Badge>
      {choice.kind !== "available" && (
        <span className="ml-2 text-xs text-muted-foreground">
          {choice.kind === "wipe" ? choice.reasons.join(", ") : choice.reason}
        </span>
      )}
    </>
  );
}

/** 디스크 표 */
export function DiskTable({ disks, label }: { disks: NodeDisk[]; label: string }) {
  const { t } = useTranslation();
  if (disks.length === 0) {
    return <p className="text-sm text-muted-foreground">{t("ceph.disk.none")}</p>;
  }
  return (
    <Table aria-label={label}>
      <TableHeader>
        <TableRow>
          <TableHead>{t("ceph.disk.device")}</TableHead>
          <TableHead>{t("ceph.disk.size")}</TableHead>
          <TableHead>{t("ceph.disk.type")}</TableHead>
          <TableHead>{t("ceph.disk.model")}</TableHead>
          <TableHead>{t("common.state")}</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {disks.map((disk) => (
          <TableRow key={disk.path}>
            <TableCell className="font-mono text-xs">
              {disk.path}
              {disk.by_id && (
                <span className="block text-muted-foreground">
                  {disk.by_id.replace(/^\/dev\/disk\/by-id\//, "")}
                </span>
              )}
            </TableCell>
            <TableCell className="whitespace-nowrap">{formatBytes(disk.size_bytes)}</TableCell>
            <TableCell>{disk.rotational ? "HDD" : "SSD"}</TableCell>
            <TableCell>{[disk.model, disk.serial].filter(Boolean).join(" · ") || "—"}</TableCell>
            <TableCell>
              <DiskStateText disk={disk} />
            </TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );
}
