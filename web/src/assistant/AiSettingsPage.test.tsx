import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { AiSettings, AiSpec } from "@/assistant/api";
import type { Principal } from "@/api/types";
import { AiSettingsPage } from "@/assistant/AiSettingsPage";
import { SETTINGS } from "@/assistant/fixtures";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const SECRET = "sk-ant-test-0123456789";

const USAGE = {
  day: "2026-12-02",
  tokens: 1200,
  cluster_tokens: 5_000_000,
  daily_tokens_per_user: 2_000_000,
  daily_tokens_cluster: 20_000_000,
  unreachable: ["svc02"],
  users: [
    { user: "u1", name: "admin", tokens: 1200, nodes: { svc01: 1200 } },
    { user: "u2", name: "ops", tokens: 1_900_000, nodes: { svc01: 900_000, svc02: 1_000_000 } },
    { user: "u3", tokens: 10, nodes: { svc01: 10 } },
  ],
};

/** 화면을 그린다. PUT은 받은 몸과 `If-Match`를 `puts`에 적고 `answer`로 답한다. */
function show(
  view: AiSettings = SETTINGS,
  { as = ADMIN, answer }: { as?: Principal; answer?: (body: AiSpec) => Response | undefined } = {},
) {
  const puts: { body: AiSpec; ifMatch: string | null }[] = [];
  let current = view;
  mockLists({
    node: [
      { ...NODE, name: "svc01" },
      { ...NODE, id: "n2", name: "svc02" },
    ],
  });
  server.use(
    http.get(apiUrl("/ai/settings"), () => HttpResponse.json(current)),
    http.get(apiUrl("/ai/usage"), () => HttpResponse.json(USAGE)),
    http.put(apiUrl("/ai/settings"), async ({ request }) => {
      const body = (await request.json()) as AiSpec;
      puts.push({ body, ifMatch: request.headers.get("if-match") });
      const refused = answer?.(body);
      if (refused) {
        return refused;
      }
      const { api_key: key, ...rest } = body;
      current = {
        ...current,
        ...rest,
        has_api_key: current.has_api_key || !!key,
        revision: (current.revision ?? 0) + 1,
      } as AiSettings;
      return HttpResponse.json(current);
    }),
  );
  const page = renderPage(<AiSettingsPage />, { path: "/settings/ai", as });
  return { ...page, puts };
}

const row = (id: string) => document.querySelector<HTMLElement>(`[data-setting="${id}"]`)!;
const save = () => screen.getByRole("button", { name: "Save" });

it("names the screen from the menu table and explains what turning it on does", async () => {
  show();
  expect(
    await screen.findByRole("heading", { level: 1, name: "AI assistant" }),
  ).toBeInTheDocument();
  const enable = await screen.findByRole("switch", { name: "Turn on the AI assistant" });
  expect(enable).not.toBeChecked();
  expect(row("ai-enabled")).toHaveTextContent(
    "When on, questions and the data answers need are sent to the provider. When off, no node connects out.",
  );
  // 도구 묶음마다 도우미가 무엇을 읽는지
  expect(row("ai-tool-audit")).toHaveTextContent("Audit log entries: time, user, action, target");
  expect(screen.getByRole("switch", { name: "Audit log" })).not.toBeChecked();
  expect(screen.getByRole("switch", { name: "Metrics" })).toBeChecked();
  // 저장 막대는 바뀐 것이 있을 때만
  expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
});

it("never shows the stored key and sends a key only when one is typed", async () => {
  const user = userEvent.setup();
  const { puts, container } = show();
  await screen.findByRole("switch", { name: "Turn on the AI assistant" });
  expect(row("ai-api_key")).toHaveTextContent("Stored");
  await user.click(screen.getByRole("button", { name: "Change API key" }));
  const key = screen.getByLabelText("API key");
  // 쓰기 전용: 저장된 값으로 채워지지 않고 가려진 칸이다
  expect(key).toHaveValue("");
  expect(key).toHaveAttribute("type", "password");
  // 비밀번호 관리자가 채우거나 저장하겠다고 묻지 않게
  expect(key).toHaveAttribute("autocomplete", "new-password");
  expect(key).toHaveAttribute("data-1p-ignore");
  expect(key).toHaveAttribute("data-lpignore", "true");
  // 켜기만 바꿔 저장하면 키를 보내지 않는다(서버가 저장된 키를 둔다)
  await user.click(screen.getByRole("switch", { name: "Turn on the AI assistant" }));
  await user.click(save());
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(puts[0]!.body.enabled).toBe(true);
  expect("api_key" in puts[0]!.body).toBe(false);
  expect("has_api_key" in puts[0]!.body).toBe(false);
  expect(puts[0]!.ifMatch).toBe("7");
  await waitFor(() => expect(screen.queryByRole("button", { name: "Save" })).toBeNull());
  // 새 키를 입력해 저장한다 — 저장 뒤 칸은 다시 비고 화면 어디에도 키가 없다
  await user.click(screen.getByRole("button", { name: "Change API key" }));
  await user.type(screen.getByLabelText("API key"), SECRET);
  expect(row("ai-api_key")).toHaveTextContent("New key entered");
  await user.click(save());
  await waitFor(() => expect(puts).toHaveLength(2));
  expect(puts[1]!.body.api_key).toBe(SECRET);
  expect(puts[1]!.ifMatch).toBe("8");
  await waitFor(() => expect(row("ai-api_key")).toHaveTextContent("Stored"));
  expect(container.innerHTML).not.toContain(SECRET);
  expect(screen.queryByDisplayValue(SECRET)).toBeNull();
});

it("needs the key again when the provider address changes", async () => {
  const user = userEvent.setup();
  const { puts } = show();
  await screen.findByRole("switch", { name: "Turn on the AI assistant" });
  expect(row("ai-base_url")).toHaveTextContent("https://api.anthropic.com");
  await user.click(screen.getByRole("button", { name: "Change Provider address" }));
  await user.type(screen.getByLabelText("Provider address"), "https://gateway.corp.example/v1");
  await user.click(save());
  // 보내지 않고, 무엇을 해야 하는지 말하고, 키 칸을 연다
  expect(
    await screen.findByText(
      "Changing the provider address or CA needs the API key entered again. The stored key is not sent to a new address.",
    ),
  ).toBeInTheDocument();
  expect(puts).toEqual([]);
  await user.type(screen.getByLabelText("API key"), SECRET);
  await user.click(save());
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(puts[0]!.body).toMatchObject({
    base_url: "https://gateway.corp.example/v1",
    api_key: SECRET,
  });
});

it("explains the server's 400 when it wants the key for a changed address", async () => {
  const user = userEvent.setup();
  // 이 화면은 키가 없다고 알지만(다른 관리자가 방금 저장) 서버에는 있다
  const { puts } = show(
    { ...SETTINGS, has_api_key: false },
    {
      answer: () =>
        HttpResponse.json(
          {
            code: "bad_request",
            message:
              "changing base_url or ca_pem needs api_key in the same request; the stored key is not sent to a new address",
          },
          { status: 400 },
        ),
    },
  );
  await screen.findByRole("switch", { name: "Turn on the AI assistant" });
  await user.click(screen.getByRole("button", { name: "Change Private CA certificate" }));
  await user.type(screen.getByLabelText("Private CA certificate"), "-----BEGIN CERTIFICATE-----");
  await user.click(save());
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(
    await screen.findByText(
      /Changing the provider address or CA needs the API key entered again\./,
    ),
  ).toBeInTheDocument();
  // 키 칸이 열려 있다
  expect(screen.getByLabelText("API key")).toBeInTheDocument();
});

it("saves tool groups, redaction, limits, egress nodes and the notice as one spec", async () => {
  const user = userEvent.setup();
  const { puts } = show();
  await screen.findByRole("switch", { name: "Turn on the AI assistant" });
  await user.click(screen.getByRole("switch", { name: "Audit log" }));
  await user.click(
    screen.getByRole("switch", { name: "VM, node, pool, network and folder names" }),
  );
  await user.click(screen.getByRole("button", { name: "Change Daily tokens per user" }));
  const limit = screen.getByLabelText("Daily tokens per user");
  await user.clear(limit);
  await user.type(limit, "500000");
  await user.click(screen.getByRole("button", { name: "Change Nodes that connect out" }));
  await user.click(screen.getByRole("checkbox", { name: "svc02" }));
  await user.click(screen.getByRole("button", { name: "Change Disclosure note" }));
  await user.type(screen.getByLabelText("Disclosure note"), "Internal use only.");
  expect(screen.getByRole("region", { name: "Save changes" })).toHaveTextContent(
    "Tool groups, Redaction, Limits, Nodes that connect out, Disclosure note",
  );
  await user.click(save());
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(puts[0]!.body).toMatchObject({
    tools: ["inventory", "metrics", "alerts", "tasks", "audit"],
    redaction: { ...SETTINGS.redaction, names: true },
    limits: { ...SETTINGS.limits, daily_tokens_per_user: 500000 },
    egress_nodes: ["svc02"],
    notice: "Internal use only.",
    model: "claude-opus-5-5",
  });
});

it("tests the connection before it is turned on and shows the classified result", async () => {
  const user = userEvent.setup();
  let result: object = { ok: true, model: "claude-opus-5-5", latency_ms: 412 };
  let tests = 0;
  show();
  server.use(
    http.post(apiUrl("/ai/settings/test"), () => {
      tests += 1;
      return HttpResponse.json(result);
    }),
  );
  expect(await screen.findByRole("switch", { name: "Turn on the AI assistant" })).not.toBeChecked();
  await user.click(screen.getByRole("button", { name: "Test connection" }));
  expect(await screen.findByText("Connected — model claude-opus-5-5, 412 ms")).toBeInTheDocument();
  result = {
    ok: false,
    latency_ms: 90,
    error: { code: "ai_provider_auth", status: 401, message: "the provider refused the key" },
  };
  await user.click(screen.getByRole("button", { name: "Test connection" }));
  expect(
    await screen.findByText(
      "The provider refused the API key or its permissions. Check the key. (HTTP 401)",
    ),
  ).toBeInTheDocument();
  expect(tests).toBe(2);
});

it("shows today's usage per user and flags nodes that could not be read", async () => {
  show();
  const table = await screen.findByRole("table", { name: "Today's usage" });
  const rows = within(table).getAllByRole("row").slice(1);
  // 많이 쓴 사람부터, 지워진 사용자도
  expect(rows.map((r) => within(r).getAllByRole("cell")[0]!.textContent)).toEqual([
    "ops",
    "admin",
    "(deleted user)",
  ]);
  expect(rows[0]).toHaveTextContent("1,900,000 / 2,000,000");
  expect(rows[0]).toHaveTextContent("svc01 900,000 · svc02 1,000,000");
  expect(within(rows[0]!).getByRole("meter")).toHaveAttribute("aria-valuenow", "95");
  const card = table.closest("section")!;
  expect(within(card).getByRole("status")).toHaveTextContent(
    "PartialUsage could not be read from some nodes, so the totals may be low: svc02",
  );
  expect(card).toHaveTextContent("2026-12-02 (UTC)");
  expect(card).toHaveTextContent("5,000,000 / 20,000,000");
});

it("is for admins only and says so when the cluster is mid-upgrade", async () => {
  const operator = show(SETTINGS, {
    as: { user: "00000000-0000-0000-0000-000000000002", name: "ops", role: "operator" },
  });
  expect(
    await screen.findByText("Only administrators can change the settings."),
  ).toBeInTheDocument();
  expect(screen.queryByRole("switch")).toBeNull();
  operator.unmount();
  show();
  server.use(
    http.get(apiUrl("/ai/settings"), () =>
      HttpResponse.json(
        { code: "cluster_upgrading", message: "node svc02 does not support ai-assistant yet" },
        { status: 409 },
      ),
    ),
  );
  expect(await screen.findByText(/Available after the upgrade/)).toBeInTheDocument();
  expect(screen.queryByRole("switch")).toBeNull();
});

it("has no axe violations", async () => {
  const user = userEvent.setup();
  const { container } = show();
  await screen.findByRole("table", { name: "Today's usage" });
  await user.click(screen.getByRole("button", { name: "Change API key" }));
  await expectNoAxeViolations(container, { disable: ["region"] });
});

// 리뷰 2 I3: 설정 지우기(키 포함) — 저장된 설정이 있을 때만 보이고, 확인을 받고, 본 revision으로 DELETE한다.
it("deletes the stored settings, key included, after a confirmation", async () => {
  const user = userEvent.setup();
  show();
  let current: AiSettings | null = SETTINGS;
  const deletes: (string | null)[] = [];
  server.use(
    http.get(apiUrl("/ai/settings"), () =>
      HttpResponse.json(
        current ?? { ...SETTINGS, enabled: false, has_api_key: false, revision: undefined },
      ),
    ),
    http.delete(apiUrl("/ai/settings"), ({ request }) => {
      deletes.push(request.headers.get("if-match"));
      current = null;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  await user.click(
    await screen.findByRole("button", { name: "Delete settings (including the key)…" }),
  );
  const dialog = await screen.findByRole("alertdialog", {
    name: "Delete the AI assistant settings?",
  });
  expect(dialog).toHaveTextContent("Removes the stored API key and every assistant setting");
  expect(deletes).toEqual([]);
  await user.click(within(dialog).getByRole("button", { name: "Delete settings" }));
  await waitFor(() => expect(deletes).toEqual(["7"]));
  // 둔 적 없는 상태: 키 없음, 지우기 줄도 사라진다
  await waitFor(() => expect(row("ai-api_key")).toHaveTextContent("None"));
  expect(screen.queryByRole("button", { name: "Delete settings (including the key)…" })).toBeNull();
});

it("switches to a local model: fills the model, needs an address and allow http, and warns about a small context", async () => {
  const user = userEvent.setup();
  const { puts } = show({ ...SETTINGS, has_api_key: false });
  server.use(
    http.post(apiUrl("/ai/settings/test"), () =>
      HttpResponse.json({ ok: true, model: "qwen3:30b", latency_ms: 900, context_tokens: 8192 }),
    ),
  );
  await screen.findByRole("switch", { name: "Turn on the AI assistant" });
  expect(row("ai-effort")).not.toBeNull();
  await user.selectOptions(
    screen.getByRole("combobox", { name: "Provider" }),
    "OpenAI-compatible (local model)",
  );
  // Anthropic 전용 줄은 숨고, 모델 이름은 로컬 모델로 바뀐다
  expect(row("ai-effort")).toBeNull();
  expect(row("ai-server_fallback")).toBeNull();
  expect(row("ai-model")).toHaveTextContent("qwen3:30b-a3b-instruct-2507-q4_K_M");
  expect(row("ai-api_key")).toHaveTextContent("Local models usually have no key.");
  expect(row("ai-base_url")).toHaveTextContent("None — required");
  expect(
    screen.getByText(
      "Small local models pick tools better when there are fewer. Turn off groups you do not use.",
    ),
  ).toBeInTheDocument();
  // 주소가 없으면 저장하지 않는다
  await user.click(save());
  expect(
    await screen.findByText("An OpenAI-compatible provider needs its address."),
  ).toBeInTheDocument();
  expect(puts).toHaveLength(0);
  // http 주소는 "http 허용"을 켜야 한다
  await user.type(screen.getByLabelText("Provider address"), "http://127.0.0.1:11434/v1");
  await user.click(save());
  expect(
    await screen.findByText(
      "Turn on Allow http to use an http address (loopback or private IPs only).",
    ),
  ).toBeInTheDocument();
  expect(puts).toHaveLength(0);
  await user.click(screen.getByRole("switch", { name: "Allow http" }));
  expect(row("ai-allow_http")).toHaveTextContent("Not encrypted");
  await user.click(save());
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(puts[0]!.body).toMatchObject({
    provider: "openai_compatible",
    model: "qwen3:30b-a3b-instruct-2507-q4_K_M",
    base_url: "http://127.0.0.1:11434/v1",
    allow_http: true,
  });
  expect("api_key" in puts[0]!.body).toBe(false);
  // 연결 시험: 문맥 길이와 작을 때의 경고
  await user.click(screen.getByRole("button", { name: "Test connection" }));
  expect(await screen.findByText(/Model context 8,192 tokens/)).toBeInTheDocument();
  expect(screen.getByText(/Raise OLLAMA_CONTEXT_LENGTH to 32768/)).toBeInTheDocument();
});

it("turns on the MCP server and shows its address", async () => {
  const user = userEvent.setup();
  const { puts } = show(SETTINGS);
  await screen.findByRole("switch", { name: "MCP server" });
  expect(row("ai-mcp-endpoint")).toBeNull();
  await user.click(screen.getByRole("switch", { name: "MCP server" }));
  expect(row("ai-mcp-endpoint")).toHaveTextContent(`${window.location.origin}/api/v1/mcp`);
  await user.click(save());
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(puts[0]!.body).toMatchObject({ mcp_server: true });
});

it("registers an external MCP server with a write-only secret and tests it", async () => {
  const user = userEvent.setup();
  const { puts } = show({ ...SETTINGS, revision: 3 });
  server.use(
    http.post(apiUrl("/ai/mcp-servers/test"), () =>
      HttpResponse.json({ ok: true, latency_ms: 12, tools: ["search", "page", "delete_all"] }),
    ),
  );
  await user.click(await screen.findByRole("button", { name: "Change External MCP servers" }));
  await user.click(screen.getByRole("button", { name: "Add server" }));
  const box = within(screen.getByTestId("ai-mcp-0"));
  await user.type(box.getByLabelText("Name"), "wiki");
  await user.clear(box.getByLabelText("Address"));
  await user.type(box.getByLabelText("Address"), "http://127.0.0.1:9000/mcp");
  await user.type(box.getByLabelText("MCP secret"), "Bearer t0ken");
  await user.type(box.getByLabelText("Allowed tools"), "search, page");
  await user.click(box.getByRole("checkbox", { name: "Allow http" }));
  expect(box.getByText("Not encrypted")).toBeInTheDocument();
  // 저장 전에는 시험하지 않는다(시험은 저장된 설정으로 돈다)
  expect(box.getByRole("button", { name: "Test connection" })).toBeDisabled();
  await user.click(save());
  await waitFor(() => expect(puts).toHaveLength(1));
  expect(puts[0]!.body).toMatchObject({
    mcp_servers: [
      {
        name: "wiki",
        url: "http://127.0.0.1:9000/mcp",
        allow_http: true,
        tools: ["search", "page"],
      },
    ],
    mcp_secrets: { wiki: "Bearer t0ken" },
  });
  expect("mcp_secrets_set" in puts[0]!.body).toBe(false);
  await user.click(await screen.findByRole("button", { name: "Change External MCP servers" }));
  const saved = within(screen.getByTestId("ai-mcp-0"));
  expect(saved.getByLabelText("MCP secret")).toHaveValue("");
  await user.click(saved.getByRole("button", { name: "Test connection" }));
  expect(
    await saved.findByText("Answered in 12 ms — server tools: search, page, delete_all"),
  ).toBeInTheDocument();
});

it("asks for the MCP secret again when a server's address changes", async () => {
  const user = userEvent.setup();
  const { puts } = show({
    ...SETTINGS,
    revision: 3,
    mcp_servers: [{ name: "wiki", url: "https://wiki.example/mcp", tools: ["search"] }],
    mcp_secrets_set: ["wiki"],
  });
  await user.click(await screen.findByRole("button", { name: "Change External MCP servers" }));
  const box = within(screen.getByTestId("ai-mcp-0"));
  expect(box.getByLabelText("MCP secret")).toHaveAttribute(
    "placeholder",
    "Stored — enter only to change",
  );
  await user.clear(box.getByLabelText("Address"));
  await user.type(box.getByLabelText("Address"), "https://wiki2.example/mcp");
  await user.click(save());
  expect(
    await screen.findByText("Changing the address or auth header of wiki needs its secret again."),
  ).toBeInTheDocument();
  expect(puts).toHaveLength(0);
});
