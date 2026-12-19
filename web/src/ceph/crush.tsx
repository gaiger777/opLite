// "랙 배치"(계획 131-2): CRUSH 호스트마다 지금 자리와 노드 레이블 room·row·rack이 원하는 자리. 레이블을 쓰지 않으면(자리도
// 까닭도 없으면) 보이지 않는다. admin은 "레이블대로 맞추기"로 호스트를 옮긴다(까닭이 있거나 옮길 것이 없으면 막힘).
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { CephCrushPlace } from "@/api/types";
import { CEPH_KEY, CEPH_REFRESH_MS } from "@/ceph/ceph";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { trackTask } from "@/tasks/tasks";

export const CRUSH_KEY = ["ceph", "crush"] as const;

/** 자리 한 줄: `hall / r1`(비면 "기본") */
export function placeText(p: CephCrushPlace, none: string): string {
  const parts = [p.room, p.row, p.rack].filter((x): x is string => !!x);
  return parts.length > 0 ? parts.join(" / ") : none;
}

export function CrushSection({ admin }: { admin: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [open, setOpen] = useState(false);
  const crush = useQuery({
    queryKey: CRUSH_KEY,
    queryFn: () => call(api.GET("/ceph/crush")),
    refetchInterval: CEPH_REFRESH_MS,
    retry: false,
  });
  const view = crush.data;
  if (!view) {
    return null;
  }
  const empty = (p: CephCrushPlace) => !p.room && !p.row && !p.rack;
  const used = view.problems.length > 0 || view.hosts.some((h) => !empty(h.now) || !empty(h.want));
  if (!used) {
    return null;
  }
  const moves = view.hosts.filter((h) => h.moves).length;
  const none = t("ceph.crush.root");
  return (
    <section className="flex flex-col gap-2">
      <div className="flex items-center justify-between gap-2">
        <h2 id="ceph-crush" className="font-medium">
          {t("ceph.crush.title")}
        </h2>
        {admin && (
          <Button
            variant="outline"
            size="sm"
            disabled={moves === 0 || view.problems.length > 0}
            onClick={() => setOpen(true)}
          >
            {t("ceph.crush.apply")}
          </Button>
        )}
      </div>
      {view.problems.length > 0 && (
        <ul aria-label={t("ceph.crush.problems")} className="flex flex-col gap-1 text-sm">
          {view.problems.map((p) => (
            <li key={p} className="text-warning-fg">
              {p}
            </li>
          ))}
        </ul>
      )}
      <Table aria-labelledby="ceph-crush">
        <TableHeader>
          <TableRow>
            <TableHead>{t("ceph.crush.node")}</TableHead>
            <TableHead>{t("ceph.crush.now")}</TableHead>
            <TableHead>{t("ceph.crush.want")}</TableHead>
            <TableHead>{t("ceph.crush.state")}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {view.hosts.map((h) => (
            <TableRow key={h.host}>
              <TableCell>{h.node ?? h.host}</TableCell>
              <TableCell>{placeText(h.now, none)}</TableCell>
              <TableCell>{h.node ? placeText(h.want, none) : "—"}</TableCell>
              <TableCell>
                {h.moves ? (
                  <Badge variant="secondary">{t("ceph.crush.moves")}</Badge>
                ) : (
                  t("ceph.crush.same")
                )}
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      <ConfirmDialog
        open={open}
        onOpenChange={setOpen}
        title={t("ceph.crush.applyTitle")}
        description={t("ceph.crush.applyText", { n: moves })}
        confirmLabel={t("ceph.crush.apply")}
        onConfirm={async () => {
          const task = await call(api.POST("/ceph/crush"));
          trackTask(task, t("tasks.op.ceph-crush-sync"));
          await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        }}
      />
    </section>
  );
}
