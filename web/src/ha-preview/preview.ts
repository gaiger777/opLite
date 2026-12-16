// 장애 미리보기(계획 117 §e)의 순수 부분: 지금 클러스터에서 경우 카드를 채우고, 서버가 돌린 시간 줄을 문장으로 바꾼다. 판단(언제
// 펜싱하고 어디로 옮기나)은 하나도 여기서 하지 않는다 — 모두 `POST /ha/simulate`의 답이다.
import type { TFunction } from "i18next";

import type { HaScenario, HaSimEvent, HaSimOverrides, HaSimVm, Node } from "@/api/types";

/** 경우 카드 하나: 경우 표의 줄(#)과 서버에 보낼 경우 */
export interface Preset {
  id: string;
  /** 설계 §5 경우 표의 번호 */
  row: number;
  scenario: HaScenario;
}

/** HA를 돌리는 노드(위트니스·HA 설정 없는 노드 빼고), 이름 순 */
export function haNodes(nodes: Node[]): Node[] {
  return nodes
    .filter((n) => !n.spec.witness && n.status?.ha != null)
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** 경우의 대상으로 먼저 고를 노드: 리더가 아닌 첫 HA 노드(없으면 첫 HA 노드) */
export function defaultTarget(nodes: Node[], leader?: string | null): string | undefined {
  const ha = haNodes(nodes);
  return (ha.find((n) => n.id !== leader) ?? ha[0])?.name;
}

/**
 * 노드 `target`에 대한 경우 카드. 끊김 길이는 그 노드가 알린 시간에서 고른다: 짧게 = 펜싱 문턱의 절반(아무 일 없음),
 * 중간 = 펜싱과 복구 사이(같은 노드에서 다시 켬). 리더 노드 장애는 리더를 안다면 그 노드로.
 */
export function presets(nodes: Node[], target: string, leader?: string | null): Preset[] {
  const node = nodes.find((n) => n.name === target);
  const ha = node?.status?.ha;
  const fence = ha?.fence_after_secs ?? ha?.recover_after_secs ?? 30;
  const recover = ha?.recover_after_secs ?? fence;
  const short = Math.max(1, Math.floor(fence / 2));
  const middle = Math.max(fence + 1, Math.floor((fence + recover) / 2));
  const leaderName = nodes.find((n) => n.id === leader)?.name;
  const list: Preset[] = [
    { id: "power", row: 1, scenario: { kind: "power_loss", node: target } },
    { id: "cut", row: 2, scenario: { kind: "link_cut", node: target } },
    { id: "short", row: 3, scenario: { kind: "link_cut", node: target, back_after_secs: short } },
    { id: "middle", row: 4, scenario: { kind: "link_cut", node: target, back_after_secs: middle } },
    {
      id: "flap",
      row: 6,
      scenario: { kind: "flap", node: target, cut_secs: short, gap_secs: 30, times: 3 },
    },
    { id: "reboot", row: 7, scenario: { kind: "shutdown", node: target, reboot: true } },
    { id: "poweroff", row: 7, scenario: { kind: "shutdown", node: target, reboot: false } },
    { id: "daemon", row: 8, scenario: { kind: "daemon_kill", node: target } },
    { id: "storage", row: 10, scenario: { kind: "storage_net", node: target } },
    { id: "vmnet", row: 11, scenario: { kind: "vm_net", node: target } },
    { id: "link", row: 14, scenario: { kind: "link_one", node: target } },
  ];
  if (leaderName && leaderName !== target) {
    list.push({ id: "leader", row: 9, scenario: { kind: "power_loss", node: leaderName } });
  }
  return list;
}

/** 경우 카드의 끊김 길이(초) — 카드 설명 문구에 넣는다 */
export function presetSecs(p: Preset): number | undefined {
  const s = p.scenario;
  if (s.kind === "link_cut") {
    return s.back_after_secs ?? undefined;
  }
  if (s.kind === "flap") {
    return s.cut_secs;
  }
  return undefined;
}

/** "바꿔 보기" 고르기 셋: 비워 두면 지금대로 */
export interface Toggles {
  profile: "" | "safe" | "fast";
  power: "" | "on" | "off";
  witness: "" | "on" | "off";
}

export const NO_TOGGLES: Toggles = { profile: "", power: "", witness: "" };

export function overrides(t: Toggles): HaSimOverrides {
  const out: HaSimOverrides = {};
  if (t.profile) {
    out.profile = t.profile;
  }
  if (t.power) {
    out.power_fencing = t.power === "on";
  }
  if (t.witness) {
    out.witness = t.witness === "on";
  }
  return out;
}

/** 모의 초를 "1:02"처럼 */
export function clock(secs: number): string {
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

/** 사건 한 줄의 문장(`haPreview.event.<kind>`) */
export function eventText(t: TFunction, e: HaSimEvent): string {
  return t(`haPreview.event.${e.kind}`, {
    node: e.node ?? "",
    to: e.to ?? "",
    vms: (e.vms ?? []).join(", "),
    count: e.vms?.length ?? 0,
    secs: e.secs ?? 0,
    reason:
      e.kind === "shutdown_policy" && e.reason
        ? t(`haPreview.policy.${e.reason}`)
        : (e.reason ?? ""),
  });
}

/** VM 하나의 결과 문장(`haPreview.outcome.<outcome>`) */
export function outcomeText(t: TFunction, v: HaSimVm): string {
  return t(`haPreview.outcome.${v.outcome}`, {
    node: v.node,
    to: v.end_node ?? v.node,
    secs: v.down_secs,
  });
}
