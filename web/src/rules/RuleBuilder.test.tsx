import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { AlertRule } from "@/alerts/alerts";
import { AlertsPage } from "@/alerts/AlertsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { create, fillIn, openPanel } from "@/test/composer";
import { NODE } from "@/test/fixtures";
import { mockLists, findEnabledButton, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

// 계획 82-3: 경보 규칙의 조건 빌더(그리고·또는·아님 묶음, 끌어 옮기기·위아래, 식 보기, 지금 평가). 만들기 개편 CX-7부터 규칙은
// 작성기 서랍이고 빌더는 "조건" 패널의 고르기 창 안에 그대로 든다.

const READY = { ...NODE, status: { ...NODE.status, features: ["rule-builder"] } };

const TREE_RULE: AlertRule = {
  id: "r2",
  name: "node-overload",
  revision: 3,
  labels: {},
  spec: {
    enabled: true,
    condition: {
      kind: "all",
      of: [
        { kind: "node_metric", metric: "cpu", op: "gt", value: 90, for_secs: 300 },
        {
          kind: "any",
          of: [
            { kind: "node_metric", metric: "mem_percent", op: "gt", value: 95 },
            { kind: "bond_degraded" },
          ],
        },
      ],
    },
    for_secs: 0,
    severity: "warning",
    targets: [],
    repeat_secs: 14_400,
    send_resolved: true,
  },
  status: {
    evaluator: "node",
    expression: "node.cpu > 90 for 5m and (node.mem_percent > 95 or bond_degraded)",
  },
};

const EMPTY_PREVIEW = {
  evaluator: "node",
  notes: [],
  truncated: false,
  unreachable: [],
  unsupported: [],
  subjects: [],
};

function setup(items: AlertRule[] = [], nodes = [READY]) {
  mockLists({ node: nodes });
  const sent: { method: string; body: unknown }[] = [];
  server.use(
    http.get(apiUrl("/alert-rules"), () => HttpResponse.json({ revision: 1, items })),
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.post(apiUrl("/alert-rules"), async ({ request }) => {
      sent.push({ method: "POST", body: await request.json() });
      return HttpResponse.json(TREE_RULE, { status: 201 });
    }),
    http.put(apiUrl("/alert-rules/:key"), async ({ request }) => {
      sent.push({ method: "PUT", body: await request.json() });
      return HttpResponse.json(TREE_RULE);
    }),
  );
  return sent;
}

/** 규칙 작성기를 열고 이름을 넣은 뒤 조건 창을 연다(창을 돌려준다) */
async function openCreate(user: ReturnType<typeof userEvent.setup>) {
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await findEnabledButton("Create rule"));
  await screen.findByRole("dialog", { name: "Create alert rule" });
  const name = await openPanel(user, "Name");
  await fillIn(user, "Name", "busy-node", name);
  await user.click(within(name).getByRole("button", { name: "Apply" }));
  return openPanel(user, "Condition");
}

it("builds an and/or tree from one condition, moves blocks and saves it", async () => {
  const sent = setup();
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  const add = within(dialog).getByRole("button", { name: "And condition" });
  await waitFor(() => expect(add).toBeEnabled());
  expect(within(dialog).getByText("Combine several conditions with and/or.")).toBeInTheDocument();
  await user.click(add);
  // 처음 조건(CPU > 90)과 새 조건(메모리)이 "그리고" 묶음에 든다.
  const root = await within(dialog).findByRole("region", { name: "And group" });
  expect(within(root).getByRole("group", { name: "Condition 1: Node metric" })).toBeInTheDocument();
  expect(within(root).getByRole("group", { name: "Condition 2: Node metric" })).toBeInTheDocument();
  expect(within(dialog).getByText("Node evaluates")).toBeInTheDocument();
  expect(within(dialog).getByText("2/16 conditions · 2/4 levels")).toBeInTheDocument();
  // 묶음 방식을 "또는"으로
  await user.click(
    within(root).getByRole("button", {
      name: "and — change the link before Condition 2: Node metric",
    }),
  );
  await user.click(await screen.findByRole("menuitem", { name: /^Change all to “or”/ }));
  expect(within(dialog).getByRole("region", { name: "Or group" })).toHaveTextContent("or");
  // 둘째 조건에 지속 시간, 첫 조건은 아래로
  const second = within(dialog).getByRole("group", { name: "Condition 2: Node metric" });
  await user.selectOptions(
    within(second).getByLabelText("Condition 2: Node metric Duration"),
    "300",
  );
  const first = within(dialog).getByRole("group", { name: "Condition 1: Node metric" });
  await user.click(
    within(first).getByRole("button", { name: "More for Condition 1: Node metric" }),
  );
  await user.click(await screen.findByRole("menuitem", { name: "Move down" }));
  // 둘째 조건에 "그리고"로 잇는다 — 그 둘만 묶이고 위에 식이 보인다
  await user.click(
    within(dialog).getByRole("button", {
      name: "Add an and condition to Condition 2: Node metric",
    }),
  );
  expect(within(dialog).getByRole("region", { name: "And group (2–3)" })).toBeInTheDocument();
  expect(within(dialog).getByText(/^Combination$/).parentElement).toHaveTextContent(
    "Combination1 or (2 and 3)",
  );
  // 새 조건의 첫 칸에 초점
  expect(within(dialog).getByLabelText("Condition 3: Node metric Condition type")).toHaveFocus();
  await expectNoAxeViolations(dialog, { disable: ["region"] });
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.body).toMatchObject({
    name: "busy-node",
    spec: {
      condition: {
        kind: "any",
        of: [
          { kind: "node_metric", metric: "mem_percent", op: "gt", value: 90, for_secs: 300 },
          {
            kind: "all",
            of: [
              { kind: "node_metric", metric: "cpu", op: "gt", value: 90 },
              { kind: "node_metric", metric: "mem_percent" },
            ],
          },
        ],
      },
      for_secs: 300,
    },
  });
}, 15_000);

it("mixes and/or by picking the result of a changed link", async () => {
  const sent = setup();
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  const add = within(dialog).getByRole("button", { name: "And condition" });
  await waitFor(() => expect(add).toBeEnabled());
  await user.click(add);
  await user.click(
    await within(dialog).findByRole("button", { name: "Add a condition to the And group" }),
  );
  await user.click(
    within(dialog).getByRole("button", {
      name: "and — change the link before Condition 3: Node metric",
    }),
  );
  // 셋이면 무엇을 먼저 묶을지에 따라 셋 — 결과 식을 보고 고른다
  expect((await screen.findAllByRole("menuitem")).map((m) => m.textContent)).toEqual([
    "Group only these two with “or”1 and (2 or 3)",
    "Split here with “or”(1 and 2) or 3",
    "Change all to “or”1 or 2 or 3",
  ]);
  await user.click(screen.getByRole("menuitem", { name: /^Split here/ }));
  expect(within(dialog).getByText(/^Combination$/).parentElement).toHaveTextContent(
    "Combination(1 and 2) or 3",
  );
  // 전체에 "그리고"로 잇기 — 지금까지가 한 묶음
  await user.click(
    within(dialog).getByRole("button", { name: "Add an and condition to everything" }),
  );
  expect(within(dialog).getByText(/^Combination$/).parentElement).toHaveTextContent(
    "Combination((1 and 2) or 3) and 4",
  );
  // 4단계가 찼다 — 까닭이 보인다
  expect(within(dialog).getByText("Groups can be nested up to 4 levels.")).toBeInTheDocument();
  await expectNoAxeViolations(dialog, { disable: ["region"] });
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.body).toMatchObject({
    spec: { condition: { kind: "all", of: [{ kind: "any", of: [{ kind: "all" }, {}] }, {}] } },
  });
}, 15_000);

it("moves a block into another group with the keyboard", async () => {
  setup();
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  const add = within(dialog).getByRole("button", { name: "And condition" });
  await waitFor(() => expect(add).toBeEnabled());
  await user.click(add);
  await user.click(
    await within(dialog).findByRole("button", {
      name: "Add an or condition to Condition 2: Node metric",
    }),
  );
  const inner = within(dialog).getByRole("region", { name: "Or group (2–3)" });
  expect(within(inner).getAllByRole("group", { name: /^Condition/ })).toHaveLength(2);
  // 첫 조건을 Space로 들고 Tab으로 놓을 자리를 골라 Enter
  const handle = within(dialog).getByRole("button", { name: "Move Condition 1: Node metric" });
  handle.focus();
  fireEvent.keyDown(handle, { key: " " });
  const slots = () => [...dialog.querySelectorAll<HTMLElement>('[data-drop="ok"]')];
  expect(slots().length).toBeGreaterThan(1);
  const target = slots().find((s) => /Or group, place 1/.test(s.getAttribute("aria-label") ?? ""));
  expect(target).toBeUndefined(); // 칸 이름은 알림 줄에만 쓴다
  // Tab을 눌러 "또는 묶음의 1번째 자리"까지 간다.
  for (let i = 0; i < 6; i++) {
    fireEvent.keyDown(document.activeElement!, { key: "Tab" });
    if (inner.contains(document.activeElement)) {
      break;
    }
  }
  expect(inner).toContainElement(document.activeElement as HTMLElement);
  fireEvent.keyDown(document.activeElement!, { key: "Enter" });
  await waitFor(() =>
    expect(
      within(within(dialog).getByRole("region", { name: "Or group" })).getAllByRole("group", {
        name: /^Condition/,
      }),
    ).toHaveLength(3),
  );
  // 서랍과 조건 창은 열린 채
  expect(screen.getByRole("dialog", { name: "Create alert rule" })).toBeInTheDocument();
  expect(dialog).toBeInTheDocument();
});

it("waits after a 429, evaluates now and shows each block's result", async () => {
  setup();
  let asked = 0;
  // 간단 모드의 rail도 "지금 평가"를 묻는다 — 빌더의 단추를 누른 뒤의 물음만 센다
  let armed = false;
  server.use(
    http.post(apiUrl("/alert-rules/-preview"), () => {
      if (!armed) {
        return HttpResponse.json(EMPTY_PREVIEW);
      }
      asked += 1;
      if (asked === 1) {
        return HttpResponse.json(
          { code: "preview_rate_limited", message: "one preview every 5 seconds" },
          { status: 429, headers: { "Retry-After": "1" } },
        );
      }
      return HttpResponse.json({
        evaluator: "node",
        notes: [
          { code: "durations_not_checked", message: "durations (for ...) are not checked" },
          { code: "something_new", message: "a note this screen does not know" },
        ],
        truncated: false,
        unreachable: ["node-c"],
        unsupported: [],
        subjects: [
          {
            subject: { kind: "node", id: "n1", name: "node-a" },
            truth: "true",
            matched: [{ path: "condition.of[0]", text: "cpu 93.4 > 90", value: 93.4 }],
            tree: {
              truth: "true",
              of: [
                { truth: "true", value: 93.4, threshold: 90 },
                { truth: "false", value: 41, threshold: 90 },
              ],
            },
          },
          {
            subject: { kind: "node", id: "n2", name: "node-b" },
            truth: "false",
            tree: { truth: "false", of: [{ truth: "false" }, { truth: "false" }] },
          },
        ],
      });
    }),
  );
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  const add = within(dialog).getByRole("button", { name: "And condition" });
  await waitFor(() => expect(add).toBeEnabled());
  await user.click(add);
  const preview = await within(dialog).findByRole("region", { name: "Evaluate now" });
  armed = true;
  await user.click(within(preview).getByRole("button", { name: "Evaluate now" }));
  // 429면 Retry-After만큼 기다렸다가 다시 묻는다.
  expect(await within(preview).findByText("Evaluating again in 1 s.")).toBeInTheDocument();
  expect(
    await within(preview).findByText("1 of 2 subjects match", {}, { timeout: 3000 }),
  ).toBeInTheDocument();
  expect(asked).toBe(2);
  expect(within(preview).getByText("cpu 93.4 > 90")).toBeInTheDocument();
  expect(within(preview).getByText("Nodes that did not answer: node-c")).toBeInTheDocument();
  // 덧말은 code로 번역하고, 모르는 code는 서버 문구 그대로
  expect(
    within(preview).getByText(
      "Durations (for …) are not checked: this shows whether the conditions hold right now.",
    ),
  ).toBeInTheDocument();
  expect(within(preview).getByText("a note this screen does not know")).toBeInTheDocument();
  const pick = within(preview).getByRole("button", { name: /node-a: True/ });
  await user.click(pick);
  expect(pick).toHaveAttribute("aria-pressed", "true");
  const first = within(dialog).getByRole("group", { name: "Condition 1: Node metric" });
  expect(within(first).getByText("True · Value 93.4 · threshold 90")).toBeInTheDocument();
  const second = within(dialog).getByRole("group", { name: "Condition 2: Node metric" });
  expect(within(second).getByText("False · Value 41 · threshold 90")).toBeInTheDocument();
  await expectNoAxeViolations(dialog, { disable: ["region"] });
});

it("dims an outdated preview after the tree changes and stops painting it on the blocks", async () => {
  setup();
  server.use(
    http.post(apiUrl("/alert-rules/-preview"), () =>
      HttpResponse.json({
        evaluator: "node",
        notes: [],
        truncated: false,
        unreachable: [],
        unsupported: [],
        subjects: [
          {
            subject: { kind: "node", id: "n1", name: "node-a" },
            truth: "true",
            tree: {
              truth: "true",
              of: [
                { truth: "true", value: 93.4, threshold: 90 },
                { truth: "false", value: 41, threshold: 90 },
              ],
            },
          },
        ],
      }),
    ),
  );
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  const add = within(dialog).getByRole("button", { name: "And condition" });
  await waitFor(() => expect(add).toBeEnabled());
  await user.click(add);
  const preview = await within(dialog).findByRole("region", { name: "Evaluate now" });
  await user.click(within(preview).getByRole("button", { name: "Evaluate now" }));
  const pick = await within(preview).findByRole("button", { name: /node-a: True/ });
  await user.click(pick);
  const first = within(dialog).getByRole("group", { name: "Condition 1: Node metric" });
  expect(within(first).getByText("True · Value 93.4 · threshold 90")).toBeInTheDocument();
  // 첫 조건을 아래로 — 옛 결과가 자리로 바뀐 블록에 칠해지면 안 된다.
  await user.click(
    within(first).getByRole("button", { name: "More for Condition 1: Node metric" }),
  );
  await user.click(await screen.findByRole("menuitem", { name: "Move down" }));
  expect(
    within(preview).getByText(
      "The conditions changed — these results are for the earlier conditions. Evaluate again.",
    ),
  ).toBeInTheDocument();
  expect(pick).toBeDisabled();
  expect(pick).toHaveAttribute("aria-pressed", "false");
  expect(within(dialog).queryByText(/Value 93\.4/)).toBeNull();
  expect(within(dialog).queryByText(/Value 41/)).toBeNull();
});

it("puts a server error on the block it points at", async () => {
  setup();
  server.use(
    http.post(apiUrl("/alert-rules"), () =>
      HttpResponse.json(
        {
          code: "invalid_request",
          message:
            "condition.of[0] (cpu) is evaluated on each node and condition.of[1] (node_offline) on the leader; split them into two rules",
        },
        { status: 400 },
      ),
    ),
  );
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  const add = within(dialog).getByRole("button", { name: "And condition" });
  await waitFor(() => expect(add).toBeEnabled());
  await user.click(add);
  await within(dialog).findByRole("region", { name: "And group" });
  await create(user);
  // 서버 문구는 만들기 줄과 조건 패널에, 조건 창을 다시 열면 그 블록에
  const sheet = screen.getByRole("dialog", { name: "Create alert rule" });
  expect(
    (await within(sheet).findAllByText(/split them into two rules/)).length,
  ).toBeGreaterThanOrEqual(2);
  const again = await openPanel(user, "Condition");
  const first = within(again).getByRole("group", { name: "Condition 1: Node metric" });
  expect(await within(first).findByText(/split them into two rules/)).toBeInTheDocument();
  const second = within(again).getByRole("group", { name: "Condition 2: Node metric" });
  expect(within(second).getByText(/split them into two rules/)).toBeInTheDocument();
});

it("lists a tree rule as an expression and edits it as text", async () => {
  const sent = setup([TREE_RULE]);
  const user = userEvent.setup();
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  const row = (await screen.findByText("node-overload")).closest("tr")!;
  expect(row).toHaveTextContent(
    "node.cpu > 90 for 5m and (node.mem_percent > 95 or bond_degraded)",
  );
  expect(row).toHaveTextContent("Node evaluates");
  await user.click(within(row).getByRole("button", { name: "Edit node-overload" }));
  const sheet = await screen.findByRole("dialog", { name: "Edit alert rule node-overload" });
  // 묶음 규칙은 빌더로 연다(패널 요약은 식).
  expect(
    within(sheet).getByRole("button", {
      name: /^Condition: node\.cpu > 90 for 5m and \(node\.mem_percent > 95 or bond_degraded\)/,
    }),
  ).toBeVisible();
  const dialog = await openPanel(user, "Condition");
  const root = await within(dialog).findByRole("region", { name: "And group" });
  expect(within(root).getByRole("region", { name: "Or group (2–3)" })).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Expression" }));
  const text = within(dialog).getByLabelText("Condition expression");
  expect(text).toHaveValue("node.cpu > 90 for 5m and (node.mem_percent > 95 or bond_degraded)");
  await user.clear(text);
  await user.type(text, "node.cpu > 80 or");
  await user.click(within(dialog).getByRole("button", { name: "Blocks" }));
  expect(within(dialog).getByText(/Column 17: expected a condition/)).toBeInTheDocument();
  await user.type(text, " vm_failed");
  // 식 그대로 저장할 수 있다(맨 위 for는 규칙의 지속 시간).
  await user.clear(text);
  await user.type(text, "(node.cpu > 80 or bond_degraded) for 2m");
  await user.click(within(sheet).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.body).toMatchObject({
    spec: {
      condition: {
        kind: "any",
        of: [
          { kind: "node_metric", metric: "cpu", op: "gt", value: 80 },
          { kind: "bond_degraded" },
        ],
      },
      for_secs: 120,
    },
  });
});

it("shows a condition that the block menu does not offer as itself (Q-1506)", async () => {
  const rule = structuredClone(TREE_RULE);
  rule.spec.condition = { kind: "any", of: [{ kind: "evpn_down" }, { kind: "node_offline" }] };
  setup([rule]);
  const user = userEvent.setup();
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await screen.findByRole("button", { name: "Edit node-overload" }));
  await screen.findByRole("dialog", { name: "Edit alert rule node-overload" });
  const dialog = await openPanel(user, "Condition");
  await user.click(await within(dialog).findByRole("button", { name: "Expression" }));
  await user.click(within(dialog).getByRole("button", { name: "Blocks" }));
  const card = await within(dialog).findByRole("group", { name: /^Condition 1: / });
  expect(within(card).getByLabelText(/ Condition type$/)).toHaveValue("evpn_down");
});

it("goes back to the simple form when one condition is left", async () => {
  setup();
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  const add = within(dialog).getByRole("button", { name: "And condition" });
  await waitFor(() => expect(add).toBeEnabled());
  await user.click(add);
  const second = await within(dialog).findByRole("group", { name: "Condition 2: Node metric" });
  await user.selectOptions(
    within(second).getByLabelText("Condition 2: Node metric Duration"),
    "60",
  );
  await user.click(within(dialog).getByRole("button", { name: "Remove Condition 1: Node metric" }));
  // 남은 조건(메모리 > 90, 60초)이 간단 폼으로 — 지속 시간은 규칙(300초)에 더한다.
  expect(within(dialog).getByRole("option", { name: "Node metric" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  expect(within(dialog).getByLabelText("Metric")).toHaveValue("mem_percent");
  await user.keyboard("{Escape}");
  const timing = await openPanel(user, "Severity and duration");
  expect(within(timing).getByLabelText("For (seconds)")).toHaveValue("360");
});

it("keeps one condition when a node does not know trees yet", async () => {
  setup(
    [],
    [READY, { ...NODE, id: "n2", name: "node-old", status: { ...NODE.status, features: [] } }],
  );
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  expect(
    await within(dialog).findByText(
      "To combine conditions, upgrade every node first (older version: node-old).",
    ),
  ).toBeInTheDocument();
  expect(within(dialog).getByRole("button", { name: "And condition" })).toBeDisabled();
});

it("shows the matched conditions of a tree alert", async () => {
  setup();
  server.use(
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({
        alerts: [
          {
            rule: "r2",
            rule_name: "node-overload",
            condition: "all",
            severity: "warning",
            subject: { kind: "node", id: "n1", name: "node-a" },
            state: "firing",
            since: 1_700_000_000_000,
            matched: [
              { path: "condition.of[0]", text: "cpu 93.4 > 90 (for 6m 10s)" },
              { path: "condition.of[1].of[1]", text: "bond0 degraded" },
            ],
          },
        ],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  renderPage(<AlertsPage />, { path: "/alerts" });
  expect(
    await screen.findByText("Matched: cpu 93.4 > 90 (for 6m 10s); bond0 degraded"),
  ).toBeInTheDocument();
});

it("drops a late answer for an older condition and asks again with the current one", async () => {
  setup();
  const asked: unknown[] = [];
  let release: (() => void) | null = null;
  // 간단 모드의 rail도 "지금 평가"를 묻는다 — 빌더의 단추를 누른 뒤의 물음만 센다
  let armed = false;
  server.use(
    http.post(apiUrl("/alert-rules/-preview"), async ({ request }) => {
      if (!armed) {
        return HttpResponse.json(EMPTY_PREVIEW);
      }
      const body = (await request.json()) as { spec: { condition: unknown } };
      asked.push(body.spec.condition);
      const old = asked.length === 1;
      if (old) {
        // 첫 답은 늦게 — 그 사이에 조건을 바꾼다.
        await new Promise<void>((r) => (release = r));
      }
      return HttpResponse.json({
        evaluator: "node",
        notes: [],
        truncated: false,
        unreachable: [],
        unsupported: [],
        subjects: [
          {
            subject: { kind: "node", id: "n1", name: old ? "old-answer" : "new-answer" },
            truth: "true",
            tree: { truth: "true", of: [{ truth: "true" }, { truth: "true" }] },
          },
        ],
      });
    }),
  );
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  const add = within(dialog).getByRole("button", { name: "And condition" });
  await waitFor(() => expect(add).toBeEnabled());
  await user.click(add);
  const preview = await within(dialog).findByRole("region", { name: "Evaluate now" });
  armed = true;
  await user.click(within(preview).getByRole("button", { name: "Evaluate now" }));
  await waitFor(() => expect(asked).toHaveLength(1));
  const second = within(dialog).getByRole("group", { name: "Condition 2: Node metric" });
  const value = within(second).getByLabelText("Threshold");
  await user.clear(value);
  await user.type(value, "70");
  release!();
  // 옛 답은 버린다 — 늦게 온 답이 화면을 덮지 않는다.
  await new Promise((r) => setTimeout(r, 300));
  expect(within(preview).queryByText("old-answer")).toBeNull();
  // 옛 답은 버리고 지금 조건으로 다시 묻는다(5초 한도 뒤).
  expect(await within(preview).findByText("new-answer", {}, { timeout: 8000 })).toBeInTheDocument();
  expect(within(preview).queryByText("old-answer")).toBeNull();
  expect(asked).toHaveLength(2);
  expect(asked[1]).toMatchObject({ of: [{}, { value: 70 }] });
}, 15_000);
