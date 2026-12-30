import { lazy, Suspense, useId } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import { useCluster, useList } from "@/api/live";
import { diagnoseHref } from "@/diagnose/link";
import type { Node } from "@/api/types";
import { useVisit } from "@/components/PinButton";
import { AskAiMenuItem } from "@/layout/assistantEntry";
import { ReasonButton, ReasonList } from "@/components/Reason";
import { ResourceHeader } from "@/components/ResourceHeader";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem } from "@/components/ui/dropdown-menu";
import { usePowerPhases } from "@/energy/api";
import { PhaseChip } from "@/energy/PhaseChip";
import { loadEnergyStrings } from "@/energy/strings";
import { formatCapacity } from "@/lib/format";
import { isFrozen, useNodeActions } from "@/nodes/NodeActions";
import { ThisNode } from "@/nodes/ThisNode";
import { usePermissions } from "@/auth/usePermissions";
import { NodeSdnCell } from "@/sdn/chips";
import { strayNodes, useSdn } from "@/sdn/sdn";
import { stateHint } from "@/stateHints/stateHint";

// 대기 띠(계획 93-7)는 전원 단계가 있는 노드에서만 받는 조각이다(문구와 함께)
const StandbyBand = lazy(() =>
  Promise.all([import("@/nodes/power"), loadEnergyStrings()]).then(([m]) => ({
    default: m.StandbyBand,
  })),
);

/**
 * 노드 상세의 머리(`ResourceHeader`, 계획 85-4 틀 T2): 이름·상태·★·(현재 접속), 주 동작(유지보수·비우기), 케밥(업데이트·
 * 인터페이스·디스크·레이블·펜스·얼림 풀기·지우기), 그 아래 사실 한 줄("192.168.0.181 · 4 CPU · 7.4 GiB · VM 3 · SDN · 0.1.0" —
 * 탭마다 되풀이하던 요약 카드 대신, 할당은 개요 탭의 막대). 동작은 노드 목록과 같은 `useNodeActions`다.
 */
export function NodeHeader({ node, vms }: { node: Node; vms?: number }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const hint = useId();
  const actions = useNodeActions({ onRemoved: () => void navigate("/nodes") });
  const perms = usePermissions();
  // 중앙 역할을 알린 노드만 `GET /sdn`으로 목록의 중앙인지(아니면 남은 중앙 DB) 본다(리뷰 2 웹 I-3).
  const sdn = useSdn(false, perms.reads("sdn") && !!node.status.sdn?.central);
  const stray = strayNodes(sdn.data).has(node.id);
  const cluster = useCluster(perms.has("cluster.read"));
  // 전원 단계(계획 93-7): 모든 노드가 `dpm`을 알고 유지보수 노드가 있을 때만 묻는다
  const power = usePowerPhases(useList("node").data).get(node.id);
  useVisit({ kind: "node", id: node.id, name: node.name });
  const witness = node.spec.witness;
  // 유지보수·비우기는 그 노드의 `node.maintain`(계획 101 — 루트 admin이거나 호스트 폴더로 위임받은 사람)
  const maintains = actions.maintains(node);
  const drain = maintains && !witness ? actions.drainReason(node) : null;
  return (
    <>
      <ResourceHeader
        name={node.name}
        pin={{ kind: "node", id: node.id, name: node.name }}
        status={
          <>
            <StatusChip
              tone={node.status.online ? "success" : "danger"}
              hint={!node.status.online && !isFrozen(node) && stateHint("node.offline")}
            >
              {t(node.status.online ? "dashboard.nodeOnline" : "dashboard.nodeOffline")}
            </StatusChip>
            {node.spec.maintenance && (
              <StatusChip tone="warning" hint={stateHint("node.maintenance")}>
                {t("dashboard.maintenance")}
              </StatusChip>
            )}
            <PhaseChip phase={power?.phase} />
            {witness && <StatusChip tone="neutral">{t("dashboard.witness")}</StatusChip>}
            {isFrozen(node) && (
              <StatusChip tone="info" hint={stateHint("node.frozen")}>
                {t("nodes.frozen")}
              </StatusChip>
            )}
            <LockdownChip node={node} />
            {node.id === cluster.data?.node && <ThisNode />}
          </>
        }
        actions={
          maintains && (
            <>
              <Button
                variant="outline"
                size="sm"
                onPointerDown={actions.rememberTrigger}
                onKeyDown={actions.rememberTrigger}
                onClick={() => actions.toggleMaintenance(node)}
              >
                {t(node.spec.maintenance ? "nodes.endMaintenance" : "nodes.startMaintenance")}
              </Button>
              {!witness && (
                <ReasonButton
                  variant="outline"
                  size="sm"
                  reason={drain}
                  reasons={hint}
                  onPointerDown={actions.rememberTrigger}
                  onKeyDown={actions.rememberTrigger}
                  onClick={() => actions.show("drain", node)}
                >
                  {t("nodes.drain.menu")}
                </ReasonButton>
              )}
            </>
          )
        }
        // 원인 찾기(계획 138-3)는 노드를 볼 수 있으면 늘 있으므로 케밥도 늘 있다
        menu={
          <>
            <DropdownMenuItem onSelect={() => void navigate(diagnoseHref("node", node.id))}>
              {t("diagnoseEntry.open")}
            </DropdownMenuItem>
            {actions.items(node, { maintenance: false, drain: false })}
            <AskAiMenuItem context={{ kind: "node", name: node.name }} />
          </>
        }
        menuTrigger={{
          onPointerDown: actions.rememberTrigger,
          onKeyDown: actions.rememberTrigger,
        }}
        facts={[
          {
            label: t("nodes.address"),
            value: <span className="font-mono text-[13px]">{node.spec.address}</span>,
          },
          // 위트니스는 VM을 돌리지 않는다 — CPU·메모리·VM 수는 뜻이 없다
          ...(witness
            ? []
            : [
                {
                  label: t("nodes.cpus"),
                  value: t("nodes.facts.cpus", { count: node.status.cpus }),
                },
                { label: t("nodes.memory"), value: formatCapacity(node.status.memory_mib) },
                {
                  label: t("nodes.vms"),
                  // VM 목록을 읽는 동안은 "—"(나중에 끼어들어 사실 줄이 밀리지 않게)
                  value: vms === undefined ? "—" : t("nodes.facts.vms", { count: vms }),
                },
              ]),
          // SDN(OVN) chassis·중앙 역할(계획 65). SDN을 세우지 않았으면 없다.
          {
            label: t("nodes.sdn"),
            value: node.status.sdn ? (
              <NodeSdnCell sdn={node.status.sdn} stray={stray} />
            ) : undefined,
          },
          {
            label: t("nodes.version"),
            value: node.status.version ?? undefined,
          },
        ]}
      >
        <ReasonList base={hint} reasons={[drain]} className="basis-full" />
      </ResourceHeader>
      {power && (
        <Suspense fallback={null}>
          <StandbyBand node={node} view={power} />
        </Suspense>
      )}
      {actions.dialogs}
    </>
  );
}

/** 잠금 모드 칩(계획 104 §4.3 — `status.lockdown`): 잠김·풀림(비상)·오류. 잠금이 꺼졌거나 알리지 않으면 그리지 않는다. */
export function LockdownChip({ node }: { node: Node }) {
  const { t } = useTranslation();
  const l = node.status.lockdown;
  if (!l) {
    return null;
  }
  if (l.error) {
    return (
      <StatusChip tone="danger" hint={stateHint("node.lockdownError", { error: l.error })}>
        {t("nodes.lockdown.error")}
      </StatusChip>
    );
  }
  if (l.overridden) {
    return (
      <StatusChip tone="warning" hint={t("nodes.lockdown.releasedTitle")}>
        {t("nodes.lockdown.released")}
      </StatusChip>
    );
  }
  if (l.mode === "off") {
    return null;
  }
  return (
    <StatusChip tone="success" title={t("nodes.lockdown.lockedTitle", { mode: l.mode })}>
      {t("nodes.lockdown.locked")}
    </StatusChip>
  );
}
