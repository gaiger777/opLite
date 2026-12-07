// HA 그룹 노드 차례(만들기 개편 CX-6): 우선순위 숫자 대신 끈 차례 — 위가 먼저. 차례를 바꾸면 위에서부터 n, n-1, …, 1(서버는 큰
// 수를 먼저 쓴다). 모두 같은 수면 "같은 차례"(노드에 고루) — 그때 더한 노드도 같은 수. 값 꼴은 지금 폼(`GroupForm.nodes` — 노드 →
// 우선순위 글) 그대로라 요청(`groupSpecOf`)이 같다.
import type { GroupForm } from "@/ha-groups/groups";
import { byPriority } from "@/ha-groups/groups";

type Nodes = GroupForm["nodes"];

/** 지금 차례(우선순위 큰 것부터, 같으면 이름 순 — 화면·저장과 같은 차례) */
export function orderOf(nodes: Nodes): string[] {
  return byPriority(
    Object.entries(nodes).map(([node, p]) => ({ node, priority: Number(p.trim() || "0") })),
  ).map((n) => n.node);
}

/** 모두 같은 우선순위인지(노드가 하나 이하도) */
export function isEqual(nodes: Nodes): boolean {
  return new Set(Object.values(nodes).map((p) => Number(p.trim() || "0"))).size <= 1;
}

/** 차례대로 n…1 */
export function ranked(order: readonly string[]): Nodes {
  return Object.fromEntries(order.map((node, i) => [node, String(order.length - i)]));
}

/** `from` 자리의 노드를 `to` 자리로 */
export function moveNode(nodes: Nodes, from: number, to: number): Nodes {
  const order = orderOf(nodes);
  if (to < 0 || to >= order.length || from === to) {
    return nodes;
  }
  const [node] = order.splice(from, 1);
  order.splice(to, 0, node!);
  return ranked(order);
}

/** 노드를 끝에 더한다(같은 차례면 같은 수) */
export function addNode(nodes: Nodes, node: string): Nodes {
  if (isEqual(nodes)) {
    return { ...nodes, [node]: Object.values(nodes)[0] ?? "0" };
  }
  return ranked([...orderOf(nodes), node]);
}

/** 노드를 뺀다(남은 차례는 그대로) */
export function removeNode(nodes: Nodes, node: string): Nodes {
  const next = { ...nodes };
  delete next[node];
  return next;
}

/** 같은 차례로(모두 0) 또는 지금 차례대로 */
export function setEqual(nodes: Nodes, equal: boolean): Nodes {
  const order = orderOf(nodes);
  return equal ? Object.fromEntries(order.map((n) => [n, "0"])) : ranked(order);
}
