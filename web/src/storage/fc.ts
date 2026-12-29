// FC SAN(계획 189)의 순수 함수: 노드마다 보는 배열 포트를 견줘 조닝이 빠진 노드를 찾고, 배열·스위치에 넣을 WWPN 목록을 만든다.
import type { components } from "@/api/schema";

export type FcPort = components["schemas"]["FcPort"];

/** 서버 `node::FC_SAN`: FC 포트 알리기, 볼륨 그룹 늘리기와 LUN 더하기 */
export const FC_SAN = "fc-san";

interface FcNode {
  id: string;
  name: string;
  fc?: FcPort[];
}

const seenTargets = (node: FcNode) =>
  new Set(
    (node.fc ?? []).flatMap((p) =>
      (p.targets ?? []).filter((t) => t.state !== "lost").map((t) => t.wwpn),
    ),
  );

/**
 * FC 포트가 켜진 노드마다 보지 못하는 배열 포트: `none`이면 하나도 보지 못한다, `missing`은 다른 노드에는 보이는 것(WWPN 순).
 * 목록이 잘린 노드는 보이는지 알 수 없으므로 빠졌다고 하지 않는다.
 */
export function fcGaps(
  nodes: readonly FcNode[],
): Map<string, { none: boolean; missing: string[] }> {
  const all = [...new Set(nodes.flatMap((n) => [...seenTargets(n)]))].sort();
  return new Map(
    nodes
      .filter((n) => n.fc?.some((p) => p.state === "online"))
      .map((n) => {
        const seen = seenTargets(n);
        const cut = n.fc!.some((p) => p.truncated);
        return [
          n.id,
          { none: seen.size === 0, missing: cut ? [] : all.filter((w) => !seen.has(w)) },
        ];
      }),
  );
}

/** 모든 노드의 WWPN: 줄마다 "노드 이름 WWPN" */
export function wwpnList(nodes: readonly FcNode[]): string {
  return nodes.flatMap((n) => (n.fc ?? []).map((p) => `${n.name} ${p.wwpn}`)).join("\n");
}
