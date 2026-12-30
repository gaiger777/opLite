import { useTranslation } from "react-i18next";

import type { components } from "@/api/schema";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import type { AutoNodeState, NodeSdn } from "@/sdn/sdn";
import { stateHint } from "@/stateHints/stateHint";

type Schemas = components["schemas"];

const CHASSIS_TONE: Record<Schemas["ChassisState"], StatusTone> = {
  ready: "success",
  configuring: "info",
  down: "danger",
  missing: "neutral",
  unknown: "neutral",
};

const ROLE_TONE: Record<Schemas["RaftRole"], StatusTone> = {
  leader: "success",
  follower: "success",
  candidate: "warning",
  joining: "info",
  down: "danger",
  unknown: "neutral",
};

/** 노드의 chassis 상태 칩(없으면 "없음") */
export function ChassisChip({ sdn }: { sdn: NodeSdn | undefined }) {
  const { t } = useTranslation();
  const state = sdn?.chassis ?? "missing";
  return (
    <StatusChip tone={CHASSIS_TONE[state]} hint={state !== "ready" && stateHint(`sdn.${state}`)}>
      {t(`sdn.chassis.${state}`)}
    </StatusChip>
  );
}

export function RoleChip({ role }: { role: Schemas["RaftRole"] | undefined }) {
  const { t } = useTranslation();
  if (!role) {
    return <span className="text-muted-foreground">—</span>;
  }
  return (
    <StatusChip
      tone={ROLE_TONE[role]}
      hint={
        role !== "leader" &&
        role !== "follower" &&
        stateHint(`sdn.${role === "down" ? "dbDown" : role}`)
      }
    >
      {t(`sdn.role.${role}`)}
    </StatusChip>
  );
}

/** 자동 관리자의 chassis 기록 칩(계획 92-4): 설치하는 중·실패(시도 수)·멈춤. 기록이 없거나 아무 일도 없으면 없다. */
function AutoChip({ auto }: { auto: AutoNodeState | undefined }) {
  const { t } = useTranslation();
  if (!auto || auto.role !== "chassis") {
    return null;
  }
  if (auto.task) {
    return (
      <StatusChip tone="info" busy>
        {t("sdn.autoChip.running")}
      </StatusChip>
    );
  }
  if (auto.blocked) {
    return (
      <StatusChip tone="warning" hint={stateHint("sdn.autoStopped")}>
        {t("sdn.autoChip.stopped")}
      </StatusChip>
    );
  }
  if ((auto.attempts ?? 0) > 0) {
    return (
      <StatusChip tone="warning" hint={stateHint("sdn.autoFailed")}>
        {t("sdn.autoChip.failed", { count: auto.attempts })}
      </StatusChip>
    );
  }
  return null;
}

/**
 * 노드 목록·상세의 SDN 칸: chassis 상태와 중앙이면 NB 역할. `stray`면(중앙 목록 밖에서 OVN DB를 알린 노드 — `GET /sdn`의
 * `strays`) 중앙 역할 대신 "남은 중앙 DB"다(리뷰 2 웹 I-3). `auto`(자동 관리자의 그 노드 기록)가 있으면 chassis가 준비되기
 * 전에 자동 설치 칩을 더한다(계획 92-4).
 */
export function NodeSdnCell({
  sdn,
  stray = false,
  auto,
}: {
  sdn: NodeSdn | undefined;
  stray?: boolean;
  auto?: AutoNodeState;
}) {
  const { t } = useTranslation();
  if (!sdn) {
    return auto ? <AutoChip auto={auto} /> : "—";
  }
  return (
    <span className="flex flex-wrap items-center gap-1">
      <ChassisChip sdn={sdn} />
      {sdn.chassis !== "ready" && <AutoChip auto={auto} />}
      {sdn.central &&
        (stray ? (
          <StatusChip tone="warning" hint={stateHint("sdn.stray")}>
            {t("sdn.strays.chip")}
          </StatusChip>
        ) : (
          <span className="text-xs text-muted-foreground">
            {t("sdn.centralRole", { role: t(`sdn.role.${sdn.central.nb}`) })}
          </span>
        ))}
    </span>
  );
}

/**
 * 서브넷이 있는 SDN 네트워크에서 주소가 없는 NIC의 포트(꺼짐 — 리뷰 2 웹 I-1). VM이 꺼져 포트가 내려간 것과 다르게
 * 경고로 보이고 고치는 길을 적는다.
 */
export function PortOffChip({ hint = true }: { hint?: boolean }) {
  const { t } = useTranslation();
  return (
    <span className="flex flex-col items-start gap-0.5">
      <StatusChip tone="warning" hint={!hint && stateHint("net.portOff")}>
        {t("sdn.ips.off")}
      </StatusChip>
      {hint && <span className="text-xs text-muted-foreground">{t("sdn.ips.offHint")}</span>}
    </span>
  );
}

/** 휴대폰(768px 미만)에서 감추는 상태 표의 열 — 표 안 가로 스크롤 없이(나머지는 노드 상세에) */
export const PHONE_HIDDEN = "max-md:hidden";

/** 휴대폰에서 상태 표의 노드 이름 칸 — 긴 이름은 말줄임 */
export const PHONE_NAME = "max-md:max-w-36 max-md:truncate";
