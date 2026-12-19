// 원인 찾기의 "요약·원인 추정"(계획 138-4): 도우미를 열어 이 대상을 묻는 질문을 바로 보낸다(도우미가 도구 `diagnose`를 부른다).
// 보이는 조건: 루트 `assistant.use` + 도우미가 켜짐(`GET /ai/disclosure`가 답함 — 꺼지면 404) + 공개의 도구 묶음에 `logs`
// (`diagnose`·`read_logs`가 든 묶음 — 기본으로 꺼짐). 질문의 대상은 주소가 아니라 서버가 푼 대상(`target.kind`·`target.id`)이고
// 이름·id 꼴(빈칸·줄바꿈 없음)이 아니면 단추를 보이지 않는다(꾸민 주소의 글이 사용자 지시로 보내지지 않게). 옆에는 로그가 어디로
// 가는지: 공급자가 이 노드(루프백)의 OpenAI 호환이고 바깥 MCP 서버가 없으면 "클러스터 밖으로 나가지 않음", 그 밖은 모두 "로그 일부가 {호스트}(으)로
// 갑니다"(판별하지 못하면 바깥 쪽 — 사설 주소도 노드 밖이다).
import { useQuery } from "@tanstack/react-query";
import { Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { type AiDisclosure, DISCLOSURE_KEY } from "@/assistant/api";
import { Button } from "@/components/ui/button";
import { openAssistant, useAssistantAllowed } from "@/layout/assistantEntry";

/** 질문에 넣어도 되는 대상 id·종류(이름·UUID·경보 키 꼴 — 빈칸·줄바꿈·문장 부호 없음) */
const TARGET = /^[A-Za-z0-9._:/@+-]{1,200}$/;

/** `호스트[:포트]`가 이 노드 자신(루프백)인가 */
export function isLoopbackHost(hostPort: string): boolean {
  const host = (
    hostPort.startsWith("[") ? hostPort.slice(1, hostPort.indexOf("]")) : hostPort.split(":")[0]!
  ).toLowerCase();
  return host === "localhost" || host === "::1" || /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(host);
}

/** 자료가 클러스터 밖으로 나가지 않는가: 공급자가 이 노드의 OpenAI 호환(Ollama 등)이고 바깥 MCP 서버가 없다 */
export function staysInCluster(
  d: Pick<AiDisclosure, "provider" | "host" | "mcp_servers">,
): boolean {
  return (
    d.provider === "openai_compatible" && isLoopbackHost(d.host) && !(d.mcp_servers ?? []).length
  );
}

/** 서버가 푼 원인 찾기 대상(`Diagnosis.target`)과 사건 시각 */
export function AiSummary({ target, at }: { target: { kind: string; id: string }; at: number }) {
  const { t } = useTranslation();
  const api = useApi();
  const allowed = useAssistantAllowed();
  const disclosure = useQuery({
    queryKey: DISCLOSURE_KEY,
    queryFn: () => call(api.GET("/ai/disclosure")),
    retry: false,
    staleTime: 30_000,
    enabled: allowed,
  });
  const d = disclosure.data;
  const { kind, id } = target;
  if (
    !allowed ||
    !d?.enabled ||
    !d.tools.some((tool) => tool.group === "logs") ||
    !TARGET.test(kind) ||
    !TARGET.test(id)
  ) {
    return null;
  }
  const question = [
    t("diagnoseUi.ai.question"),
    t("diagnoseUi.ai.target", {
      kind,
      id,
      at: new Date(at).toISOString(),
      interpolation: { escapeValue: false },
    }),
  ].join("\n");
  return (
    <>
      <span className="text-xs break-keep text-muted-foreground">
        {staysInCluster(d)
          ? t("diagnoseUi.ai.local")
          : t("diagnoseUi.ai.remote", {
              host: d.host || d.provider,
              interpolation: { escapeValue: false },
            })}
      </span>
      <Button
        variant="outline"
        size="sm"
        className="whitespace-nowrap"
        onClick={() => openAssistant({ question, send: true })}
      >
        <Sparkles />
        {t("diagnoseUi.ai.button")}
      </Button>
    </>
  );
}
