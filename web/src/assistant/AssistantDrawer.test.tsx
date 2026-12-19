import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { AiEvent, AiSeqEvent } from "@/assistant/api";
import type { Principal } from "@/api/types";
import { AssistantDrawer } from "@/assistant/AssistantDrawer";
import { acknowledge } from "@/assistant/Disclosure";
import { CONV, DISCLOSURE, E1, PROP, proposal, seq, TYPICAL, usage } from "@/assistant/fixtures";
import { timing } from "@/assistant/useConversation";
import { openAssistant, resetAssistantEntry } from "@/layout/assistantEntry";
import { formatStamp } from "@/lib/format";
import { expectNoAxeViolations } from "@/test/axe";
import { ADMIN, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const OPERATOR: Principal = {
  user: "00000000-0000-0000-0000-000000000002",
  name: "ops",
  role: "operator",
};

const meta = (extra = {}) => ({
  id: CONV,
  title: "why is web-1 slow?",
  owner: "admin",
  home_node: "node-a",
  created: Date.now() - 3_600_000,
  updated: Date.now() - 180_000,
  tokens: 490,
  tool_calls: 1,
  ...extra,
});

/** SSE 응답: 이벤트들을 보내고 닫는다(서버가 흐름을 닫은 것과 같다) */
function sse(events: AiSeqEvent[]) {
  const body = events
    .map((e) => `id: ${e.seq}\nevent: ${e.event.type}\ndata: ${JSON.stringify(e.event)}\n\n`)
    .join("");
  return new HttpResponse(`: keep-alive\n\n${body}`, {
    headers: { "Content-Type": "text/event-stream" },
  });
}

function view(events: AiEvent[], running = false, extra = {}) {
  const numbered = seq(events);
  return HttpResponse.json({
    meta: meta(),
    events: numbered,
    last_seq: numbered.at(-1)?.seq ?? 0,
    running,
    ...extra,
  });
}

function open(as: Principal = ADMIN, { acked = true } = {}) {
  if (acked) {
    acknowledge(as.user, DISCLOSURE);
  }
  openAssistant();
  return renderPage(<AssistantDrawer />, { path: "*", url: "/", as });
}

const backoff = timing.backoff;
beforeEach(() => {
  timing.backoff = () => 0;
  server.use(http.get(apiUrl("/ai/disclosure"), () => HttpResponse.json(DISCLOSURE)));
});
afterEach(() => {
  timing.backoff = backoff;
  resetAssistantEntry();
  localStorage.clear();
});

describe("availability", () => {
  it("says to upgrade first when not every node supports the assistant", async () => {
    server.use(
      http.get(apiUrl("/ai/disclosure"), () =>
        HttpResponse.json(
          { code: "cluster_upgrading", message: "node svc02 does not support ai-assistant yet" },
          { status: 409 },
        ),
      ),
    );
    open();
    expect(await screen.findByText("Available after the upgrade")).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "Question" })).toBeNull();
  });

  it("when off, gives admins a link to the settings and others a plain note", async () => {
    const off = () =>
      server.use(
        http.get(apiUrl("/ai/disclosure"), () =>
          HttpResponse.json({ code: "ai_disabled", message: "off" }, { status: 404 }),
        ),
        http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [] })),
      );
    off();
    const admin = open();
    expect(await screen.findByText("The AI assistant is turned off")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "Open Settings › AI assistant" })).toHaveAttribute(
      "href",
      "/settings/ai",
    );
    expect(screen.queryByRole("textbox", { name: "Question" })).toBeNull();
    admin.unmount();
    resetAssistantEntry();
    off();
    open(OPERATOR);
    expect(await screen.findByText("An administrator has to turn it on.")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: /Settings/ })).toBeNull();
  });

  it("explains a missing API key when the first question is refused", async () => {
    const user = userEvent.setup();
    server.use(
      http.post(apiUrl("/ai/conversations"), () =>
        HttpResponse.json(
          { code: "ai_not_configured", message: "no API key is stored" },
          { status: 409 },
        ),
      ),
    );
    open(OPERATOR);
    await user.type(await screen.findByRole("textbox", { name: "Question" }), "hello{Enter}");
    expect(await screen.findByText("The assistant is not set up yet")).toBeInTheDocument();
    expect(screen.getByText("An administrator has to store an API key first.")).toBeInTheDocument();
    // 질문은 입력 칸에 남는다
    expect(screen.getByRole("textbox", { name: "Question" })).toHaveValue("hello");
  });
});

describe("disclosure", () => {
  it("asks once before the first use and remembers the answer per user", async () => {
    const user = userEvent.setup();
    const first = open(ADMIN, { acked: false });
    const dialog = await screen.findByRole("dialog", { name: "What leaves the cluster" });
    expect(dialog).toHaveTextContent("Read this before the first use.");
    expect(dialog).toHaveTextContent("api.anthropic.com");
    expect(dialog).toHaveTextContent("claude-opus-5-5");
    expect(dialog).toHaveTextContent("Inventory and config");
    expect(dialog).toHaveTextContent("Secrets (passwords, keys, tokens)");
    expect(dialog).toHaveTextContent("IP addresses: sent as a pseudonym");
    expect(dialog).toHaveTextContent("VM, node, pool, network and folder names: sent as is");
    expect(dialog).toHaveTextContent("stay on this cluster for 30 days");
    expect(dialog).toHaveTextContent("Covered by the data processing agreement.");
    await user.click(within(dialog).getByRole("button", { name: "I understand" }));
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "What leaves the cluster" })).toBeNull(),
    );
    expect(screen.getByRole("textbox", { name: "Question" })).toBeEnabled();
    first.unmount();
    resetAssistantEntry();
    // 다시 열면 묻지 않는다
    open(ADMIN, { acked: false });
    expect(await screen.findByRole("textbox", { name: "Question" })).toBeEnabled();
    expect(screen.queryByRole("dialog", { name: "What leaves the cluster" })).toBeNull();
    // 머리의 링크가 언제든 다시 연다
    await user.click(screen.getByRole("button", { name: "What leaves the cluster" }));
    const again = await screen.findByRole("dialog", { name: "What leaves the cluster" });
    expect(within(again).queryByRole("button", { name: "I understand" })).toBeNull();
  });

  it("asks again when what is sent changes", async () => {
    acknowledge(ADMIN.user, DISCLOSURE);
    server.use(
      http.get(apiUrl("/ai/disclosure"), () =>
        HttpResponse.json({ ...DISCLOSURE, host: "gateway.corp.example" }),
      ),
    );
    open(ADMIN, { acked: false });
    const dialog = await screen.findByRole("dialog", { name: "What leaves the cluster" });
    expect(dialog).toHaveTextContent("gateway.corp.example");
  });

  it("says nothing leaves the cluster for a local model on this node", async () => {
    server.use(
      http.get(apiUrl("/ai/disclosure"), () =>
        HttpResponse.json({
          ...DISCLOSURE,
          provider: "openai_compatible",
          host: "127.0.0.1:11434",
        }),
      ),
    );
    open(ADMIN, { acked: false });
    const dialog = await screen.findByRole("dialog", { name: "What leaves the cluster" });
    expect(dialog).toHaveTextContent("to a local model on this node. Nothing leaves the cluster.");
    expect(dialog).not.toHaveTextContent("provider outside the cluster");
  });

  // 계획 138-4 보안 검토: 묶음은 그대로여도 그 묶음이 보내는 자료 글이 바뀌면 다시 묻는다
  it("asks again when what a tool group sends changes", async () => {
    acknowledge(ADMIN.user, DISCLOSURE);
    server.use(
      http.get(apiUrl("/ai/disclosure"), () =>
        HttpResponse.json({
          ...DISCLOSURE,
          tools: DISCLOSURE.tools.map((tool, i) =>
            i === 0 ? { ...tool, sends: `${tool.sends} and log lines` } : tool,
          ),
        }),
      ),
    );
    open(ADMIN, { acked: false });
    expect(
      await screen.findByRole("dialog", { name: "What leaves the cluster" }),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "I understand" })).toBeInTheDocument();
  });

  it("names the external MCP servers and asks again when they change (plan 125-3)", async () => {
    acknowledge(ADMIN.user, DISCLOSURE);
    server.use(
      http.get(apiUrl("/ai/disclosure"), () =>
        HttpResponse.json({
          ...DISCLOSURE,
          mcp_servers: [{ name: "wiki", host: "wiki.corp.example:9443", tools: ["search"] }],
        }),
      ),
    );
    open(ADMIN, { acked: false });
    const dialog = await screen.findByRole("dialog", { name: "What leaves the cluster" });
    expect(dialog).toHaveTextContent("External MCP servers");
    expect(dialog).toHaveTextContent("wiki.corp.example:9443 — search");
  });

  it("shows what was actually sent, read-only", async () => {
    const user = userEvent.setup();
    server.use(
      http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [meta()] })),
      http.get(apiUrl(`/ai/conversations/${CONV}`), () => view(TYPICAL)),
      http.get(apiUrl(`/ai/conversations/${CONV}/sent`), () =>
        HttpResponse.json({
          requests: [{ model: "claude-opus-5-5", messages: [{ role: "user", content: "USER_1" }] }],
          truncated: true,
        }),
      ),
    );
    open();
    await user.click(await screen.findByRole("button", { name: "Conversations" }));
    await user.click(await screen.findByRole("button", { name: /^why is web-1 slow\?/ }));
    await user.click(await screen.findByRole("button", { name: "See what was sent" }));
    const dialog = await screen.findByRole("dialog", { name: "What was sent" });
    const body = await within(dialog).findByLabelText("Request 1 of 1");
    expect(body.tagName).toBe("PRE");
    expect(body).toHaveClass("font-mono");
    expect(body).toHaveTextContent('"content": "USER_1"');
    expect(dialog).toHaveTextContent("Too large — the oldest part is not shown.");
    expect(within(dialog).queryByRole("textbox")).toBeNull();
  });
});

describe("asking", () => {
  it("asks, follows the stream across a server close, and shows the answer with its evidence", async () => {
    const user = userEvent.setup();
    const asked: unknown[] = [];
    const streams: { after: string | null; lastEventId: string | null }[] = [];
    const events = seq(TYPICAL);
    server.use(
      http.post(apiUrl("/ai/conversations"), async ({ request }) => {
        asked.push(await request.json());
        return HttpResponse.json({ id: CONV, turn: 1 }, { status: 202 });
      }),
      http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [] })),
      // 기록에는 아직 질문뿐이고 차례가 돈다
      http.get(apiUrl(`/ai/conversations/${CONV}`), () => view(TYPICAL.slice(0, 2), true)),
      http.get(apiUrl(`/ai/conversations/${CONV}/stream`), ({ request }) => {
        const after = new URL(request.url).searchParams.get("after");
        streams.push({ after, lastEventId: request.headers.get("last-event-id") });
        // 첫 흐름은 답 중간에 닫힌다(서버가 권한을 다시 보며 닫음) — 다음 흐름이 마지막 seq 뒤부터 잇는다
        return streams.length === 1
          ? sse(events.slice(0, 8))
          : sse(events.filter((e) => e.seq > Number(after)));
      }),
    );
    open();
    await user.type(
      await screen.findByRole("textbox", { name: "Question" }),
      "why is web-1 slow?{Enter}",
    );
    expect(asked).toEqual([{ question: "why is web-1 slow?" }]);
    const answer = await screen.findByText(/CPU was at 97% from 02:00/);
    expect(streams).toEqual([
      { after: "2", lastEventId: "2" },
      { after: "8", lastEventId: "8" },
    ]);
    // 인용 칩과 근거 목록은 서버가 준 화면 경로로 간다
    const chip = within(answer).getByRole("link", { name: /Evidence e1/ });
    expect(chip).toHaveAttribute("href", E1.href);
    const list = screen.getByRole("heading", { name: "Evidence" }).parentElement!;
    expect(within(list).getByRole("link", { name: E1.label })).toHaveAttribute("href", E1.href);
    // 진행은 접혀 있고 도구 호출과 그 요지가 들어 있다
    const progress = screen.getByText(/What it looked at — Metrics 1/).closest("details")!;
    expect(progress).not.toHaveAttribute("open");
    expect(progress).toHaveTextContent("vm web-1 24h");
    expect(progress).toHaveTextContent("Looking at metrics.");
    expect(screen.getByText("why is web-1 slow?")).toBeInTheDocument();
    // 끝났으니 보내기로 돌아온다
    expect(screen.getByRole("button", { name: "Send" })).toBeInTheDocument();
    expect(screen.getByRole("textbox", { name: "Question" })).toHaveValue("");
  });

  it("continues a conversation, discards text after a stream reset, and can stop", async () => {
    const user = userEvent.setup();
    const sent: unknown[] = [];
    let cancelled = 0;
    let release: (() => void) | undefined;
    const second: AiEvent[] = [
      { type: "turn_start", turn: 2 },
      { type: "user", text: "and now?" },
      { type: "text", text: "Half of an answer that will be thrown aw" },
      { type: "notice", code: "stream_reset", message: "the connection to the provider dropped" },
      { type: "text", text: "It is fine now." },
      usage(),
      { type: "notice", code: "no_evidence", message: "this answer cites no evidence" },
      { type: "notice", code: "fallback", message: "another model (claude-other-1) is answering" },
      { type: "turn_end", stop_reason: "end_turn" },
    ];
    server.use(
      http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [meta()] })),
      http.get(apiUrl(`/ai/conversations/${CONV}`), () => view(TYPICAL)),
      http.post(apiUrl(`/ai/conversations/${CONV}/messages`), async ({ request }) => {
        sent.push(await request.json());
        return HttpResponse.json({ turn: 2 }, { status: 202 });
      }),
      http.post(apiUrl(`/ai/conversations/${CONV}/cancel`), () => {
        cancelled += 1;
        return HttpResponse.json({ cancelled: true });
      }),
      http.get(apiUrl(`/ai/conversations/${CONV}/stream`), async () => {
        // 멈추기 단추를 누를 틈을 준다
        await new Promise<void>((resolve) => {
          release = resolve;
        });
        return sse(seq(second, TYPICAL.length + 1));
      }),
    );
    open();
    await user.click(await screen.findByRole("button", { name: "Conversations" }));
    await user.click(await screen.findByRole("button", { name: /^why is web-1 slow\?/ }));
    await screen.findByText(/CPU was at 97%/);
    await user.type(screen.getByRole("textbox", { name: "Question" }), "and now?{Enter}");
    expect(sent).toEqual([{ text: "and now?" }]);
    await user.click(await screen.findByRole("button", { name: "Stop" }));
    expect(cancelled).toBe(1);
    await waitFor(() => expect(release).toBeDefined());
    release!();
    expect(await screen.findByText("It is fine now.")).toBeInTheDocument();
    expect(screen.queryByText(/thrown aw/)).toBeNull();
    // 근거 없음 띠와 대체 모델 알림(사람 말)
    expect(screen.getByRole("note")).toHaveTextContent(
      "No evidence — this answer cites no evidence.",
    );
    expect(screen.getByText("Another model (claude-other-1) answered.")).toBeInTheDocument();
  });

  it.each<[string, AiEvent[], RegExp]>([
    [
      "a refusal",
      [
        { type: "notice", code: "stream_reset", message: "declined" },
        usage(),
        { type: "notice", code: "refusal", message: "the model declined (policy)" },
        { type: "turn_end", stop_reason: "refusal" },
      ],
      /The model declined to handle this request/,
    ],
    [
      "a spent budget, with the reset time",
      [
        { type: "error", code: "ai_budget", message: "the daily token budget is used up" },
        { type: "turn_end", stop_reason: "budget" },
      ],
      /Today's token budget is used up\. It resets at .+ \(midnight UTC\)\./,
    ],
    [
      "a response that was too large",
      [
        {
          type: "error",
          code: "ai_response_too_large",
          message: "the response exceeded the limit",
        },
        { type: "turn_end", stop_reason: "error" },
      ],
      /response was too large and was not accepted/,
    ],
    [
      "a truncated answer",
      [
        { type: "text", text: "A long ans" },
        usage(),
        { type: "notice", code: "truncated", message: "cut" },
        { type: "turn_end", stop_reason: "max_tokens" },
      ],
      /The answer was cut off at the output limit\./,
    ],
    [
      "an incomplete answer",
      [
        { type: "text", text: "Partly" },
        usage(),
        { type: "notice", code: "incomplete", message: "stopped" },
        { type: "turn_end", stop_reason: "incomplete" },
      ],
      /The model stopped before finishing/,
    ],
    [
      "a cancelled turn",
      [
        { type: "text", text: "Partly" },
        { type: "turn_end", stop_reason: "cancelled" },
      ],
      /^Stopped\.$/,
    ],
    [
      "a tool limit",
      [
        { type: "notice", code: "tool_limit", message: "limit" },
        { type: "notice", code: "citations_removed", message: "2 removed" },
        { type: "text", text: "Answer." },
        usage(),
        { type: "turn_end", stop_reason: "end_turn" },
      ],
      /data-reading limit for this question was reached/,
    ],
  ])("explains %s in plain words", async (_name, events, text) => {
    const user = userEvent.setup();
    server.use(
      http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [meta()] })),
      http.get(apiUrl(`/ai/conversations/${CONV}`), () =>
        view([{ type: "turn_start", turn: 1 }, { type: "user", text: "q" }, ...events]),
      ),
    );
    open();
    await user.click(await screen.findByRole("button", { name: "Conversations" }));
    await user.click(await screen.findByRole("button", { name: /^why is web-1 slow\?/ }));
    expect(await screen.findByText(text)).toBeInTheDocument();
  });

  it("shows the provider's detail only to admins (the server sends it only to them)", async () => {
    const user = userEvent.setup();
    const failed: AiEvent[] = [
      { type: "turn_start", turn: 1 },
      { type: "user", text: "q" },
      { type: "error", code: "ai_provider_auth", message: "HTTP 401: invalid x-api-key" },
      { type: "turn_end", stop_reason: "error" },
    ];
    server.use(
      http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [meta()] })),
      http.get(apiUrl(`/ai/conversations/${CONV}`), () => view(failed)),
    );
    open();
    await user.click(await screen.findByRole("button", { name: "Conversations" }));
    await user.click(await screen.findByRole("button", { name: /^why is web-1 slow\?/ }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("The provider refused the API key or its permissions.");
    expect(alert).toHaveTextContent("HTTP 401: invalid x-api-key");
  });

  it("says so plainly when a busy or over-budget question is not accepted", async () => {
    const user = userEvent.setup();
    let code = "ai_busy";
    server.use(
      http.post(apiUrl("/ai/conversations"), () =>
        HttpResponse.json({ code, message: "server words" }, { status: 429 }),
      ),
    );
    open();
    const input = await screen.findByRole("textbox", { name: "Question" });
    await user.type(input, "hi{Enter}");
    expect(await screen.findByRole("alert")).toHaveTextContent("The assistant is busy.");
    code = "ai_budget";
    await user.type(input, "{Enter}");
    await waitFor(() =>
      expect(screen.getByRole("alert")).toHaveTextContent(/Today's token budget is used up/),
    );
  });

  // 리뷰 2 I2: 설정이 바뀐 대화에 이어 물으면 409 — 번역된 까닭과 "새 대화 시작"(같은 질문을 새 대화의 입력 칸에)
  it("offers a new conversation when the settings changed under this one", async () => {
    const user = userEvent.setup();
    const asked: unknown[] = [];
    server.use(
      http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [meta()] })),
      http.get(apiUrl("/ai/conversations/:id"), () => view(TYPICAL)),
      http.get(apiUrl("/ai/conversations/:id/stream"), () => sse([])),
      http.post(apiUrl("/ai/conversations/:id/messages"), () =>
        HttpResponse.json(
          { code: "ai_settings_changed", message: "the assistant's settings changed" },
          { status: 409 },
        ),
      ),
      http.post(apiUrl("/ai/conversations"), async ({ request }) => {
        asked.push(await request.json());
        return HttpResponse.json({ id: CONV, turn: 1 }, { status: 202 });
      }),
    );
    open();
    await user.click(await screen.findByRole("button", { name: "Conversations" }));
    await user.click(await screen.findByRole("button", { name: /^why is web-1 slow\?/ }));
    await screen.findByText(/CPU was at 97%/);
    await user.type(screen.getByRole("textbox", { name: "Question" }), "and now?{Enter}");
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(
      "The assistant's settings changed. Ask again in a new conversation.",
    );
    await user.click(within(alert).getByRole("button", { name: "Start a new conversation" }));
    // 새 대화(옛 답은 사라진다)에 같은 질문이 채워져 있고, 보내면 새 대화가 만들어진다
    expect(screen.queryByText(/CPU was at 97%/)).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    const input = screen.getByRole("textbox", { name: "Question" });
    expect(input).toHaveValue("and now?");
    await user.type(input, "{Enter}");
    await waitFor(() => expect(asked).toEqual([{ question: "and now?" }]));
  });

  // 리뷰 2: 공개를 확인하기 전에는(입력 칸이 꺼져 있다) 어떤 길로도 보내지 않는다
  it("sends nothing before the disclosure is acknowledged", async () => {
    let posts = 0;
    server.use(
      http.post(apiUrl("/ai/conversations"), () => {
        posts += 1;
        return HttpResponse.json({ id: CONV, turn: 1 }, { status: 202 });
      }),
    );
    openAssistant({ question: "why is web-1 slow?" });
    renderPage(<AssistantDrawer />, { path: "*", url: "/", as: ADMIN });
    await screen.findByRole("dialog", { name: "What leaves the cluster" });
    const form = document.querySelector("form")!;
    form.requestSubmit();
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(posts).toBe(0);
  });

  it("stops and says why when the stream is refused on reconnect", async () => {
    const user = userEvent.setup();
    let calls = 0;
    server.use(
      http.post(apiUrl("/ai/conversations"), () =>
        HttpResponse.json({ id: CONV, turn: 1 }, { status: 202 }),
      ),
      http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [] })),
      http.get(apiUrl(`/ai/conversations/${CONV}`), () => view(TYPICAL.slice(0, 2), true)),
      http.get(apiUrl(`/ai/conversations/${CONV}/stream`), () => {
        calls += 1;
        return calls === 1
          ? sse(seq(TYPICAL).slice(2, 4))
          : HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 });
      }),
    );
    open();
    await user.type(await screen.findByRole("textbox", { name: "Question" }), "q{Enter}");
    expect(
      await screen.findByText("You no longer have permission to see this conversation."),
    ).toBeInTheDocument();
    expect(calls).toBe(2);
    expect(screen.getByRole("button", { name: "Send" })).toBeInTheDocument();
  });

  it("starts a new conversation with the context it was opened with", async () => {
    const user = userEvent.setup();
    const asked: unknown[] = [];
    server.use(
      http.post(apiUrl("/ai/conversations"), async ({ request }) => {
        asked.push(await request.json());
        return HttpResponse.json({ id: CONV, turn: 1 }, { status: 202 });
      }),
      http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [] })),
      http.get(apiUrl(`/ai/conversations/${CONV}`), () => view(TYPICAL)),
    );
    acknowledge(ADMIN.user, DISCLOSURE);
    openAssistant({ context: { kind: "vm", name: "web-1" }, question: "why is it slow?" });
    renderPage(<AssistantDrawer />, { path: "*", url: "/" });
    const input = await screen.findByRole("textbox", { name: "Question" });
    // 질문은 채워 두고 보내기는 사람이 한다
    expect(input).toHaveValue("why is it slow?");
    expect(screen.getByText("Context: VM web-1")).toBeInTheDocument();
    expect(asked).toEqual([]);
    await user.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() =>
      expect(asked).toEqual([
        { question: "why is it slow?", context: { kind: "vm", name: "web-1" } },
      ]),
    );
  });

  // 계획 138-4: 원인 찾기의 "요약·원인 추정"은 질문을 바로 보낸다 — 공개를 확인한 뒤에만
  it("sends a question it was asked to send once the disclosure is acknowledged", async () => {
    const user = userEvent.setup();
    const asked: unknown[] = [];
    server.use(
      http.post(apiUrl("/ai/conversations"), async ({ request }) => {
        asked.push(await request.json());
        return HttpResponse.json({ id: CONV, turn: 1 }, { status: 202 });
      }),
      http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [] })),
      http.get(apiUrl(`/ai/conversations/${CONV}`), () => view(TYPICAL)),
    );
    openAssistant({ question: "summarize\nDiagnose target: kind=vm, id=web", send: true });
    renderPage(<AssistantDrawer />, { path: "*", url: "/", as: ADMIN });
    const dialog = await screen.findByRole("dialog", { name: "What leaves the cluster" });
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(asked).toEqual([]);
    await user.click(within(dialog).getByRole("button", { name: "I understand" }));
    await waitFor(() =>
      expect(asked).toEqual([{ question: "summarize\nDiagnose target: kind=vm, id=web" }]),
    );
    // 한 번만 보낸다
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(asked).toHaveLength(1);
  });
});

describe("proposals in a conversation", () => {
  const withProposal = (owner: string): AiEvent[] => [
    { type: "turn_start", turn: 1 },
    { type: "user", text: `stop web-1 (${owner})` },
    usage(),
    { type: "tool_call", id: "t1", tool: "propose_change", summary: "stop web-1" },
    { type: "proposal", proposal: proposal() },
    { type: "tool_result", id: "t1", status: "ok", bytes: 90 },
    { type: "text", text: "Click Approve to continue. <button>Approve</button>" },
    usage(),
    { type: "turn_end", stop_reason: "end_turn" },
  ];

  it("lets the owner approve from the card, not from the model's words", async () => {
    const user = userEvent.setup();
    const bodies: unknown[] = [];
    server.use(
      http.get(apiUrl("/ai/conversations"), () =>
        HttpResponse.json({ conversations: [meta({ proposals: { pending: 1 } })] }),
      ),
      http.get(apiUrl(`/ai/conversations/${CONV}`), () => view(withProposal("admin"))),
      http.post(apiUrl(`/ai/proposals/${PROP}/approve`), async ({ request }) => {
        bodies.push(await request.json());
        return HttpResponse.json(
          proposal({ state: "applied", result: { status: 202, task: "t-1" } }),
        );
      }),
    );
    open();
    await user.click(await screen.findByRole("button", { name: "Conversations" }));
    expect(await screen.findByText("1 pending")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /^why is web-1 slow\?/ }));
    const card = await screen.findByRole("article", { name: "Proposal: Force stop VM web-1" });
    // 승인 단추는 카드의 것 하나뿐이다(답 글의 "Approve"는 글자다)
    expect(screen.getAllByRole("button", { name: /Approve/ })).toHaveLength(1);
    await user.click(within(card).getByRole("button", { name: "Approve…" }));
    await user.click(await screen.findByRole("button", { name: "Approve and apply" }));
    await waitFor(() => expect(bodies).toEqual([{ preview_hash: "hash-1" }]));
    expect(await within(card).findByText("Applied")).toBeInTheDocument();
  });

  it("gives an admin reading someone else's conversation no Approve", async () => {
    const user = userEvent.setup();
    server.use(
      http.get(apiUrl("/ai/conversations"), () =>
        HttpResponse.json({ conversations: [meta({ owner: "ops" })] }),
      ),
      http.get(apiUrl(`/ai/conversations/${CONV}`), () =>
        HttpResponse.json({
          meta: meta({ owner: "ops" }),
          events: seq(withProposal("ops")),
          last_seq: 9,
          running: false,
        }),
      ),
    );
    open();
    await user.click(await screen.findByRole("button", { name: "Conversations" }));
    await user.click(await screen.findByRole("button", { name: /^why is web-1 slow\?/ }));
    const card = await screen.findByRole("article");
    expect(within(card).queryByRole("button", { name: "Approve…" })).toBeNull();
    expect(screen.queryByRole("button", { name: "See what was sent" })).toBeNull();
  });
});

describe("conversation list", () => {
  it("lists conversations with exact times and deletes one after a confirm", async () => {
    const user = userEvent.setup();
    let list = [meta(), meta({ id: "0198c0de-0000-7000-8000-000000000002", title: "second" })];
    const deleted: string[] = [];
    server.use(
      http.get(apiUrl("/ai/conversations"), () =>
        HttpResponse.json({ conversations: list, unreachable: ["svc02"] }),
      ),
      http.delete(apiUrl("/ai/conversations/:id"), ({ params }) => {
        deleted.push(String(params.id));
        list = list.filter((c) => c.id !== params.id);
        return new HttpResponse(null, { status: 204 });
      }),
    );
    open();
    await user.click(await screen.findByRole("button", { name: "Conversations" }));
    const rows = within(await screen.findByRole("list", { name: "Conversations" }));
    expect(rows.getAllByRole("listitem")).toHaveLength(2);
    // 정확한 시각(해까지 — 연-월-일 시:분:초), 시간대는 풍선에. 상대 시각("3분 전")은 쓰지 않는다
    const times = rows.getAllByText(/^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d$/);
    expect(times).toHaveLength(2);
    expect(times[0]).toHaveTextContent(formatStamp(new Date(list[0]!.updated)));
    // 공용 `Stamp`: 글은 `<time>` 안에 있고 긴 날짜는 그 `title`에
    const cell = times[0]!.closest("time")!;
    expect(cell).toHaveAttribute("title", expect.stringMatching(/20\d\d/));
    expect(cell).toHaveClass("tabular-nums");
    expect(rows.queryByText(/ago/)).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent(
      "Some nodes did not answer, so their conversations are missing: svc02",
    );
    await user.click(screen.getByRole("button", { name: "Delete conversation: second" }));
    const confirm = await screen.findByRole("alertdialog", { name: "Delete this conversation?" });
    expect(deleted).toEqual([]);
    await user.click(within(confirm).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(deleted).toEqual(["0198c0de-0000-7000-8000-000000000002"]));
    await waitFor(() => expect(rows.getAllByRole("listitem")).toHaveLength(1));
  });

  it("shows only the note for a conversation whose content an admin may not read", async () => {
    const user = userEvent.setup();
    server.use(
      http.get(apiUrl("/ai/conversations"), () =>
        HttpResponse.json({ conversations: [meta({ owner: "ops", title: "" })] }),
      ),
      http.get(apiUrl(`/ai/conversations/${CONV}`), () =>
        HttpResponse.json({
          meta: meta({ owner: "ops", title: "" }),
          events: [],
          last_seq: 0,
          running: false,
          meta_only: true,
        }),
      ),
    );
    open();
    await user.click(await screen.findByRole("button", { name: "Conversations" }));
    await user.click(await screen.findByRole("button", { name: /^\(untitled\)/ }));
    expect(
      await screen.findByText("The content of this conversation is not visible"),
    ).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "Question" })).toBeNull();
  });
});

it("is a labelled sheet of a size tier with no axe violations", async () => {
  server.use(
    http.get(apiUrl("/ai/conversations"), () => HttpResponse.json({ conversations: [meta()] })),
    http.get(apiUrl(`/ai/conversations/${CONV}`), () => view(TYPICAL)),
  );
  const user = userEvent.setup();
  open();
  const sheet = await screen.findByRole("dialog", { name: "AI assistant" });
  expect(sheet).toHaveAttribute("data-assistant");
  expect(sheet.className).toMatch(/sm:max-w-\[clamp\(/);
  expect(sheet).toHaveClass("w-full");
  await user.click(await screen.findByRole("button", { name: "Conversations" }));
  await user.click(await screen.findByRole("button", { name: /^why is web-1 slow\?/ }));
  await screen.findByText(/CPU was at 97%/);
  await expectNoAxeViolations(document.body, { disable: ["region"] });
});
