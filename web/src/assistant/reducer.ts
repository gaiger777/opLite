// 대화 흐름 줄이기(계획 84 §8.1·§13): 서버의 이벤트열(기록 `GET …/{id}`의 `events`와 SSE가 같은 꼴)을 화면 상태로 접는다.
// 순수 함수다 — 같은 이벤트열은 늘 같은 상태가 된다(다시 이어 받은 흐름이 겹쳐도 `seq`로 한 번만 센다).
import type { AiEvent, AiEvidence, AiProposal, AiSeqEvent, AiToolStatus } from "@/assistant/api";

export interface ToolCall {
  id: string;
  tool: string;
  summary: string;
  /** 결과가 오기 전에는 없다(도는 중) */
  status?: AiToolStatus;
  evidence?: string;
}

export interface Notice {
  code: string;
  message: string;
}

/** 차례 하나: 질문 → (모델 호출 → 도구 …) → 답 */
export interface Turn {
  n: number;
  question: string;
  calls: ToolCall[];
  /** 굳은 생각 요약(끝난 모델 호출의 것) */
  progress: string;
  /** 지금 모델 호출이 내는 중인 생각 요약 — `stream_reset`이 버린다 */
  pendingProgress: string;
  /** 굳은 답 */
  text: string;
  /** 지금 모델 호출이 내는 중인 답 — `stream_reset`이 버린다 */
  pendingText: string;
  evidence: AiEvidence[];
  notices: Notice[];
  /** 이 차례에 나온 제안 id(내용은 `ConversationState.proposals`) */
  proposals: string[];
  error?: Notice;
  /** `turn_end`의 멈춤 까닭. 없으면 아직 돈다. */
  stop?: string;
  /** 이 차례가 쓴 토큰(입력 + 캐시 쓰기 + 출력) */
  tokens: number;
}

export interface ConversationState {
  turns: Turn[];
  /** 마지막으로 받은 `seq`(다시 이을 자리 — `?after=`·`Last-Event-ID`) */
  lastSeq: number;
  running: boolean;
  /** 제안 id → 가장 새 카드 */
  proposals: Record<string, AiProposal>;
}

export const EMPTY: ConversationState = { turns: [], lastSeq: 0, running: false, proposals: {} };

function newTurn(n: number): Turn {
  return {
    n,
    question: "",
    calls: [],
    progress: "",
    pendingProgress: "",
    text: "",
    pendingText: "",
    evidence: [],
    notices: [],
    proposals: [],
    tokens: 0,
  };
}

/** 화면에 보일 답(굳은 것 + 내는 중인 것) */
export function answerOf(turn: Turn): string {
  return turn.text + turn.pendingText;
}

/** 화면에 보일 생각 요약 */
export function progressOf(turn: Turn): string {
  return turn.progress + turn.pendingProgress;
}

/** 대화의 모든 근거(id → 근거). 근거 id는 대화 안에서 하나다. */
export function evidenceOf(state: ConversationState): Map<string, AiEvidence> {
  const all = new Map<string, AiEvidence>();
  for (const turn of state.turns) {
    for (const e of turn.evidence) {
      all.set(e.id, e);
    }
  }
  return all;
}

function withProposal(state: ConversationState, turn: Turn, proposal: AiProposal) {
  const known = state.turns.some((t) => t.proposals.includes(proposal.id));
  return {
    turn: known ? turn : { ...turn, proposals: [...turn.proposals, proposal.id] },
    proposals: { ...state.proposals, [proposal.id]: proposal },
  };
}

function step(state: ConversationState, event: AiEvent): ConversationState {
  if (event.type === "turn_start") {
    return { ...state, running: true, turns: [...state.turns, newTurn(event.turn)] };
  }
  // 차례 밖의 이벤트(승인·거절의 `proposal_update`)는 마지막 차례에 붙인다. 차례가 하나도 없으면 빈 차례를 연다.
  const turns = state.turns.length > 0 ? state.turns : [newTurn(0)];
  const last = turns[turns.length - 1]!;
  const put = (turn: Turn, more: Partial<ConversationState> = {}): ConversationState => ({
    ...state,
    ...more,
    turns: [...turns.slice(0, -1), turn],
  });
  switch (event.type) {
    case "user":
      return put({ ...last, question: event.text });
    case "progress":
      return put({ ...last, pendingProgress: last.pendingProgress + event.text });
    case "text":
      return put({ ...last, pendingText: last.pendingText + event.text });
    case "usage": {
      // 모델 호출 하나가 끝났다: 그 호출의 글이 굳는다(이 뒤의 `stream_reset`은 이것을 버리지 않는다).
      const u = event.usage;
      return put({
        ...last,
        text: last.text + last.pendingText,
        pendingText: "",
        progress: last.progress + last.pendingProgress,
        pendingProgress: "",
        tokens: last.tokens + u.input_tokens + u.cache_creation_input_tokens + u.output_tokens,
      });
    }
    case "notice":
      if (event.code === "stream_reset") {
        // 마지막 `usage`(없으면 `turn_start`) 뒤의 글·진행을 버린다
        return put({ ...last, pendingText: "", pendingProgress: "" });
      }
      if (last.notices.some((n) => n.code === event.code)) {
        return state;
      }
      return put({
        ...last,
        notices: [...last.notices, { code: event.code, message: event.message }],
      });
    case "tool_call":
      return put({
        ...last,
        calls: [
          ...last.calls.filter((c) => c.id !== event.id),
          { id: event.id, tool: event.tool, summary: event.summary },
        ],
      });
    case "tool_result":
      return put({
        ...last,
        calls: last.calls.map((c) =>
          c.id === event.id
            ? { ...c, status: event.status, ...(event.evidence && { evidence: event.evidence }) }
            : c,
        ),
      });
    case "evidence":
      return put({
        ...last,
        evidence: [...last.evidence.filter((e) => e.id !== event.evidence.id), event.evidence],
      });
    case "proposal":
    case "proposal_update": {
      const { turn, proposals } = withProposal({ ...state, turns }, last, event.proposal);
      return put(turn, { proposals });
    }
    case "error":
      return put({ ...last, error: { code: event.code, message: event.message } });
    case "turn_end":
      return put(
        {
          ...last,
          text: last.text + last.pendingText,
          pendingText: "",
          progress: last.progress + last.pendingProgress,
          pendingProgress: "",
          stop: event.stop_reason,
        },
        { running: false },
      );
    default:
      // 모르는 이벤트(새 서버)는 건너뛴다
      return state;
  }
}

/** 이벤트 하나를 더한다. 이미 받은 `seq`(다시 이은 흐름의 겹친 부분)는 버린다. */
export function reduce(state: ConversationState, { seq, event }: AiSeqEvent): ConversationState {
  if (seq <= state.lastSeq) {
    return state;
  }
  return { ...step(state, event), lastSeq: seq };
}

/** 이벤트열 전체를 접는다(기록 보기) */
export function reduceAll(events: readonly AiSeqEvent[], from = EMPTY): ConversationState {
  return events.reduce(reduce, from);
}

/** 이 화면이 한 승인·거절의 답(새 카드)을 넣는다 — 흐름의 `proposal_update`를 기다리지 않는다. */
export function withCard(state: ConversationState, proposal: AiProposal): ConversationState {
  return { ...state, proposals: { ...state.proposals, [proposal.id]: proposal } };
}

/** 진행 한 줄의 셈: 도구별 호출 수("지표 3 · 경보 1") */
export function toolCounts(turn: Turn): [string, number][] {
  const counts = new Map<string, number>();
  for (const call of turn.calls) {
    counts.set(call.tool, (counts.get(call.tool) ?? 0) + 1);
  }
  return [...counts];
}
