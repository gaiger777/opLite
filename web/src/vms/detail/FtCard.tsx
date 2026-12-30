// VM 상세 개요의 "무중단 이중화" 카드(계획 177 설계 §10): 상태와 까닭, 두 노드, 진행률, 마지막 넘어감. 켤 수 없는 클러스터에서도 숨기지 않고
// 까닭을 보인다. 켜고 끄기는 VM ⋯ 메뉴에 있고, 여기에는 켜져 있을 때의 동작(잠시 풀기·다시 이중화·시험으로 넘기기)만 둔다.
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";

import { call, useApi } from "@/api/client";
import { useList } from "@/api/live";
import { useTaskIndex } from "@/api/taskIndex";
import type { Vm } from "@/api/types";
import { useVmCan } from "@/auth/usePermissions";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/i18n/errors";
import { stateHint } from "@/stateHints/stateHint";
import { describeProgress } from "@/tasks/tasks";
import { Row } from "@/vms/detail/facts";
import { FtDialog } from "@/vms/ft/FtDialog";
import { ftBlock, type FtStatus, holdsFt } from "@/vms/ft/model";

const TONE: Record<FtStatus["state"]["kind"], StatusTone> = {
  protected: "success",
  seeding: "info",
  paused: "warning",
  solo: "warning",
  unprotected: "warning",
};

export function FtCard({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  if (vm.spec.container || vm.spec.template) {
    return null;
  }
  return holdsFt(vm) ? (
    <On vm={vm} />
  ) : (
    <Section title={t("ft.title")} card>
      <Off />
    </Section>
  );
}

function Off() {
  const { t } = useTranslation();
  const block = ftBlock(useList("node").data);
  return (
    <div className="flex flex-col gap-1.5 text-[13px]">
      <div>
        <StatusChip tone="neutral">{t("ft.off")}</StatusChip>
      </div>
      <p className="text-muted-foreground">
        {!block
          ? t("ft.offHint")
          : block.why === "upgrading"
            ? t("ft.block.upgrading", { nodes: block.nodes.map((n) => n.name).join(", ") })
            : t("ft.block.nodes")}
      </p>
      {block?.why === "nodes" && (
        <ul className="flex list-disc flex-col gap-0.5 pl-5 text-muted-foreground">
          {block.nodes.map((n) => (
            <li key={n.name} className="break-words">
              {n.reason ? `${n.name}: ${n.reason}` : n.name}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** 보호되지 않는 까닭 한 줄. 보호 중이거나 만드는 중이면 없다. */
function useWhy(ft: FtStatus | null | undefined): string | null {
  const { t } = useTranslation();
  const state = ft?.state;
  if (!state) {
    return t("ft.reason.waiting");
  }
  switch (state.kind) {
    case "protected":
    case "seeding":
      return null;
    case "paused":
      return t(state.task ? "ft.pausedByTask" : "ft.pausedByUser");
    case "solo":
    case "unprotected": {
      const { reason } = state;
      return t(`ft.reason.${reason.code}`, {
        message: reason.code === "failed" ? reason.message : undefined,
      });
    }
  }
}

function On({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const api = useApi();
  const can = useVmCan(vm);
  const nodes = useList("node");
  const tasks = useTaskIndex().get(vm.id) ?? [];
  const [asking, setAsking] = useState<"ft-test" | "ft-take" | null>(null);
  const [busy, setBusy] = useState(false);
  const askButton = useRef<HTMLButtonElement>(null);
  const ft = vm.status.ft;
  const kind = ft?.state.kind;
  const why = useWhy(ft);
  const name = (id: string | null | undefined) =>
    id ? (nodes.data?.find((n) => n.id === id)?.name ?? id) : null;
  const start = tasks.find(
    (task) => task.spec.op.kind === "vm-ft-protect" && task.status.state === "running",
  );
  const progress = kind === "seeding" && start ? describeProgress(start, t) : null;
  // 끄는 중(스펙에서 빠짐)에는 되돌리거나 풀 것이 없다.
  const on = vm.spec.ft != null;
  const byUser = ft?.state.kind === "paused" && !ft.state.task;
  // 실행 노드가 꺼졌거나 클러스터에서 빠졌다. 이때 풀면 보조가 이어 갈 수 없어 서버도 거절한다(`ft_primary_lost`).
  const lost =
    kind === "protected" &&
    nodes.data !== undefined &&
    nodes.data.length > 0 &&
    !nodes.data.some((n) => n.id === ft?.primary && n.status.online);
  const change = async (what: "pause" | "resume") => {
    setBusy(true);
    try {
      await call(api.POST(`/vms/{key}/ft/${what}`, { params: { path: { key: vm.id } } }));
      toast.success(t(`ft.${what}d`, { name: vm.name }));
    } catch (err) {
      toast.error(t("vms.actionFailed", { name: vm.name, error: errorMessage(t, err) }));
    } finally {
      setBusy(false);
    }
  };
  const last = ft?.last_failover;
  return (
    <Section
      title={t("ft.title")}
      card
      actions={
        on && (
          <>
            {can("vm.power") && kind === "protected" && !lost && (
              <Button
                ref={askButton}
                variant="outline"
                size="sm"
                onClick={() => setAsking("ft-test")}
              >
                {t("ft.test")}
              </Button>
            )}
            {can("vm.config") && lost && (
              <Button
                ref={askButton}
                variant="outline"
                size="sm"
                onClick={() => setAsking("ft-take")}
              >
                {t("ft.take")}
              </Button>
            )}
            {can("vm.config") && ft && !lost && (
              <Button
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => void change(byUser ? "resume" : "pause")}
              >
                {t(byUser ? "ft.resume" : "ft.pause")}
              </Button>
            )}
          </>
        )
      }
    >
      <dl className="flex flex-col [&>div:first-child]:pt-0 [&>div:last-child]:pb-0">
        <Row label={t("ft.status")}>
          <span className="flex flex-wrap items-center gap-2">
            <StatusChip
              tone={kind ? TONE[kind] : "neutral"}
              busy={kind === "seeding"}
              hint={
                kind !== "protected" && kind !== "unprotected" && stateHint(`ft.${kind ?? "none"}`)
              }
            >
              {t(`vms.ftList.state.${kind ?? "none"}`)}
            </StatusChip>
            <StatusChip tone="neutral" hint={t("ft.experimentalTitle")}>
              {t("ft.experimental")}
            </StatusChip>
          </span>
          {lost && <span className="mt-1 block text-warning-fg">{t("ft.bothStopped")}</span>}
          {progress && <span className="mt-1 block text-muted-foreground">{progress}</span>}
        </Row>
        {why && (
          <Row label={t("ft.why")}>
            {why}
            {on && ft && (kind === "solo" || (kind === "unprotected" && !isWaiting(ft))) && (
              <span className="block text-muted-foreground">{t("ft.again")}</span>
            )}
          </Row>
        )}
        <Row label={t("ft.primary")}>
          {name(ft?.primary ?? vm.spec.node ?? vm.status.node) ?? "—"}
          {ft?.overlay && (
            <span className="block text-xs text-muted-foreground">{t("ft.merging")}</span>
          )}
        </Row>
        <Row label={t("ft.secondary")}>
          {name(ft?.secondary ?? vm.spec.ft?.secondary_node) ?? t("ft.auto")}
        </Row>
        {last && (
          <Row label={t("ft.lastFailover")}>
            <Stamp time={new Date(last.at)} />
            <span className="block text-muted-foreground">
              {/* 관리자가 이어 가게 했으면 걸린 시간이 없다. */}
              {t(last.took_ms > 0 ? "ft.failover" : "ft.failoverUntimed", {
                from: name(last.from),
                to: name(last.to),
                secs: (last.took_ms / 1000).toFixed(1),
              })}
              {last.planned && ` · ${t("ft.planned")}`}
            </span>
          </Row>
        )}
      </dl>
      {asking && (
        <FtDialog vm={vm} mode={asking} onClose={() => setAsking(null)} returnFocus={askButton} />
      )}
    </Section>
  );
}

function isWaiting(ft: FtStatus): boolean {
  return ft.state.kind === "unprotected" && ft.state.reason.code === "waiting";
}
