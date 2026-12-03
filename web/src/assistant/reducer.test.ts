import type { AiEvent } from "@/assistant/api";
import { E1, proposal, seq, TYPICAL, usage } from "@/assistant/fixtures";
import {
  answerOf,
  EMPTY,
  evidenceOf,
  progressOf,
  reduce,
  reduceAll,
  toolCounts,
  withCard,
} from "@/assistant/reducer";

const fold = (events: AiEvent[]) => reduceAll(seq(events));
const last = (events: AiEvent[]) => fold(events).turns.at(-1)!;

it("folds a typical turn: question, tool call with its evidence, the answer, tokens", () => {
  const state = fold(TYPICAL);
  expect(state.running).toBe(false);
  expect(state.lastSeq).toBe(TYPICAL.length);
  const [turn] = state.turns;
  expect(turn).toMatchObject({
    n: 1,
    question: "why is web-1 slow?",
    stop: "end_turn",
    tokens: 120 + 30 + 300 + 40,
    calls: [{ id: "t1", tool: "metrics", summary: "vm web-1 24h", status: "ok", evidence: "e1" }],
    evidence: [E1],
  });
  expect(answerOf(turn!)).toBe("CPU was at 97% from 02:00 [e1].");
  expect(progressOf(turn!)).toBe("Looking at metrics. ");
  expect(toolCounts(turn!)).toEqual([["metrics", 1]]);
  expect(evidenceOf(state).get("e1")).toEqual(E1);
});

// 이벤트열 → 마지막 차례에서 볼 것
it.each<{ name: string; events: AiEvent[]; want: Record<string, unknown> }>([
  {
    name: "stream_reset discards text and progress since turn_start",
    events: [
      { type: "turn_start", turn: 1 },
      { type: "progress", text: "thinking" },
      { type: "text", text: "half an ans" },
      { type: "notice", code: "stream_reset", message: "the connection dropped" },
      { type: "text", text: "The answer." },
    ],
    want: { answer: "The answer.", progress: "", notices: [] },
  },
  {
    name: "stream_reset keeps what an earlier usage committed",
    events: [
      { type: "turn_start", turn: 1 },
      { type: "progress", text: "first call. " },
      { type: "text", text: "Kept. " },
      usage(),
      { type: "progress", text: "second call" },
      { type: "text", text: "dropped" },
      { type: "notice", code: "stream_reset", message: "retrying" },
      { type: "text", text: "Again." },
    ],
    want: { answer: "Kept. Again.", progress: "first call. " },
  },
  {
    name: "a refusal resets the text and ends with its notice",
    events: [
      { type: "turn_start", turn: 1 },
      { type: "text", text: "Sure, here is" },
      { type: "notice", code: "stream_reset", message: "the model declined" },
      usage(),
      { type: "notice", code: "refusal", message: "the model declined (policy)" },
      { type: "turn_end", stop_reason: "refusal" },
    ],
    want: { answer: "", stop: "refusal", noticeCodes: ["refusal"] },
  },
  {
    name: "interleaved tool events land on the right call",
    events: [
      { type: "turn_start", turn: 1 },
      usage(),
      { type: "tool_call", id: "a", tool: "metrics", summary: "node svc01" },
      { type: "tool_call", id: "b", tool: "alerts", summary: "active" },
      { type: "tool_call", id: "c", tool: "metrics", summary: "vm web-1" },
      { type: "tool_result", id: "b", status: "forbidden", bytes: 30 },
      { type: "evidence", evidence: { ...E1, id: "e2" } },
      { type: "tool_result", id: "c", status: "ok", evidence: "e2", bytes: 900 },
      { type: "tool_result", id: "a", status: "not_found", bytes: 40 },
    ],
    want: {
      calls: [
        { id: "a", tool: "metrics", summary: "node svc01", status: "not_found" },
        { id: "b", tool: "alerts", summary: "active", status: "forbidden" },
        { id: "c", tool: "metrics", summary: "vm web-1", status: "ok", evidence: "e2" },
      ],
      counts: [
        ["metrics", 2],
        ["alerts", 1],
      ],
    },
  },
  {
    name: "notices are kept once each, in order",
    events: [
      { type: "turn_start", turn: 1 },
      { type: "notice", code: "fallback", message: "another model (claude-x) is answering" },
      { type: "notice", code: "fallback", message: "another model (claude-x) is answering" },
      { type: "notice", code: "tool_limit", message: "limit" },
      { type: "notice", code: "citations_removed", message: "1 removed" },
      { type: "notice", code: "no_evidence", message: "none" },
    ],
    want: { noticeCodes: ["fallback", "tool_limit", "citations_removed", "no_evidence"] },
  },
  ...(
    [
      ["max_tokens", "truncated"],
      ["incomplete", "incomplete"],
    ] as const
  ).map(([stop, code]) => ({
    name: `${stop} keeps the text shown so far`,
    events: [
      { type: "turn_start", turn: 1 },
      { type: "text", text: "A long ans" },
      usage(),
      { type: "notice", code, message: "cut" },
      { type: "turn_end", stop_reason: stop },
    ] as AiEvent[],
    want: { answer: "A long ans", stop, noticeCodes: [code] },
  })),
  {
    name: "a cancelled turn keeps the text that was streaming",
    events: [
      { type: "turn_start", turn: 1 },
      { type: "text", text: "Partial" },
      { type: "turn_end", stop_reason: "cancelled" },
    ],
    want: { answer: "Partial", stop: "cancelled" },
  },
  {
    name: "a budget stop carries its error",
    events: [
      { type: "turn_start", turn: 1 },
      { type: "error", code: "ai_budget", message: "the daily token budget is used up" },
      { type: "turn_end", stop_reason: "budget" },
    ],
    want: { stop: "budget", error: { code: "ai_budget" } },
  },
])("$name", ({ events, want }) => {
  const turn = last(events);
  const got: Record<string, unknown> = {
    answer: answerOf(turn),
    progress: progressOf(turn),
    stop: turn.stop,
    notices: turn.notices,
    noticeCodes: turn.notices.map((n) => n.code),
    calls: turn.calls,
    counts: toolCounts(turn),
    error: turn.error,
  };
  for (const [key, value] of Object.entries(want)) {
    if (key === "error") {
      expect(got.error).toMatchObject(value as object);
    } else {
      expect(got[key]).toEqual(value);
    }
  }
});

it("counts each seq once, so a reconnect that replays events changes nothing", () => {
  const events = seq(TYPICAL);
  // 7번째까지 받고 끊겼다가, 서버가 5번째부터 다시 보낸다
  const first = events.slice(0, 7).reduce(reduce, EMPTY);
  expect(first.lastSeq).toBe(7);
  expect(first.running).toBe(true);
  const resumed = events.slice(4).reduce(reduce, first);
  expect(resumed).toEqual(reduceAll(events));
  expect(answerOf(resumed.turns[0]!)).toBe("CPU was at 97% from 02:00 [e1].");
  expect(resumed.turns[0]!.calls).toHaveLength(1);
});

it("starts a new turn for a follow-up and keeps evidence of earlier turns", () => {
  const state = fold([
    ...TYPICAL,
    { type: "turn_start", turn: 2 },
    { type: "user", text: "and now?" },
    { type: "text", text: "Still [e1]." },
  ]);
  expect(state.turns.map((t) => t.n)).toEqual([1, 2]);
  expect(state.running).toBe(true);
  expect(state.turns[1]!.stop).toBeUndefined();
  expect(evidenceOf(state).has("e1")).toBe(true);
});

it("shows a proposal on its turn and replaces it on updates, also outside a turn", () => {
  const pending = proposal();
  const during = fold([
    { type: "turn_start", turn: 1 },
    usage(),
    { type: "tool_call", id: "t1", tool: "propose_change", summary: "stop web-1" },
    { type: "proposal", proposal: pending },
    { type: "tool_result", id: "t1", status: "ok", bytes: 90 },
    { type: "text", text: "I proposed stopping it." },
    usage(),
    { type: "turn_end", stop_reason: "end_turn" },
  ]);
  expect(during.turns[0]!.proposals).toEqual([pending.id]);
  expect(during.proposals[pending.id]!.state).toBe("pending");
  // 승인(차례 밖)의 `proposal_update`
  const applied = proposal({ state: "applied", result: { status: 202, task: "t-9" } });
  const after = reduce(during, { seq: 9, event: { type: "proposal_update", proposal: applied } });
  expect(after.running).toBe(false);
  expect(after.turns[0]!.proposals).toEqual([pending.id]);
  expect(after.proposals[pending.id]).toEqual(applied);
  // 이 화면이 한 승인의 답
  const stale = proposal({ state: "stale", preview_hash: "hash-2" });
  expect(withCard(during, stale).proposals[pending.id]!.preview_hash).toBe("hash-2");
});

it("ignores unknown event types from a newer server", () => {
  const state = fold([
    { type: "turn_start", turn: 1 },
    { type: "something_new", text: "?" } as unknown as AiEvent,
    { type: "text", text: "ok" },
  ]);
  expect(answerOf(state.turns[0]!)).toBe("ok");
  expect(state.lastSeq).toBe(3);
});
