// 용량 화면의 GPU 풀 남은 자리(계획 94 설계 §9): 풀·프로필마다 지금 더 줄 수 있는 수. GPU를 알린 노드가 없으면 그리지도 묻지도 않는다.
import { useId } from "react";
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { useGpuPools } from "@/gpu/api";
import { hasGpus } from "@/gpu/use/gate";
import { profilesOf } from "@/gpu/use/model";

export function GpuRoom() {
  const { t } = useTranslation();
  const show = hasGpus(useList("node").data);
  const pools = useGpuPools(show);
  const id = useId();
  if (!show || !pools.data || pools.data.length === 0) {
    return null;
  }
  const rows = pools.data.flatMap((p) =>
    profilesOf(p)
      .filter((c) => c.total !== undefined)
      .map((c) => ({
        key: `${p.id}/${c.profile}`,
        pool: p.name,
        profile: c.profile || t("capacityPlan.gpu.whole"),
        free: Math.max((c.total ?? 0) - (c.used ?? 0), 0),
        total: c.total ?? 0,
      })),
  );
  return (
    <section className="flex flex-col gap-2">
      <h2 id={id} className="font-medium">
        {t("capacityPlan.gpu.title")}
      </h2>
      <Table aria-labelledby={id}>
        <TableHeader>
          <TableRow>
            <TableHead>{t("capacityPlan.gpu.pool")}</TableHead>
            <TableHead>{t("capacityPlan.gpu.profile")}</TableHead>
            <TableHead>{t("capacityPlan.gpu.free")}</TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>
          {rows.map((r) => (
            <TableRow key={r.key}>
              <TableCell className="font-medium">{r.pool}</TableCell>
              <TableCell>{r.profile}</TableCell>
              <TableCell className="tabular-nums">
                {t("capacityPlan.gpu.freeOf", { free: r.free, total: r.total })}
              </TableCell>
            </TableRow>
          ))}
        </TableBody>
      </Table>
      <p className="text-xs text-muted-foreground">{t("capacityPlan.gpu.method")}</p>
    </section>
  );
}
