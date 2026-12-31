// 랜섬웨어 대응(계획 203 `ransomware-guard`)의 질의와 순수 함수. watch에 넣지 않은 종류라 주기적으로 다시 읽는다.
import { useQuery } from "@tanstack/react-query";
import type { TFunction } from "i18next";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import { parseLabels } from "@/backups/jobs";
import type { StatusTone } from "@/components/StatusChip";
import { validName } from "@/vms/form";

type Schemas = components["schemas"];
export type Policy = Schemas["Resource_RansomwarePolicySpec_RansomwarePolicyStatus"];
export type PolicySpec = Schemas["RansomwarePolicySpec"];
export type Incident = Schemas["Resource_RansomwareIncidentSpec_RansomwareIncidentStatus"];
export type WatchedVm = Schemas["WatchedVm"];
export type ThreatLevel = Schemas["ThreatLevel"];

/** 노드의 기능(서버 `node::RANSOMWARE_GUARD`) */
export const RANSOMWARE_GUARD = "ransomware-guard";
export const RANSOMWARE_KEY = ["ransomware"] as const;
const POLICIES_KEY = [...RANSOMWARE_KEY, "policies"] as const;
/** 서버 상한(`MAX_CONTAINED`·`MAX_NOTE_CHARS`) */
const MAX_CONTAINED = 100;
export const MAX_NOTE = 500;

export function useIncidents(enabled = true) {
  return useQuery({
    queryKey: [...RANSOMWARE_KEY, "incidents"],
    queryFn: () => call(api.GET("/ransomware-incidents")),
    select: (list) => [...list.items].sort((a, b) => b.spec.opened_at - a.spec.opened_at),
    refetchInterval: 5_000,
    enabled,
  });
}

export function usePolicies(enabled: boolean) {
  return useQuery({
    queryKey: POLICIES_KEY,
    queryFn: () => call(api.GET("/ransomware-policies")),
    select: (list) => list.items,
    enabled,
  });
}

/** VM마다 지금 지켜보는 상태(서버가 노드들에 그때 묻는다) */
export function useWatched(enabled: boolean) {
  return useQuery({
    queryKey: [...RANSOMWARE_KEY, "watch"],
    queryFn: () => call(api.GET("/ransomware-watch")),
    refetchInterval: 15_000,
    enabled,
  });
}

export const isOpen = (i: Incident) => i.status.closed === undefined;

/** 사건의 상태: 닫힘(오탐) → 격리(확인 대기·격리 중·격리됨·실패) → 열림 */
export type IncidentState =
  "false-alarm" | "closed" | "held" | "contain-failed" | "containing" | "contained" | "open";

export function stateOf({ status: { closed, containment } }: Incident): IncidentState {
  if (closed) {
    return closed.false_alarm ? "false-alarm" : "closed";
  }
  switch (containment?.state) {
    case "held":
      return "held";
    case "on":
      return containment.error
        ? "contain-failed"
        : containment.applied_at === undefined
          ? "containing"
          : "contained";
    default:
      return "open";
  }
}

export const STATE_TONE: Record<IncidentState, StatusTone> = {
  open: "warning",
  held: "danger",
  "contain-failed": "danger",
  containing: "info",
  contained: "info",
  closed: "neutral",
  "false-alarm": "neutral",
};

export const LEVEL_TONE: Record<ThreatLevel, StatusTone> = {
  suspected: "warning",
  attack: "danger",
};

/** VM 하나의 감시 상태: 지켜보지 않는 까닭, 아니면 디스크 쓰기의 판정 */
export type WatchState =
  NonNullable<WatchedVm["gap"]> | NonNullable<WatchedVm["writes"]>["state"] | "starting";

export function watchState(vm: WatchedVm): WatchState {
  return vm.gap ?? vm.writes?.state ?? "starting";
}

export const WATCH_TONE: Record<WatchState, StatusTone> = {
  watching: "success",
  learning: "info",
  starting: "info",
  "not-assessed": "warning",
  "node-unreachable": "warning",
  "fault-tolerant": "neutral",
  "no-policy": "neutral",
  container: "neutral",
  "not-running": "neutral",
};

// ---- 서버의 까닭(영어 한 줄) ----

/** 서버가 쓰는 까닭의 조각(`types/ransomware.rs`·`api/ransomware/respond.rs`) → 문구 키와 값의 이름 */
const REASONS: readonly [RegExp, string, readonly string[]][] = [
  [/^decoy file changed: ([^;]+) and (\d+) more$/, "decoysChanged", ["path", "more"]],
  [/^decoy file changed: ([^;]+)$/, "decoyChanged", ["path"]],
  [/^decoy file missing: ([^;]+) and (\d+) more$/, "decoysMissing", ["path", "more"]],
  [/^decoy file missing: ([^;]+)$/, "decoyMissing", ["path"]],
  [
    /^(\d+) MiB rewritten per minute \(usually up to (\d+) MiB\) and (\d+)% of it does not compress, usually (\d+)%$/,
    "writesUsual",
    ["written", "usual", "percent", "usualPercent"],
  ],
  [
    /^(\d+) MiB rewritten per minute \(usually up to (\d+) MiB\) and (\d+)% of it does not compress$/,
    "writes",
    ["written", "usual", "percent"],
  ],
  [/^the guest agent was stopped during these writes$/, "agentStopped", []],
  [/^network links down, disk writes limited$/, "both", []],
  [/^network links down$/, "isolated", []],
  [/^disk writes limited$/, "limited", []],
  [
    /^(\d+) VMs in this folder were already contained in the last hour; waiting for confirmation$/,
    "held",
    ["n"],
  ],
  [/^there is no clean backup from before the suspicious activity$/, "noBackup", []],
  [/^the VM was deleted$/, "vmDeleted", []],
  [/^the snapshot was deleted$/, "snapshotDeleted", []],
  [
    /^the storage pool has too little free space to keep a snapshot while the data is rewritten$/,
    "noRoom",
    [],
  ],
  [/^the guest agent does not know decoy files; update the guest tools$/, "oldAgent", []],
];

/** 서버의 까닭을 화면 언어로. 신호 여럿은 "; "로 이어 온다. 모르는 글은 그대로 둔다. */
export function reasonText(t: TFunction, text: string): string {
  const one = (part: string): string | undefined => {
    for (const [pattern, key, names] of REASONS) {
      const found = pattern.exec(part);
      if (found) {
        const values = Object.fromEntries(names.map((name, i) => [name, found[i + 1]]));
        return t(`ransomware.reason.${key}`, values);
      }
    }
    return undefined;
  };
  return (
    one(text) ??
    text
      .split("; ")
      .map((part) => one(part) ?? part)
      .join(" · ")
  );
}

// ---- 정책 폼 ----

export interface PolicyForm {
  name: string;
  target: "all" | "names" | "labels";
  names: string[];
  /** 쉼표로 나눈 `KEY=VALUE` */
  labels: string;
  snapshot: boolean;
  canary: boolean;
  isolate: boolean;
  limitWrites: boolean;
  containAt: ThreatLevel;
  maxContained: string;
}

/** 새 정책: 지켜보고 알리며 복구 지점만 지킨다. 격리는 사람이 고른다(서버 기본값과 같고, 미끼만 켜 둔다). */
export function newForm(): PolicyForm {
  return {
    name: "",
    target: "all",
    names: [],
    labels: "",
    snapshot: true,
    canary: true,
    isolate: false,
    limitWrites: false,
    containAt: "attack",
    maxContained: "3",
  };
}

export function formOf({ name, spec }: Policy): PolicyForm {
  const vms = spec.vms;
  return {
    name,
    target: "all" in vms ? "all" : "names" in vms ? "names" : "labels",
    names: "names" in vms ? vms.names : [],
    labels:
      "labels" in vms
        ? Object.entries(vms.labels)
            .map(([k, v]) => `${k}=${v}`)
            .join(", ")
        : "",
    snapshot: spec.snapshot ?? true,
    canary: spec.canary ?? false,
    isolate: spec.isolate ?? false,
    limitWrites: spec.limit_writes ?? false,
    containAt: spec.contain_at ?? "attack",
    maxContained: String(spec.max_contained ?? 3),
  };
}

/** 서버와 같은 검사. 값은 번역 키다. `taken`은 다른 정책의 이름이고 고치기면 null */
export function checkForm(f: PolicyForm, taken: readonly string[] | null): Record<string, string> {
  const found: Record<string, string> = {};
  if (taken && !validName(f.name)) {
    found.name = "forms.name";
  } else if (taken?.includes(f.name)) {
    found.name = "ransomware.errors.exists";
  }
  if (f.target === "names" && f.names.length === 0) {
    found.vms = "ransomware.errors.names";
  }
  if (f.target === "labels" && Object.keys(parseLabels(f.labels) ?? {}).length === 0) {
    found.vms = "ransomware.errors.labels";
  }
  const max = Number(f.maxContained);
  if (!/^\d+$/.test(f.maxContained.trim()) || max < 1 || max > MAX_CONTAINED) {
    found.maxContained = "ransomware.errors.maxContained";
  }
  return found;
}

export function specOf(f: PolicyForm, enabled: boolean): PolicySpec {
  return {
    vms:
      f.target === "all"
        ? { all: true }
        : f.target === "names"
          ? { names: f.names }
          : { labels: parseLabels(f.labels) ?? {} },
    enabled,
    snapshot: f.snapshot,
    canary: f.canary,
    isolate: f.isolate,
    limit_writes: f.limitWrites,
    contain_at: f.containAt,
    max_contained: Number(f.maxContained),
  };
}
