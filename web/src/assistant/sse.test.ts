import { createSseParser, toSeqEvent } from "@/assistant/sse";

const STREAM =
  ": keep-alive\n\n" +
  'id: 1\nevent: turn_start\ndata: {"type":"turn_start","turn":1}\n\n' +
  'id: 2\r\nevent: text\r\ndata: {"type":"text","text":"한글 답"}\r\n\r\n' +
  "id: 3\ndata: line one\ndata: line two\n\n";

it("parses events at any chunk boundary", () => {
  const whole = createSseParser().push(STREAM);
  expect(whole).toEqual([
    { id: "1", data: '{"type":"turn_start","turn":1}' },
    { id: "2", data: '{"type":"text","text":"한글 답"}' },
    { id: "3", data: "line one\nline two" },
  ]);
  for (let size = 1; size < 12; size += 1) {
    const parser = createSseParser();
    const got = [];
    for (let at = 0; at < STREAM.length; at += size) {
      got.push(...parser.push(STREAM.slice(at, at + size)));
    }
    expect(got).toEqual(whole);
  }
});

it("turns a message into a numbered event and drops malformed ones", () => {
  expect(toSeqEvent({ id: "4", data: '{"type":"turn_end","stop_reason":"end_turn"}' })).toEqual({
    seq: 4,
    event: { type: "turn_end", stop_reason: "end_turn" },
  });
  expect(toSeqEvent({ data: '{"type":"text","text":"x"}' })).toBeNull();
  expect(toSeqEvent({ id: "5", data: "not json" })).toBeNull();
  expect(toSeqEvent({ id: "5", data: '"a string"' })).toBeNull();
  expect(toSeqEvent({ id: "-1", data: '{"type":"text","text":"x"}' })).toBeNull();
});

it("refuses an endless line", () => {
  const parser = createSseParser();
  expect(() => parser.push(`data: ${"x".repeat((1 << 20) + 10)}`)).toThrow(/too large/);
});
