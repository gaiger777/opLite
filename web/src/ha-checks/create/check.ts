// HA 검사(한 대상) 작성기(만들기 개편 CX-6)의 순수 함수: 값 꼴은 지금 폼(`CheckForm`)에 "자동" 표시만 더한 것, 기본값(모든 노드에
// 있는 인터페이스·첫 공유 풀, 대상에서 지은 이름), 비슷하게, 검사 → 패널 문제, 서버 미리 보기 본문(`POST /ha-checks/-preview`는
// 다중 조건 검사만 받는다 — 같은 대상을 잎 하나인 조건으로 묻고, 대응은 경고로 둔다: 지금 실패하는 노드만 본다). 요청은 지금
// 함수 그대로(`toSpec`) — 바이트 같음.
import type { components } from "@/api/schema";
import type { HaCheck, Node, StoragePool } from "@/api/types";
import type { Problem } from "@/composer/problems";
import { toName, uniqueName } from "@/composer/suggest";
import {
  type CheckForm,
  checkErrors,
  emptyCheckForm,
  emptyTarget,
  fromSpec,
  sharedPools,
  type TargetKind,
  toSpec,
} from "@/ha-checks/checks";

export type PreviewRequest = components["schemas"]["HaCheckPreviewRequest"];
export type PreviewResponse = components["schemas"]["HaCheckPreviewResponse"];

export interface CheckValues extends CheckForm {
  nameAuto: boolean;
  /** 대상이 작성기가 고른 것(모든 노드에 있는 인터페이스·하나뿐인 공유 풀) */
  targetAuto: boolean;
}

export interface CheckWorld {
  checks: readonly HaCheck[];
  nodes: readonly Node[];
  pools: readonly StoragePool[];
  check: HaCheck | null;
  /** 모든 노드가 다중 조건 검사(`rule-builder`)를 안다 — 미리 보기 */
  preview: boolean;
}

/** 위트니스 빼고 */
export const checkNodes = (w: Pick<CheckWorld, "nodes">) => w.nodes.filter((n) => !n.spec.witness);

/** 모든 노드가 알린 인터페이스(관리용 `lo`·`opl*` 빼고) — 본딩 먼저, 그다음 이름 순 */
export function commonInterfaces(nodes: readonly Node[]): string[] {
  const lists = nodes.map((n) => n.status.interfaces ?? []);
  if (lists.length === 0) {
    return [];
  }
  const kind = new Map(lists.flat().map((i) => [i.name, i.kind]));
  return [...kind.keys()]
    .filter((name) => name !== "lo" && !name.startsWith("opl"))
    .filter((name) => lists.every((l) => l.some((i) => i.name === name)))
    .sort(
      (a, b) =>
        Number(kind.get(b) === "bond") - Number(kind.get(a) === "bond") || a.localeCompare(b),
    );
}

/** 종류의 자동 대상: 링크는 모든 노드에 있는 첫 인터페이스, 풀은 공유 풀이 하나뿐이면 그것 */
export function autoTarget(
  kind: TargetKind,
  w: CheckWorld,
): { target: CheckForm["target"]; auto: boolean } {
  const target = emptyTarget();
  if (kind === "link") {
    const iface = commonInterfaces(checkNodes(w))[0];
    return { target: { ...target, iface: iface ?? "" }, auto: iface !== undefined };
  }
  if (kind === "pool") {
    const pools = sharedPools(w.pools);
    return {
      target: { ...target, pool: pools.length === 1 ? pools[0]! : "" },
      auto: pools.length === 1,
    };
  }
  return { target, auto: false };
}

/** 대상에서 지은 이름(`link-bond0`·`ping-10-0-0-1`·`pool-nas`) */
function targetWord(v: CheckForm): string {
  const t = v.target;
  const what =
    v.kind === "link"
      ? t.iface
      : v.kind === "pool"
        ? t.pool
        : (t.addresses.split(/[\s,]+/)[0] ?? "");
  return toName(`${v.kind}-${what}`) || v.kind;
}

export function withAutoName(v: CheckValues, w: Pick<CheckWorld, "checks">): CheckValues {
  return v.nameAuto
    ? {
        ...v,
        name: uniqueName(
          targetWord(v),
          w.checks.map((c) => c.name),
        ),
      }
    : v;
}

/** 새 검사: 공유 스토리지 연결, 링크(모든 노드에 있는 인터페이스), 역할 기본 대응, 10초 */
export function initialCheck(w: CheckWorld): CheckValues {
  const base = emptyCheckForm();
  const { target, auto } = autoTarget(base.kind, w);
  return withAutoName({ ...base, target, nameAuto: true, targetAuto: auto }, w);
}

export function editCheck(check: HaCheck): CheckValues {
  return { ...fromSpec(check), nameAuto: false, targetAuto: false };
}

/** 비슷하게: 역할·대상·대응·덮기를 베끼고 이름은 겹치지 않게 */
export function checkFrom(check: HaCheck, w: CheckWorld): CheckValues {
  return {
    ...editCheck(check),
    name: uniqueName(
      check.name,
      w.checks.map((c) => c.name),
    ),
  };
}

/** 폼 검사 열쇠 → 패널·칸 */
function place(key: string, v: CheckForm): [string, string | undefined] {
  if (key === "name") {
    return ["name", "check-name"];
  }
  if (key === "target") {
    return [
      "target",
      v.kind === "link"
        ? "check-target-iface"
        : v.kind === "pool"
          ? "check-target"
          : "check-target-addresses",
    ];
  }
  if (key === "onFail") {
    return ["onFail", undefined];
  }
  if (key === "grace") {
    return ["options", "check-grace"];
  }
  return ["overrides", "check-overrides"];
}

export function checkProblems(v: CheckValues, w: CheckWorld): Problem[] {
  return Object.entries(checkErrors(v, w.check ? null : w.checks.map((c) => c.name))).map(
    ([key, message]) => {
      const [at, field] = place(key, v);
      return { at, field, key: message, level: "error" as const, source: "browser" as const };
    },
  );
}

/**
 * 서버 미리 보기 본문: 같은 대상을 잎 하나인 다중 조건으로(노드별 덮기는 뺀다), 대응은 경고(위험 대응의 안전 규칙은 저장할 때 서버가
 * 본다 — 여기서는 지금 실패하는 노드만 묻는다). 검사 오류가 있으면 묻지 않는다.
 */
export function previewBody(v: CheckForm): PreviewRequest | null {
  if (Object.keys(checkErrors(v, null)).length > 0) {
    return null;
  }
  const spec = toSpec(v);
  return {
    spec: {
      role: spec.role,
      when: spec.target as components["schemas"]["HaCondition"],
      grace_secs: spec.grace_secs,
      enabled: true,
      on_fail: "warn",
    },
  };
}

/** 미리 보기 답의 문제: 지금 실패하는 노드(만들면 기다림 뒤 대응) */
export function previewProblems(r: PreviewResponse): Problem[] {
  const failing = r.nodes.filter((n) => n.truth === "true").map((n) => n.node);
  return failing.length === 0
    ? []
    : [
        {
          at: "target",
          key: "protectCreate.check.failingNow",
          values: { nodes: failing.join(", "), count: failing.length },
          level: "warn",
          source: "server",
        },
      ];
}
