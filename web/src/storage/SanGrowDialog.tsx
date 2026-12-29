// 공유 LVM 풀의 용량 늘리기(계획 189): 열면 모든 노드가 LUN을 다시 읽고, 배열에서 키운 만큼 늘리거나 빈 LUN 하나를 더한다.
// 비어 있지 않은 LUN은 고를 것에 없고, 풀이 준비된 온라인 노드 모두에 보이지 않는 LUN은 고르지 못한다(서버도 거절한다).
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import type { StoragePool } from "@/api/types";
import { FormDialog } from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";
import { formatBytes } from "@/lib/format";
import { poolNodes } from "@/storage/pools";
import { trackTask } from "@/tasks/tasks";

/** 고를 것: 커진 LUN 쓰기, 아니면 더할 LUN의 WWID */
const GROWN = "grown";

export function SanGrowDialog({ pool, onClose }: { pool: StoragePool; onClose(): void }) {
  const api = useApi();
  const { t } = useTranslation();
  const nodes = useList("node");
  const [picked, setPicked] = useState<string>();
  const scan = useQuery({
    queryKey: ["san-grow-scan", pool.id],
    queryFn: () => call(api.POST("/san/scan", { body: {} })),
    // 열 때마다 새로 훑는다. 창을 오가는 것만으로 모든 노드를 다시 훑지는 않는다.
    gcTime: 0,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  const users = poolNodes(pool, nodes.data ?? []).filter((n) => !n.offline);
  const uuid = users.find((n) => n.state?.shared_vg)?.state?.shared_vg?.uuid;
  const luns = scan.data?.luns ?? [];
  const grown = luns
    .filter((l) => l.content.kind === "shared_vg" && l.content.uuid === uuid)
    .reduce((sum, l) => sum + (l.growable_bytes ?? 0), 0);
  const options = [
    ...(grown > 0
      ? [{ id: GROWN, label: t("san.grow.grown"), hint: `+${formatBytes(grown)}`, blind: "" }]
      : []),
    ...luns
      .filter((l) => l.content.kind === "empty")
      .map((l) => ({
        id: l.wwid,
        label: t("san.grow.add", { lun: l.wwid }),
        hint: [`+${formatBytes(l.size_bytes)}`, l.product].filter(Boolean).join(" · "),
        blind: users
          .filter((n) => n.state?.ready && !l.nodes.includes(n.id))
          .map((n) => n.name)
          .join(", "),
      })),
  ];
  const chosen = options.find((o) => o.id === picked && !o.blind);

  async function submit() {
    if (!chosen) {
      return false;
    }
    const params = { path: { pool: pool.id } };
    if (chosen.id === GROWN) {
      const task = await call(api.POST("/san/volume-groups/{pool}/grow", { params }));
      trackTask(task, t("tasks.op.san-volume-group-grow", { target: pool.name }));
    } else {
      const body = { wwid: chosen.id };
      const task = await call(api.POST("/san/volume-groups/{pool}/luns", { params, body }));
      trackTask(task, t("tasks.op.san-volume-group-extend", { target: pool.name }));
    }
  }

  return (
    <FormDialog
      title={t("san.grow.dialogTitle", { name: pool.name })}
      description={t("san.grow.dialogDescription")}
      submitLabel={t("san.grow.button")}
      submitDisabled={!chosen || scan.isFetching}
      onClose={onClose}
      onSubmit={submit}
    >
      <div className="flex min-w-0 flex-col gap-3">
        {scan.isError && !scan.isFetching && (
          <p role="alert" className="text-sm text-destructive">
            {errorMessage(t, scan.error)}
          </p>
        )}
        {scan.data?.nodes
          .filter((n) => n.error)
          .map((n) => (
            <p key={n.id} className="text-xs break-words text-warning-fg">
              {n.name}: {n.error}
            </p>
          ))}
        {options.length > 0 && (
          <div
            role="radiogroup"
            aria-label={t("san.grow.dialogTitle", { name: pool.name })}
            className="flex flex-col gap-2"
          >
            {options.map((o) => (
              <label key={o.id} className="flex items-start gap-2 text-sm">
                <input
                  type="radio"
                  name="san-grow"
                  value={o.id}
                  checked={chosen?.id === o.id}
                  disabled={!!o.blind}
                  onChange={() => setPicked(o.id)}
                  className="mt-1"
                />
                <span className="flex min-w-0 flex-col">
                  <span className="font-medium break-all">{o.label}</span>
                  <span className="text-xs text-muted-foreground">{o.hint}</span>
                  {o.blind && (
                    <span className="text-xs text-warning-fg">
                      {t("san.scan.notAll", { nodes: o.blind })}
                    </span>
                  )}
                </span>
              </label>
            ))}
          </div>
        )}
        <p role="status" className="text-sm text-muted-foreground">
          {scan.isFetching
            ? t("san.scan.running")
            : scan.isSuccess && options.length === 0 && t("san.grow.none")}
        </p>
        <div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={scan.isFetching}
            onClick={() => void scan.refetch()}
          >
            {t("san.scan.again")}
          </Button>
        </div>
      </div>
    </FormDialog>
  );
}
