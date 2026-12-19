// AI 도우미(계획 84 §8.1)의 API 타입과 질의 키. 타입은 `gen:api`가 만든 것 그대로다.
import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type AiEvent = Schemas["AiEvent"];
export type AiSeqEvent = Schemas["AiSeqEvent"];
export type AiEvidence = Schemas["AiEvidence"];
export type AiProposal = Schemas["AiProposalView"];
export type AiConversationMeta = Schemas["AiConversationMeta"];
export type AiConversationView = Schemas["AiConversationView"];
export type AiDisclosure = Schemas["AiDisclosure"];
export type AiSettings = Schemas["AiSettingsView"];
export type AiSpec = Schemas["AiAssistantSpec"];
export type AiToolGroup = Schemas["AiToolGroup"];
export type AiUsageView = Schemas["AiUsageView"];
export type AiSettingsTest = Schemas["AiSettingsTest"];
export type AiMcpServer = Schemas["AiMcpServer"];
export type AiMcpTest = Schemas["AiMcpTest"];
export type AiToolStatus = Schemas["AiToolStatus"];

export const DISCLOSURE_KEY = ["ai", "disclosure"] as const;
export const CONVERSATIONS_KEY = ["ai", "conversations"] as const;
export const AI_SETTINGS_KEY = ["ai", "settings"] as const;
export const AI_USAGE_KEY = ["ai", "usage"] as const;

/** 설정 화면에 보이는 도구 묶음의 차례(서버 열거 차례) */
export const TOOL_GROUPS: readonly AiToolGroup[] = [
  "inventory",
  "metrics",
  "alerts",
  "tasks",
  "audit",
  "capacity",
  "topology",
  "hardware",
  "history",
  "backup_dr",
  "proposals",
  "logs",
];
