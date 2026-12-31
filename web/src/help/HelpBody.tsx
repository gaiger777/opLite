import { useTranslation } from "react-i18next";

import type { HelpPart } from "@/guide/access";
import { PageHelp, TopicDiagram, TopicPart } from "@/guide/PageLesson";
import type { HelpTopic } from "@/help/help";

/** 칸 하나의 도움말 차례: 무엇 → 동작 → 언제 → (그림) → 예 → 주의 */
const BEFORE: readonly HelpPart[] = ["what", "how", "when"];
const AFTER: readonly HelpPart[] = ["example", "caution"];

/**
 * 도움말 패널 본문(늦게 읽기). 화면 주제(`vms.page`)는 그 화면의 설명 전부(그림 · 내 권한 · 설명 · 시작 단계 — 도움말과 같은 것)이고,
 * 칸 주제(`pools.kind`)는 그 구역들과 그림이다. 없는 주제는 칸의 한 줄 설명만 보인다.
 */
export default function HelpBody({ topic }: { topic: HelpTopic }) {
  const { t, i18n } = useTranslation();
  const page = topic.topic.endsWith(".page") ? topic.topic.slice(0, -".page".length) : undefined;
  const known = i18n.exists(`helpInfo.${topic.topic}`, { returnObjects: true });
  const parts = (list: readonly HelpPart[]) =>
    list.map((part) => <TopicPart key={part} topic={topic.topic} part={part} />);
  return (
    <div
      data-help-topic={topic.topic}
      className="flex flex-col gap-4 p-4 text-sm text-muted-foreground"
    >
      {topic.line && <p className="break-keep text-foreground">{topic.line}</p>}
      {page !== undefined ? (
        <PageHelp help={page} />
      ) : (
        <>
          {parts(BEFORE)}
          <TopicDiagram topic={topic.topic} />
          {parts(AFTER)}
        </>
      )}
      {!known && !topic.line && <p>{t("helpInfo.panel.noMore")}</p>}
    </div>
  );
}
