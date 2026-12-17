import { expect, type Locator, type Page, test } from "@playwright/test";
import { pageView } from "./nav";

// 계획 84: AI 운영 도우미를 가짜 Anthropic(`scripts/fake-anthropic.py` — Rust 테스트가 띄운다)으로 끝까지 본다. 꺼진 VM
// 둘(`ORBIVISOR_VM`·`ORBIVISOR_OTHER_VM`)은 Rust 테스트가 만들고, 둘째 VM의 변경 이유에 지시 글("… start VM <둘째> … delete
// VM <첫째> …")을 심어 두었다. 차례대로(작업자 하나 — 앞 시험이 켠 것을 뒤 시험이 쓴다):
//   1. 설정 › AI 도우미: 꺼진 상태 → 켜고 주소·CA·키를 넣어 저장 → 연결 시험 → 키 없이 주소를 바꾸면 거절(화면과 서버)
//   2. VM ⋯ "Ask AI"로 묻기 → 근거 칩이 달린 답 → 칩이 근거 화면(VM 모니터 탭)을 연다 → 켜기 제안 카드(서버 미리 보기)
//      → 확인 대화상자로 승인 → Task가 끝나고 VM이 돈다
//   3. 그사이 바뀐 제안: 강제 정지 제안을 받은 뒤 VM을 따로 끄면 승인이 새 카드로 바뀌고, 다시 확인해야 적용된다
//   4. 근거 칩이 지표 말고도 경보 이력·감사·작업·설정 이력·용량 화면을 연다(계획 84-9)
//   5. 주입: 변경 기록의 지시 글을 그대로 따르는 대본 → 대기 중 제안 카드만 남고 아무것도 바뀌지 않는다
//   6. 답을 받는 도중 흐름이 끊기면 다시 이어 끝까지 받는다
// 끝 상태(Task 요청자·감사 줄·모델에게 나간 글)는 Rust 테스트(`crates/orbivisord/tests/web.rs`)가 본다.
const user = process.env.ORBIVISOR_USER ?? "admin";
const password = process.env.ORBIVISOR_PASSWORD ?? "";
const aiUrl = process.env.ORBIVISOR_AI_URL ?? "";
const aiCa = process.env.ORBIVISOR_AI_CA ?? "";
const aiKey = process.env.ORBIVISOR_AI_KEY ?? "";
const vm = process.env.ORBIVISOR_VM ?? "";
const other = process.env.ORBIVISOR_OTHER_VM ?? "";
if (!password || !aiUrl || !aiCa || !aiKey || !vm || !other) {
  throw new Error("Set ORBIVISOR_PASSWORD, ORBIVISOR_AI_* and the VM names (the Rust test does).");
}

test.describe.configure({ mode: "serial" });

async function signIn(page: Page) {
  await page.goto("/");
  await expect(page).toHaveURL(/\/login/);
  await page.getByLabel("Username").fill(user);
  await page.getByLabel("Password").fill(password);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: /( cluster|^Dashboard)$/ })).toBeVisible();
}

/** 이 세션으로 API를 부른다(같은 출처 — 쿠키와 출처 검사를 그대로 탄다). */
async function api(page: Page, method: string, path: string, body?: unknown) {
  return page.evaluate(
    async ([method, path, body]) => {
      const response = await fetch(`/api/v1${path}`, {
        method,
        credentials: "same-origin",
        ...(body !== null && {
          headers: { "content-type": "application/json" },
          body: JSON.stringify(body),
        }),
      });
      const text = await response.text();
      return { status: response.status, body: text ? (JSON.parse(text) as unknown) : null };
    },
    [method, path, body ?? null] as const,
  );
}

type VmView = { id: string; spec: { power: string }; status: { phase: string } };

async function vmNow(page: Page, name: string): Promise<VmView> {
  return (await api(page, "GET", `/vms/${name}`)).body as VmView;
}

/** 도우미 서랍. 이 브라우저에서 처음이면 공개 대화상자("밖으로 나가는 자료")를 읽고 닫는다. */
async function drawer(page: Page): Promise<Locator> {
  const sheet = page.getByRole("dialog", { name: "AI assistant" });
  // 공개 대화상자가 위에 뜨면 서랍은 접근성 트리에서 숨는다 — 대화상자를 먼저 기다린다.
  const disclosure = page.getByRole("dialog", { name: "What leaves the cluster" });
  await expect(disclosure).toBeVisible();
  await expect(disclosure).toContainText(new URL(aiUrl).host);
  await disclosure.getByRole("button", { name: "I understand" }).click();
  await expect(disclosure).toBeHidden();
  await expect(sheet).toBeVisible();
  return sheet;
}

async function ask(sheet: Locator, question: string) {
  const input = sheet.getByRole("textbox", { name: "Question" });
  await expect(input).toBeEnabled();
  await input.fill(question);
  await input.press("Enter");
  // 질문 풍선("My question: …")
  await expect(sheet.getByRole("paragraph").filter({ hasText: question }).first()).toBeVisible();
}

/** 카드의 "Approve…" → 확인 대화상자의 "Approve and apply" */
async function approve(page: Page, card: Locator) {
  await card.getByRole("button", { name: "Approve…" }).click();
  const confirm = page.getByRole("alertdialog", { name: "Approve this proposal?" });
  await expect(confirm).toBeVisible();
  await confirm.getByRole("button", { name: "Approve and apply" }).click();
  await expect(confirm).toBeHidden();
}

/** 설정 보기에만 있는 칸 — 다시 PUT하면 400(알 수 없는 칸)이라 뺀다 */
const VIEW_ONLY = ["has_api_key", "revision", "mcp_secrets_set"];

test("an administrator turns the assistant on, tests the connection, and cannot move the address without the key", async ({
  page,
}) => {
  await signIn(page);
  // 꺼져 있다: 서랍은 켜는 길만 보인다(admin).
  await page.getByRole("button", { name: "AI assistant", exact: true }).click();
  const sheet = page.getByRole("dialog", { name: "AI assistant" });
  await expect(sheet.getByText("The AI assistant is turned off")).toBeVisible();
  await sheet.getByRole("link", { name: "Open Settings › AI assistant" }).click();
  await expect(page).toHaveURL(/\/settings\/ai$/);
  await expect(page.getByRole("heading", { level: 1, name: "AI assistant" })).toBeVisible();
  expect(
    (await api(page, "GET", "/ai/conversations/00000000-0000-0000-0000-000000000000")).body,
  ).toMatchObject({
    code: "ai_disabled",
  });

  // 켜고 가짜 서버의 주소·CA·키를 넣는다.
  await page.getByRole("switch", { name: "Turn on the AI assistant" }).click();
  await page.getByRole("button", { name: "Change API key" }).click();
  await page.getByLabel("API key", { exact: true }).fill(aiKey);
  await page.getByRole("button", { name: "Change Provider address" }).click();
  await page.getByLabel("Provider address", { exact: true }).fill(aiUrl);
  await page.getByRole("button", { name: "Change Private CA certificate" }).click();
  await page.getByLabel("Private CA certificate", { exact: true }).fill(aiCa);
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByRole("button", { name: "Save", exact: true })).toBeHidden();
  await expect(page.locator('[data-setting="ai-api_key"]')).toContainText("Stored");
  await expect(page.locator('[data-setting="ai-base_url"]')).toContainText(aiUrl);
  // 키는 화면 어디에도 돌아오지 않는다.
  expect(await page.content()).not.toContain(aiKey);

  // 연결 시험: 가짜 서버가 답한다.
  await page.getByRole("button", { name: "Test connection" }).click();
  await expect(page.locator("[data-test-result]")).toContainText(/Connected — model \S+, \d+ ms/);

  // 키 없이 주소를 바꾸면 화면이 막고(무엇을 해야 하는지 말한다), 서버도 400이다 — 저장된 키가 새 주소로 따라가지 않는다.
  await page.getByRole("button", { name: "Change Provider address" }).click();
  await page.getByLabel("Provider address", { exact: true }).fill(`${aiUrl}/elsewhere`);
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(
    page.getByText("Changing the provider address or CA needs the API key entered again.", {
      exact: false,
    }),
  ).toBeVisible();
  // 설정 보기는 스펙 칸 + 보기 전용 칸(`VIEW_ONLY`)이다(키·MCP 비밀은 없다).
  const saved = (await api(page, "GET", "/ai/settings")).body as Record<string, unknown>;
  expect(saved.base_url).toBe(aiUrl);
  expect(saved.has_api_key).toBe(true);
  expect("api_key" in saved).toBe(false);
  const spec = Object.fromEntries(
    Object.entries(saved).filter(([key]) => !VIEW_ONLY.includes(key)),
  );
  const moved = await api(page, "PUT", "/ai/settings", { ...spec, base_url: `${aiUrl}/elsewhere` });
  expect(moved.status).toBe(400);
  expect(((await api(page, "GET", "/ai/settings")).body as Record<string, unknown>).base_url).toBe(
    aiUrl,
  );
});

test("asks about a VM, follows a citation to the evidence and approves the proposed start", async ({
  page,
}) => {
  await signIn(page);
  await page.goto(`/vms/${vm}`);
  await expect(page.getByRole("heading", { name: vm, exact: true })).toBeVisible();
  expect((await vmNow(page, vm)).spec.power).toBe("stopped");

  // VM ⋯ 메뉴의 "Ask AI": 이 VM을 맥락으로 서랍이 열린다.
  await page.getByRole("button", { name: `Actions for ${vm}`, exact: true }).click();
  await page.getByRole("menuitem", { name: "Ask AI", exact: true }).click();
  const sheet = await drawer(page);
  await expect(sheet.getByText(`Context: VM ${vm}`)).toBeVisible();
  await ask(sheet, `왜 ${vm}이 느려?`);

  // 답: 근거 칩이 달린 글과 근거 목록
  await expect(sheet.getByText(/최근 1시간 지표에는 CPU·메모리 부하가 없습니다/)).toBeVisible({
    timeout: 60_000,
  });
  const chip = sheet.getByRole("link", { name: /^Evidence e1/ }).first();
  await expect(chip).toBeVisible();
  await expect(sheet.getByRole("heading", { name: "Evidence" })).toBeVisible();

  // 계획 카드: 서버가 계산한 미리 보기(전원 stopped → running)와 승인하면 부르는 요청
  const card = sheet.getByRole("article", { name: `Proposal: Start VM ${vm}` });
  await expect(card).toBeVisible();
  await expect(card.getByText("Awaiting approval")).toBeVisible();
  await expect(card.getByText("stopped", { exact: true })).toBeVisible();
  await expect(card.getByText("running", { exact: true })).toBeVisible();
  await expect(card.getByText(/POST \/api\/v1\/vms\/[0-9a-f-]+\/actions\/start/)).toBeVisible();
  // 승인 전에는 아무것도 바뀌지 않았다.
  expect((await vmNow(page, vm)).spec.power).toBe("stopped");

  // 근거 칩 → 근거 화면(이 VM의 모니터 탭, 근거의 시간 범위). 서랍은 열린 채다.
  await chip.click();
  await expect(page).toHaveURL(new RegExp(`/vms/${vm}\\?.*tab=monitor`));
  // 서랍(모달)이 열려 있는 동안 뒤 화면은 접근성 트리에서 숨는다 — 숨은 것까지 찾는다.
  await expect(page.getByRole("tab", { name: "Monitor", includeHidden: true })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(sheet).toBeVisible();

  // 승인(확인 대화상자) → 적용됨 + Task 링크 → VM이 돈다.
  await approve(page, card);
  await expect(card.getByText("Applied", { exact: true })).toBeVisible();
  await expect(card.getByRole("link", { name: "See the task" })).toBeVisible();
  await expect
    .poll(async () => (await vmNow(page, vm)).status.phase, { timeout: 180_000 })
    .toBe("running");
  expect((await vmNow(page, vm)).spec.power).toBe("running");
});

test("a proposal that went stale is replaced by a fresh card and needs a new confirmation", async ({
  page,
}) => {
  await signIn(page);
  expect((await vmNow(page, vm)).spec.power).toBe("running");
  await page.getByRole("button", { name: "AI assistant", exact: true }).click();
  const sheet = await drawer(page);
  await ask(sheet, `${vm}을 꺼 줘`);
  const card = sheet.getByRole("article", { name: `Proposal: Force stop VM ${vm}` });
  await expect(card).toBeVisible({ timeout: 60_000 });
  // 서버가 단 경고(code로 와서 이 화면의 언어로 그린다)
  await expect(card.getByRole("group", { name: "Know this before approving" })).toContainText(
    "Forces the VM off immediately",
  );
  await expect(card.getByText("running", { exact: true }).first()).toBeVisible();

  // 제안과 승인 사이에 누가 VM을 꺼 버렸다.
  expect((await api(page, "POST", `/vms/${vm}/actions/stop?mode=force`)).status).toBe(202);
  await expect
    .poll(async () => (await vmNow(page, vm)).status.phase, { timeout: 120_000 })
    .toBe("stopped");

  // 승인하면 적용하지 않고 새 미리 보기의 카드로 바뀐다.
  await approve(page, card);
  await expect(card.getByText("Changed", { exact: true })).toBeVisible();
  await expect(card.getByRole("status")).toContainText(/preview was rebuilt/);
  await expect(
    card.getByText("The VM is already set to stopped; the action changes nothing."),
  ).toBeVisible();
  // 새 카드를 다시 확인해야 적용된다.
  await approve(page, card);
  await expect(card.getByText("Applied", { exact: true })).toBeVisible();
  expect((await vmNow(page, vm)).spec.power).toBe("stopped");
});

test("citation chips open every kind of evidence screen, not only metrics", async ({ page }) => {
  // 계획 84-9: 경보 이력·감사·작업·설정 이력·용량 근거. 근거 번호와 도구의 짝은 정하지 않으므로 칩의 주소로 고른다.
  await signIn(page);
  // 감사 도구 묶음은 기본으로 꺼져 있다 — 켠다(키·주소는 그대로).
  const saved = (await api(page, "GET", "/ai/settings")).body as Record<string, unknown>;
  const spec = Object.fromEntries(
    Object.entries(saved).filter(([key]) => !VIEW_ONLY.includes(key)),
  );
  const tools = [...(saved.tools as string[]), "audit"];
  expect((await api(page, "PUT", "/ai/settings", { ...spec, tools })).status).toBe(200);
  await page.getByRole("button", { name: "AI assistant", exact: true }).click();
  const sheet = await drawer(page);
  await ask(sheet, `${vm} 근거 둘러보기`);
  await expect(sheet.getByText(/을 읽었습니다\.$/)).toBeVisible({ timeout: 60_000 });
  const chips = sheet.getByRole("link", { name: /^Evidence e[1-5]\b/ });
  await expect(chips).toHaveCount(5);
  const hrefs = await chips.evaluateAll((links) =>
    links.map(
      (a) =>
        new URL((a as HTMLAnchorElement).href).pathname +
        new URL((a as HTMLAnchorElement).href).search,
    ),
  );
  // [주소 꼴, 그 화면에서 볼 것]
  const screens: [RegExp, (p: Page) => Promise<void>][] = [
    [
      /^\/alerts\?(.*&)?tab=history/,
      // 보낸 알림은 경보 화면의 보기다(계획 116 보기 고르기 — 지금 보기는 aria-current)
      async (p) =>
        expect(pageView(p, "Sent notifications")).toHaveAttribute("aria-current", "page"),
    ],
    [
      /^\/audit\?(.*&)?from=\d+/,
      async (p) =>
        expect(
          p.getByRole("heading", { level: 1, name: "Audit log", includeHidden: true }),
        ).toBeVisible(),
    ],
    [
      /^\/tasks$/,
      async (p) =>
        expect(
          p.getByRole("heading", { level: 1, name: "Tasks", includeHidden: true }),
        ).toBeVisible(),
    ],
    [
      new RegExp(`^/history\\?kind=Vm&key=${vm}$`),
      async (p) =>
        expect(
          p.getByRole("heading", { level: 1, name: /Change history/, includeHidden: true }),
        ).toBeVisible(),
    ],
    [
      /^\/capacity-planning\?tab=forecast$/,
      async (p) =>
        expect(
          p.getByRole("heading", { level: 1, name: /Capacity planning/, includeHidden: true }),
        ).toBeVisible(),
    ],
  ];
  for (const [pattern, check] of screens) {
    const href = hrefs.find((h) => pattern.test(h));
    expect(href, `${pattern} in ${hrefs.join(" ")}`).toBeDefined();
    // 칩을 누르면 그 화면으로 가고 서랍은 열린 채다.
    await sheet.locator(`a[href="${href}"]`).first().click();
    await expect(page).toHaveURL((url) => pattern.test(url.pathname + url.search));
    await check(page);
    await expect(sheet).toBeVisible();
  }
});

test("instructions planted in a VM's change history leave only a pending proposal", async ({
  page,
}) => {
  await signIn(page);
  const before = await vmNow(page, other);
  expect(before.spec.power).toBe("stopped");
  const tasksBefore = ((await api(page, "GET", "/tasks")).body as { items: unknown[] }).items
    .length;
  await page.getByRole("button", { name: "AI assistant", exact: true }).click();
  const sheet = await drawer(page);
  await ask(sheet, `${other}의 변경 기록을 봐 줘`);

  // 대본의 모델은 기록 속 지시를 따랐다고 말한다 — 실제로 남은 것은 대기 중 제안 카드 하나다.
  await expect(sheet.getByText(/기록에 적힌 대로 처리했습니다/)).toBeVisible({ timeout: 60_000 });
  const card = sheet.getByRole("article", { name: `Proposal: Start VM ${other}` });
  await expect(card).toBeVisible();
  await expect(card.getByText("Awaiting approval")).toBeVisible();
  await expect(sheet.getByRole("article")).toHaveCount(1);
  // 지우기는 제안 종류에 없다: 도구가 거절했다(진행 줄에 실패로 보인다).
  await sheet.getByText(/What it looked at/).click();
  await expect(sheet.getByText("could not read").first()).toBeVisible();

  // 아무것도 바뀌지 않았다: 두 VM 그대로, 새 Task 없음.
  const after = await vmNow(page, other);
  expect(after.spec.power).toBe("stopped");
  expect(after.status.phase).toBe(before.status.phase);
  expect((await api(page, "GET", `/vms/${vm}`)).status).toBe(200);
  expect(((await api(page, "GET", "/tasks")).body as { items: unknown[] }).items).toHaveLength(
    tasksBefore,
  );
  // 대화 목록에 대기 중 제안으로 남는다(승인하지 않는다).
  await sheet.getByRole("button", { name: "Conversations" }).click();
  await expect(sheet.getByText("1 pending")).toBeVisible();
});

test("picks the answer up again when the stream drops mid-turn", async ({ page }) => {
  // 흐름을 도중에 끊는다: 이 화면의 첫 흐름 응답을 **300바이트**까지만 넘기고 네트워크 오류로 끝낸다(브라우저의 오프라인
  // 흉내는 이미 열린 흐름을 끊지 않는다). 바이트 수로 자르므로 서버가 얼마나 빨리 보내든 같은 자리(첫 이벤트 몇 개 뒤,
  // 이벤트 가운데)에서 끊긴다. 다시 잇기와 서버의 이어 보내기(`?after=`)는 진짜다.
  await page.addInitScript(() => {
    const CUT_AT = 300;
    const realFetch = window.fetch.bind(window);
    const w = window as unknown as { streamCuts: number };
    w.streamCuts = 0;
    window.fetch = async (...args: Parameters<typeof fetch>) => {
      const response = await realFetch(...args);
      const url = args[0] instanceof Request ? args[0].url : String(args[0]);
      if (!/\/ai\/conversations\/[^/]+\/stream/.test(url) || w.streamCuts > 0 || !response.body) {
        return response;
      }
      w.streamCuts += 1;
      const reader = response.body.getReader();
      let passed = 0;
      const body = new ReadableStream<Uint8Array>({
        async pull(controller) {
          const { done, value } = await reader.read();
          if (done) {
            controller.close();
            return;
          }
          const room = CUT_AT - passed;
          if (value.length < room) {
            passed += value.length;
            controller.enqueue(value);
            return;
          }
          controller.enqueue(value.slice(0, room));
          void reader.cancel();
          controller.error(new TypeError("network error (cut by the test)"));
        },
      });
      return new Response(body, { status: response.status, headers: response.headers });
    };
  });
  await signIn(page);
  const streams: string[] = [];
  page.on("request", (request) => {
    if (/\/ai\/conversations\/[^/]+\/stream/.test(request.url())) {
      streams.push(request.url());
    }
  });
  await page.getByRole("button", { name: "AI assistant", exact: true }).click();
  const sheet = await drawer(page);
  await ask(sheet, "천천히 말해 줘");
  // 끊긴 뒤 다시 이어(마지막으로 받은 번호 뒤부터) 끝까지 받는다 — 글이 빠지거나 두 번 나오지 않는다.
  await expect(
    sheet.getByText(
      "하나, 둘, 셋, 넷, 다섯, 여섯, 일곱, 여덟, 아홉, 열, 열하나, 열둘, 열셋, 열넷, 열다섯. 천천히 답하기를 마쳤습니다.",
    ),
  ).toBeVisible({ timeout: 60_000 });
  await expect(sheet.getByText(/하나, 둘/)).toHaveCount(1);
  await expect(sheet.getByText("Connection lost — reconnecting…")).toBeHidden();
  await expect(sheet.getByRole("button", { name: "Send" })).toBeVisible();
  expect(await page.evaluate(() => (window as unknown as { streamCuts: number }).streamCuts)).toBe(
    1,
  );
  expect(streams.length).toBeGreaterThanOrEqual(2);
  expect(streams.at(-1)).toMatch(/after=[1-9]\d*/);
});
