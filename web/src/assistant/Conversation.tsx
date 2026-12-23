// 대화 보기(계획 84 §8.3): 질문, 접힌 진행("무엇을 살펴봤는지" — 도구 호출과 생각 요약), 답(글자로만 — `text.tsx`), 알림,
// 오류, 근거 목록, 계획 카드.
import { cn } from "cn";
import { LoaderCircle } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import type { AiEvidence, AiProposal } from "@/assistant/api";
import { explainCode, PROVIDER_CODES } from "@/assistant/errors";
import { EvidenceTables } from "@/assistant/EvidenceTable";
import { safeHref } from "@/assistant/href";
import { ProposalCard } from "@/assistant/ProposalCard";
import {
  answerOf,
  type ConversationState,
  evidenceOf,
  type Notice,
  progressOf,
  toolCounts,
  type Turn,
} from "@/assistant/reducer";
import { AnswerText, cleanText, evidenceLabel } from "@/assistant/text";
import { usePermissions } from "@/auth/usePermissions";

/** 답 위의 띠로 보이는 알림(나머지는 답 아래 작은 줄) */
const BANDS = new Set(["no_evidence", "refusal"]);

/** 알림 한 줄의 글: 아는 코드는 번역, 모르는 코드는 서버 문구 */
function useNoticeText() {
  const { t, i18n } = useTranslation();
  return (n: Notice): string => {
    if (n.code === "fallback") {
      // 서버 문구 "another model (<이름>) is answering"의 모델 이름(서버가 ASCII 96자로 다듬은 것)
      const model = /\(([\x20-\x7e]{1,96})\)/.exec(n.message)?.[1] ?? "";
      return t("assistant.notice.fallback", { model });
    }
    const key = `assistant.notice.${n.code}`;
    return i18n.exists(key) ? t(key) : cleanText(n.message);
  };
}

function Progress({ turn, running }: { turn: Turn; running: boolean }) {
  const { t } = useTranslation();
  const counts = toolCounts(turn);
  const thoughts = cleanText(progressOf(turn));
  if (counts.length === 0 && !thoughts && !running) {
    return null;
  }
  const toolName = (tool: string) => t(`assistant.tool.${tool}`, { defaultValue: tool });
  const summary = counts.map(([tool, n]) => `${toolName(tool)} ${n}`).join(" · ");
  return (
    <details data-progress className="rounded-md border bg-muted/40 text-xs">
      <summary className="flex cursor-pointer items-center gap-2 px-2.5 py-1.5 text-muted-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring">
        {running && (
          <LoaderCircle aria-hidden className="size-3.5 animate-spin motion-reduce:animate-none" />
        )}
        <span className="min-w-0 flex-1 break-words">
          {t(running ? "assistant.progress.gathering" : "assistant.progress.looked")}
          {summary && ` — ${summary}`}
        </span>
      </summary>
      <div className="flex flex-col gap-2 border-t px-2.5 py-2">
        {turn.calls.length > 0 && (
          <ul aria-label={t("assistant.progress.calls")} className="flex flex-col gap-1">
            {turn.calls.map((call) => (
              <li key={call.id} className="flex flex-wrap items-baseline gap-x-2">
                <span className="font-medium">{toolName(call.tool)}</span>
                <span className="min-w-0 break-all text-muted-foreground">
                  {cleanText(call.summary)}
                </span>
                {call.status === undefined ? (
                  <span className="text-muted-foreground">{t("assistant.progress.running")}</span>
                ) : call.status !== "ok" ? (
                  <span className="text-warning-fg">
                    {t(`assistant.progress.status.${call.status}`)}
                  </span>
                ) : (
                  call.evidence && (
                    <span className="font-mono text-muted-foreground">{call.evidence}</span>
                  )
                )}
              </li>
            ))}
          </ul>
        )}
        {thoughts && (
          <p className="break-words whitespace-pre-wrap text-muted-foreground">{thoughts}</p>
        )}
      </div>
    </details>
  );
}

function EvidenceList({ items, onNavigate }: { items: AiEvidence[]; onNavigate?(): void }) {
  const { t } = useTranslation();
  if (items.length === 0) {
    return null;
  }
  return (
    <section className="flex flex-col gap-1 text-xs">
      <h3 className="font-medium text-muted-foreground">{t("assistant.evidence.title")}</h3>
      <ul className="flex flex-col gap-0.5">
        {items.map((e) => {
          const href = safeHref(e.href);
          const label = evidenceLabel(t, e);
          return (
            <li key={e.id} className="flex gap-1.5">
              <span className="font-mono text-muted-foreground">[{e.id}]</span>
              {href ? (
                <Link
                  to={href}
                  onClick={onNavigate}
                  className="min-w-0 break-words text-brand underline-offset-4 hover:underline"
                >
                  {label}
                </Link>
              ) : (
                <span className="min-w-0 break-words">{label}</span>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

function TurnView({
  turn,
  running,
  evidence,
  proposals,
  owner,
  onCard,
  onNavigate,
}: {
  turn: Turn;
  running: boolean;
  evidence: ReadonlyMap<string, AiEvidence>;
  proposals: Record<string, AiProposal>;
  owner: boolean;
  onCard(next: AiProposal): void;
  onNavigate?(): void;
}) {
  const { t } = useTranslation();
  const admin = usePermissions().has("cluster.admin");
  const noticeText = useNoticeText();
  const answer = answerOf(turn);
  const bands = turn.notices.filter((n) => BANDS.has(n.code));
  const lines = turn.notices.filter((n) => !BANDS.has(n.code));
  // 멈춤 까닭 가운데 알림·오류로 이미 말하지 않은 것
  const stopNote =
    turn.stop && ["cancelled", "timeout", "interrupted", "session_ended"].includes(turn.stop)
      ? t(`assistant.stop.${turn.stop}`)
      : turn.stop === "max_tokens" && !turn.notices.some((n) => n.code === "truncated")
        ? t("assistant.notice.truncated")
        : turn.stop === "incomplete" && !turn.notices.some((n) => n.code === "incomplete")
          ? t("assistant.notice.incomplete")
          : null;
  return (
    <li data-turn={turn.n} className="flex flex-col gap-2.5">
      {turn.question && (
        <div className="flex justify-end">
          <p
            data-question
            className="max-w-[85%] rounded-2xl rounded-br-sm bg-muted px-3 py-2 text-[13.5px] break-words whitespace-pre-wrap"
          >
            <span className="sr-only">{t("assistant.you")}: </span>
            {turn.question}
          </p>
        </div>
      )}
      <Progress turn={turn} running={running} />
      {bands.map((n) => (
        <p
          key={n.code}
          role="note"
          data-notice={n.code}
          className="rounded-md bg-warning-soft px-3 py-2 text-[13px] text-warning-fg"
        >
          {noticeText(n)}
        </p>
      ))}
      {answer && <AnswerText text={answer} evidence={evidence} onNavigate={onNavigate} />}
      {running && !answer && (
        <p className="text-[13px] text-muted-foreground">{t("assistant.thinking")}</p>
      )}
      {lines.length > 0 && (
        <ul className="flex flex-col gap-0.5 text-xs text-muted-foreground">
          {lines.map((n) => (
            <li key={n.code} data-notice={n.code}>
              {noticeText(n)}
            </li>
          ))}
        </ul>
      )}
      {stopNote && <p className="text-xs text-muted-foreground">{stopNote}</p>}
      {turn.error && (
        <div
          role="alert"
          data-error={turn.error.code}
          className={cn("rounded-md bg-danger-soft px-3 py-2 text-[13px] text-danger-fg")}
        >
          <p>{explainCode(t, turn.error.code, cleanText(turn.error.message))}</p>
          {/* 공급자가 준 까닭은 서버가 관리자에게만 보낸다 — 그때만 원문을 덧붙인다 */}
          {admin && PROVIDER_CODES.includes(turn.error.code) && (
            <p className="mt-1 font-mono text-xs break-words">{cleanText(turn.error.message)}</p>
          )}
        </div>
      )}
      {turn.proposals.map((id) => {
        const proposal = proposals[id];
        return (
          proposal && <ProposalCard key={id} proposal={proposal} owner={owner} onChange={onCard} />
        );
      })}
      {!running && <EvidenceTables items={turn.evidence} onNavigate={onNavigate} />}
      {!running && <EvidenceList items={turn.evidence} onNavigate={onNavigate} />}
    </li>
  );
}

/** 대화의 차례들 */
export function ConversationView({
  state,
  owner,
  onCard,
  onNavigate,
}: {
  state: ConversationState;
  owner: boolean;
  onCard(next: AiProposal): void;
  onNavigate?(): void;
}) {
  const { t } = useTranslation();
  const evidence = evidenceOf(state);
  return (
    <ol aria-label={t("assistant.conversation")} className="flex flex-col gap-6">
      {state.turns.map((turn, i) => (
        <TurnView
          key={turn.n}
          turn={turn}
          running={state.running && i === state.turns.length - 1 && turn.stop === undefined}
          evidence={evidence}
          proposals={state.proposals}
          owner={owner}
          onCard={onCard}
          onNavigate={onNavigate}
        />
      ))}
    </ol>
  );
}
