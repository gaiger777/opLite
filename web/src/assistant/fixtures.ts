// 시험이 함께 쓰는 도우미 자료(가짜 이벤트열·제안·공개·설정). 시험 파일만 읽는다.
import type {
  AiDisclosure,
  AiEvent,
  AiEvidence,
  AiProposal,
  AiSeqEvent,
  AiSettings,
} from "@/assistant/api";

export const CONV = "0198c0de-0000-7000-8000-000000000001";
export const PROP = `p-${CONV.replace(/-/g, "")}-1`;

/** 이벤트들에 1부터(또는 `from`부터) `seq`를 붙인다 */
export function seq(events: AiEvent[], from = 1): AiSeqEvent[] {
  return events.map((event, i) => ({ seq: from + i, event }));
}

export const usage = (input = 100, output = 20): AiEvent => ({
  type: "usage",
  usage: {
    input_tokens: input,
    output_tokens: output,
    cache_creation_input_tokens: 0,
    cache_read_input_tokens: 0,
  },
});

export const E1: AiEvidence = {
  id: "e1",
  tool: "metrics",
  label: "VM web-1 metrics, last 24 hours",
  api: "GET /vms/web-1/metrics/history?range=24h",
  href: "/vms/web-1?tab=metrics&from=1&until=2",
};

/** 보통의 차례: 도구 하나 → 근거 → 답 */
export const TYPICAL: AiEvent[] = [
  { type: "turn_start", turn: 1 },
  { type: "user", text: "why is web-1 slow?" },
  { type: "progress", text: "Looking at metrics. " },
  usage(120, 30),
  { type: "tool_call", id: "t1", tool: "metrics", summary: "vm web-1 24h" },
  { type: "evidence", evidence: E1 },
  { type: "tool_result", id: "t1", status: "ok", evidence: "e1", bytes: 512 },
  { type: "text", text: "CPU was at 97% " },
  { type: "text", text: "from 02:00 [e1]." },
  usage(300, 40),
  { type: "turn_end", stop_reason: "end_turn" },
];

export function proposal(extra: Partial<AiProposal> = {}): AiProposal {
  return {
    id: PROP,
    conversation: CONV,
    kind: "vm_action",
    state: "pending",
    target: "web-1",
    action: "stop",
    request: { method: "POST", path: "/vms/v1/actions/stop", query: "mode=force" },
    preview: {
      vm: "web-1",
      action: "stop",
      force: true,
      power: "running",
      phase: "running",
      power_after: "stopped",
      task: "vm-force-stop",
      warnings: [
        {
          code: "ha_not_restarted",
          message: "this is an HA VM: HA does not restart a VM that was stopped on purpose",
        },
      ],
    },
    preview_hash: "hash-1",
    warnings: [
      {
        code: "vm_force_stop",
        message:
          "Forces the VM off immediately (like pulling the power); unsaved data in the guest is lost.",
      },
    ],
    blocked: false,
    created: Date.now() - 60_000,
    expires: Date.now() + 14 * 60_000,
    ...extra,
  };
}

export const DISCLOSURE: AiDisclosure = {
  enabled: true,
  provider: "anthropic",
  host: "api.anthropic.com",
  model: "claude-opus-5-5",
  tools: [
    { group: "inventory", sends: "Names and states" },
    { group: "metrics", sends: "Metric summaries" },
  ],
  redaction: { ip: true, mac: true, users: true, names: false, free_text: "truncate" },
  retention_days: 30,
  admin_transcripts: false,
  notice: "Covered by the data processing agreement.",
  not_sent: ["secrets", "console", "disk_contents", "backup_contents"],
};

export const SETTINGS: AiSettings = {
  enabled: false,
  provider: "anthropic",
  allow_http: false,
  has_api_key: true,
  model: "claude-opus-5-5",
  effort: "medium",
  max_tokens: 16000,
  server_fallback: true,
  tools: ["inventory", "metrics", "alerts", "tasks"],
  redaction: { ip: true, mac: true, users: true, names: false, free_text: "truncate" },
  limits: {
    daily_tokens_per_user: 2_000_000,
    daily_tokens_cluster: 20_000_000,
    max_calls: 12,
    max_tool_calls: 30,
    max_context_tokens: 300_000,
    max_tool_result_bytes: 16384,
    max_turn_tool_bytes: 131072,
    max_conversations_per_user: 200,
  },
  retention_days: 30,
  admin_transcripts: false,
  egress_nodes: [],
  mcp_server: false,
  revision: 7,
};
