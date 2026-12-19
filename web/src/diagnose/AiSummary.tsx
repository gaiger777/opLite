// 원인 찾기의 "요약·원인 추정"(계획 138-4): 도우미를 열어 이 대상을 묻는 질문을 바로 보낸다(도우미가 도구 `diagnose`를 부른다).
// 보이는 조건: 루트 `assistant.use` + 도우미가 켜짐(`GET /ai/disclosure`가 답함 — 꺼지면 404) + 공개의 도구 묶음에 `tasks`
// (`diagnose`·`read_logs`가 든 묶음). 옆에는 로그가 어디로 가는지: 공급자가 이 노드(루프백)의 OpenAI 호환이면 "클러스터 밖으로
// 나가지 않음", 그 밖은 모두 "로그 일부가 {호스트}(으)로 갑니다"(판별하지 못하면 바깥 쪽 — 사설 주소도 노드 밖이다).
import { useQuery } from "@tanstack/react-query";
import { Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { type AiDisclosure, DISCLOSURE_KEY } from "@/assistant/api";
import { Button } from "@/components/ui/button";
import { openAssistant, useAssistantAllowed } from "@/layout/assistantEntry";

/** `호스트[:포트]`가 이 노드 자신(루프백)인가 */
export function isLoopbackHost(hostPort: string): boolean {
  const host = (
    hostPort.startsWith("[") ? hostPort.slice(1, hostPort.indexOf("]")) : hostPort.split(":")[0]!
  ).toLowerCase();
  return host === "localhost" || host === "::1" || /^127\.\d{1,3}\.\d{1,3}\.\d{1,3}$/.test(host);
}

/** 로그가 클러스터 밖으로 나가지 않는 공급자인가(이 노드의 OpenAI 호환 — Ollama 등) */
export function staysInCluster(d: Pick<AiDisclosure, "provider" | "host">): boolean {
  return d.provider === "openai_compatible" && isLoopbackHost(d.host);
}

export function AiSummary({ kind, id, at }: { kind: string; id: string; at: number }) {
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
  if (!allowed || !d?.enabled || !d.tools.some((tool) => tool.group === "tasks")) {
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
