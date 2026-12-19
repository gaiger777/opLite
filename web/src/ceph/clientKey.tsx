// Ceph 화면의 "클라이언트 키" 칸(계획 131-3): 노드가 RBD 풀에 붙는 이름(세대마다 새 이름 — client.orbivisor → client.orbivisor-1
// → …)과 지우지 않은 옛 이름. admin은 "키 바꾸기"(새 이름·키로 — 켜진 VM은 옛 이름으로 그대로 돈다)와 "옛 키 지우기"(옛 이름으로
// 붙은 세션이 없을 때만 — 있으면 그 Task가 실패한다)를 한다. 키 자체는 서버가 주지 않는다.
import { useQueryClient } from "@tanstack/react-query";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { CephView } from "@/api/types";
import { CEPH_KEY } from "@/ceph/ceph";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { trackTask } from "@/tasks/tasks";

export function ClientKey({ ceph, admin }: { ceph: CephView; admin: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [open, setOpen] = useState<"rotate" | "revoke" | null>(null);
  const [force, setForce] = useState(false);
  const forceId = useId();
  const client = ceph.client;
  const old = client.old.map((o) => `client.${o.id}`);
  const busy = ceph.tasks.length > 0;
  return (
    <div className="flex flex-col gap-1">
      <span className="font-mono text-xs">{`client.${client.id}`}</span>
      {client.rotating && (
        <span className="text-xs text-muted-foreground">{t("ceph.key.rotating")}</span>
      )}
      {old.length > 0 && (
        <span className="text-xs text-warning-fg">
          {t("ceph.key.old", { names: old.join(", ") })}
        </span>
      )}
      {admin && (
        <div className="flex flex-wrap gap-2">
          <Button variant="outline" size="sm" disabled={busy} onClick={() => setOpen("rotate")}>
            {t("ceph.key.rotate")}
          </Button>
          {old.length > 0 && (
            <Button variant="outline" size="sm" disabled={busy} onClick={() => setOpen("revoke")}>
              {t("ceph.key.revoke")}
            </Button>
          )}
        </div>
      )}
      <ConfirmDialog
        open={open === "rotate"}
        onOpenChange={(v) => !v && setOpen(null)}
        title={t("ceph.key.rotateTitle")}
        description={t("ceph.key.rotateText")}
        confirmLabel={t("ceph.key.rotate")}
        onConfirm={async () => {
          const task = await call(api.POST("/ceph/keys/rotate"));
          trackTask(task, t("tasks.op.ceph-key-rotate"));
          await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        }}
      />
      <ConfirmDialog
        open={open === "revoke"}
        onOpenChange={(v) => {
          if (!v) {
            setOpen(null);
            setForce(false);
          }
        }}
        title={t("ceph.key.revokeTitle")}
        description={t("ceph.key.revokeText", { names: old.join(", ") })}
        confirmLabel={t("ceph.key.revoke")}
        onConfirm={async () => {
          const task = await call(api.POST("/ceph/keys/revoke", { body: { force } }));
          trackTask(task, t("tasks.op.ceph-key-revoke"));
          await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        }}
      >
        <div className="flex items-start gap-2">
          <Checkbox id={forceId} checked={force} onCheckedChange={(v) => setForce(v === true)} />
          <Label htmlFor={forceId} className="leading-snug">
            {t("ceph.key.force")}
          </Label>
        </div>
      </ConfirmDialog>
    </div>
  );
}
