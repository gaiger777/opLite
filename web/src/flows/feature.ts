// 흐름 기능 검사(계획 89-8): 경로 밖 조각(VM 모니터·경보 규칙 폼)도 쓰므로 흐름 화면 조각과 따로 둔다 — 문구 받기와 같은 조각에 든다.
import { useList } from "@/api/live";
import { usePermissions } from "@/auth/usePermissions";

/** 흐름 관측·흐름 표·맞은 수(서버 `node::FLOW_OBSERVE`) */
export const FLOW_OBSERVE = "flow-observe";
/** 제안(서버 `node::FLOW_SUGGESTIONS`) */
export const FLOW_SUGGESTIONS = "flow-suggestions";

/**
 * 모든 노드가 그 기능을 아는지: `yes`·`no`(옛 노드가 있음 — 끝점이 409·404), 노드를 읽을 수 없거나 읽지 못했으면 `unknown`(화면이
 * 열리고 답이 알린다), 읽는 중이면 `undefined`.
 */
export function useClusterFeature(feature: string): "yes" | "no" | "unknown" | undefined {
  const perms = usePermissions();
  const nodes = useList("node");
  if (!perms.reads("node") || nodes.isError) {
    return "unknown";
  }
  if (!nodes.data) {
    return undefined;
  }
  return nodes.data.length > 0 &&
    nodes.data.every((n) => (n.status.features ?? []).includes(feature))
    ? "yes"
    : "no";
}
