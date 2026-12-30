// Ceph 수명 관리(계획 130-2): OSD 빼기·디스크 바꾸기, 모니터·매니저 빼기 — 행 동작(⋯)과 확인 대화상자. 모두 이름을
// 다시 쳐서 확인하고, 서버가 안전 확인(정족수·사본 둘 곳)을 한 뒤 Task로 돈다.
import { useQueryClient } from "@tanstack/react-query";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import type { NodeDisk, OsdReport } from "@/api/types";
import { CEPH_KEY, diskChoice } from "@/ceph/ceph";
import { useNodeDisks } from "@/ceph/disks";
import { ConfirmDialog } from "@/components/ConfirmDialog";
import { RowActions, useOpener } from "@/components/RowActions";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { formatBytes } from "@/lib/format";
import { trackTask } from "@/tasks/tasks";

/** OSD 행의 동작: 디스크 바꾸기, 빼기(빨강). OSD의 노드를 모르면(Orbivisor 노드가 아닌 호스트) 막고 까닭을 보인다. */
export function OsdActions({ osd }: { osd: OsdReport }) {
  const { t } = useTranslation();
  const opener = useOpener();
  const [open, setOpen] = useState<"remove" | "replace" | null>(null);
  const name = `osd.${osd.id}`;
  const reason = osd.node ? null : t("ceph.osd.noNode", { host: osd.host });
  return (
    <>
      <RowActions
        name={name}
        items={[
          {
            id: "replace",
            label: t("ceph.osd.replace"),
            reason,
            onSelect: (el) => opener.from(el, () => setOpen("replace")),
          },
          {
            id: "remove",
            label: t("ceph.osd.remove"),
            reason,
            destructive: true,
            onSelect: (el) => opener.from(el, () => setOpen("remove")),
          },
        ]}
      />
      {osd.node && (
        <>
          <OsdRemoveDialog
            osd={osd}
            open={open === "remove"}
            onOpenChange={(o) => setOpen(o ? "remove" : null)}
            returnFocus={opener.ref}
          />
          {open === "replace" && (
            <OsdReplaceDialog
              osd={osd}
              node={osd.node}
              onClose={() => setOpen(null)}
              returnFocus={opener.ref}
            />
          )}
        </>
      )}
    </>
  );
}

function OsdRemoveDialog({
  osd,
  open,
  onOpenChange,
  returnFocus,
}: {
  osd: OsdReport;
  open: boolean;
  onOpenChange(open: boolean): void;
  returnFocus: React.RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [zap, setZap] = useState(false);
  const zapId = useId();
  const name = `osd.${osd.id}`;
  return (
    <ConfirmDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t("ceph.osd.removeTitle", { name })}
      description={t("ceph.osd.removeText", { node: osd.node })}
      confirmLabel={t("ceph.osd.remove")}
      typeToConfirm={name}
      returnFocus={returnFocus}
      onConfirm={async () => {
        const task = await call(
          api.POST("/ceph/osds/{id}/remove", {
            params: { path: { id: osd.id } },
            body: { zap },
          }),
        );
        trackTask(task, t("tasks.op.ceph-osd-remove", { node: osd.node, osd: osd.id }));
        await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
      }}
    >
      <div className="flex items-center gap-2">
        <Checkbox id={zapId} checked={zap} onCheckedChange={(v) => setZap(v === true)} />
        <Label htmlFor={zapId}>{t("ceph.osd.zap")}</Label>
      </div>
    </ConfirmDialog>
  );
}

function OsdReplaceDialog({
  osd,
  node,
  onClose,
  returnFocus,
}: {
  osd: OsdReport;
  node: string;
  onClose(): void;
  returnFocus: React.RefObject<HTMLElement | null>;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const disks = useNodeDisks(node);
  const usable = (disks.data ?? []).filter((d) => diskChoice(d).kind !== "blocked");
  const [path, setPath] = useState("");
  const picked: NodeDisk | undefined = usable.find((d) => d.path === path) ?? usable[0];
  const wipe = picked !== undefined && diskChoice(picked).kind === "wipe";
  const selectId = useId();
  const name = `osd.${osd.id}`;
  return (
    <ConfirmDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("ceph.osd.replaceTitle", { name })}
      description={t("ceph.osd.replaceText", { node })}
      confirmLabel={t("ceph.osd.replace")}
      typeToConfirm={name}
      confirmDisabled={!picked}
      returnFocus={returnFocus}
      onConfirm={async () => {
        if (!picked) {
          return;
        }
        const device = picked.by_id ?? picked.path;
        const task = await call(
          api.POST("/ceph/osds/{id}/replace", {
            params: { path: { id: osd.id } },
            body: { device, wipe },
          }),
        );
        trackTask(task, t("tasks.op.ceph-osd-replace", { node, osd: osd.id, device: picked.path }));
        await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
      }}
    >
      <Label htmlFor={selectId}>{t("ceph.osd.newDisk")}</Label>
      {disks.isPending ? (
        <p className="text-sm text-muted-foreground">{t("common.loading")}</p>
      ) : usable.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("ceph.osd.noFreeDisk", { node })}</p>
      ) : (
        <NativeSelect
          id={selectId}
          value={picked?.path ?? ""}
          onChange={(e) => setPath(e.target.value)}
        >
          {usable.map((d) => (
            <NativeSelectOption key={d.path} value={d.path}>
              {`${d.path} · ${formatBytes(d.size_bytes)}${d.model ? ` · ${d.model}` : ""}`}
            </NativeSelectOption>
          ))}
        </NativeSelect>
      )}
      {wipe && <p className="text-sm text-warning-fg">{t("ceph.osd.replaceWipe")}</p>}
    </ConfirmDialog>
  );
}

/** 모니터·매니저 행의 동작: 빼기(빨강). 서버가 정족수·마지막 데몬을 확인한다(`force`는 마지막 매니저·셋 아래 모니터). */
export function DaemonActions({
  kind,
  node,
  count,
}: {
  kind: "mon" | "mgr" | "mds";
  /** 노드 이름 */
  node: string;
  /** 지금 데몬 수 */
  count: number;
}) {
  const { t } = useTranslation();
  const opener = useOpener();
  const queryClient = useQueryClient();
  const [open, setOpen] = useState(false);
  // 마지막 모니터와 파일 시스템의 마지막 MDS는 서버도 빼지 않는다. 셋에서 둘로(모니터)·마지막 매니저·마지막 standby(MDS)는 대화상자에서
  // 한 번 더 알리고 force로 보낸다.
  const reason = kind !== "mgr" && count <= 1 ? t(`ceph.${kind}.lastOne`) : null;
  const force = count === { mon: 3, mgr: 1, mds: 2 }[kind];
  return (
    <>
      <RowActions
        name={node}
        items={[
          {
            id: "remove",
            label: t(`ceph.${kind}.remove`),
            reason,
            destructive: true,
            onSelect: (el) => opener.from(el, () => setOpen(true)),
          },
        ]}
      />
      <ConfirmDialog
        open={open}
        onOpenChange={setOpen}
        title={t(`ceph.${kind}.removeTitle`, { node })}
        description={t(`ceph.${kind}.removeText`, { node })}
        impact={force ? [t(`ceph.${kind}.forceWarning`)] : undefined}
        confirmLabel={t(`ceph.${kind}.remove`)}
        typeToConfirm={node}
        returnFocus={opener.ref}
        onConfirm={async () => {
          const params = { path: { node }, query: { force } };
          const task = await call(
            kind === "mon"
              ? api.DELETE("/ceph/mons/{node}", { params })
              : kind === "mgr"
                ? api.DELETE("/ceph/mgrs/{node}", { params })
                : api.DELETE("/ceph/mds/{node}", { params }),
          );
          trackTask(task, t(`tasks.op.ceph-${kind}-remove`, { node }));
          await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        }}
      />
    </>
  );
}

/**
 * 화면 머리의 "차례로 다시 시작"(계획 130-3): Ceph 데몬을 한 노드씩 다시 켠다(모니터 → 매니저 → OSD → MDS, OSD 노드는 noout을 걸고
 * PG가 모두 active+clean이 될 때까지). 꾸러미도 새 판으로 올릴 수 있다.
 */
export function CephRestartButton() {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [open, setOpen] = useState(false);
  const [upgrade, setUpgrade] = useState(false);
  const upgradeId = useId();
  return (
    <>
      <Button variant="outline" onClick={() => setOpen(true)}>
        {t("ceph.restart.button")}
      </Button>
      <ConfirmDialog
        open={open}
        onOpenChange={(v) => {
          setOpen(v);
          if (!v) setUpgrade(false);
        }}
        title={t("ceph.restart.title")}
        description={t("ceph.restart.text")}
        confirmLabel={t(upgrade ? "ceph.restart.confirmUpgrade" : "ceph.restart.confirm")}
        onConfirm={async () => {
          const task = await call(api.POST("/ceph/restart", { body: { upgrade } }));
          trackTask(task, t(upgrade ? "ceph.restart.taskUpgrade" : "ceph.restart.task"));
          await queryClient.invalidateQueries({ queryKey: CEPH_KEY });
        }}
      >
        <div className="flex items-start gap-2">
          <Checkbox
            id={upgradeId}
            checked={upgrade}
            onCheckedChange={(v) => setUpgrade(v === true)}
          />
          <Label htmlFor={upgradeId} className="leading-snug">
            {t("ceph.restart.upgrade")}
          </Label>
        </div>
      </ConfirmDialog>
    </>
  );
}
