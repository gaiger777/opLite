// 경보 규칙 작성기(만들기 개편 CX-7): 간단 모드의 "지금 평가" rail, 템플릿 프리셋, 비슷하게 만들기(행·주소), 알림 대상이 없을 때
// 알림 창 안 빠른 카드.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { AlertRule } from "@/alerts/alerts";
import { AlertsPage } from "@/alerts/AlertsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, create, openPanel } from "@/test/composer";
import { NODE } from "@/test/fixtures";
import { findEnabledButton, mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

const READY = { ...NODE, status: { ...NODE.status, features: ["rule-builder"] } };

const RULE: AlertRule = {
  id: "r1",
  name: "cpu-hot",
  revision: 7,
  labels: {},
  spec: {
    enabled: true,
    condition: { kind: "node_metric", metric: "cpu", op: "gt", value: 90 },
    for_secs: 300,
    severity: "critical",
    targets: ["ops-mail"],
    repeat_secs: 14_400,
    send_resolved: true,
    nodes: ["node-a"],
  },
  status: {},
};

function setup({
  items = [RULE],
  targets = [] as unknown[],
  nodes = [READY] as (typeof NODE)[],
} = {}) {
  mockLists({ node: nodes });
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/alert-rules"), () => HttpResponse.json({ revision: 1, items })),
    http.get(apiUrl("/notification-targets"), () =>
      HttpResponse.json({ revision: 1, items: targets }),
    ),
    http.post(apiUrl("/alert-rules"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(RULE, { status: 201 });
    }),
  );
  return sent;
}

async function openCreate(user: ReturnType<typeof userEvent.setup>) {
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await findEnabledButton("Create rule"));
  return screen.findByRole("dialog", { name: "Create alert rule" });
}

it("previews the simple rule on the rail and says how many would fire now", async () => {
  setup({ items: [] });
  const asked: unknown[] = [];
  server.use(
    http.post(apiUrl("/alert-rules/-preview"), async ({ request }) => {
      asked.push(await request.json());
      return HttpResponse.json({
        evaluator: "node",
        notes: [],
        truncated: false,
        unreachable: [],
        unsupported: [],
        subjects: ["node-a", "node-b", "node-c"].map((name, i) => ({
          subject: { kind: "node", id: `n${i}`, name },
          truth: i < 2 ? "true" : "false",
          tree: { truth: i < 2 ? "true" : "false" },
        })),
      });
    }),
  );
  const user = userEvent.setup();
  const sheet = await openCreate(user);
  // 조건 패널과 rail의 문제 목록에
  expect(
    await within(sheet).findAllByText(
      "Right now this would fire for 2 of 3",
      {},
      { timeout: 5000 },
    ),
  ).not.toHaveLength(0);
  // rail의 미리보기(계획 120): 울리는 대상 목록
  const preview = await within(sheet).findByRole("region", { name: "Preview" });
  expect(
    within(preview).getByText("With current values 2 of 3 would fire (duration not counted)."),
  ).toBeInTheDocument();
  expect(within(preview).getByText("node-a")).toBeInTheDocument();
  expect(within(preview).queryByText("node-c")).toBeNull();
  // 보낸 것은 만들기와 같은 규칙(기본값 — 노드 CPU > 90, 5분)
  expect(asked[0]).toEqual({
    spec: {
      enabled: true,
      condition: { kind: "node_metric", metric: "cpu", op: "gt", value: 90 },
      for_secs: 300,
      severity: "warning",
      targets: [],
      repeat_secs: 14_400,
      send_resolved: true,
    },
  });
  // 경고일 뿐 — 만들 수 있다
  await create(user);
  expect(await screen.findByText("Alert rule node-cpu created.")).toBeInTheDocument();
}, 30_000);

it("does not preview on a cluster with nodes that do not know the preview", async () => {
  setup({ items: [], nodes: [NODE] });
  let asked = 0;
  server.use(
    http.post(apiUrl("/alert-rules/-preview"), () => {
      asked += 1;
      return HttpResponse.json({}, { status: 500 });
    }),
  );
  const user = userEvent.setup();
  const sheet = await openCreate(user);
  expect(
    await within(sheet).findByText(/The server check works after all nodes are upgraded/),
  ).toBeInTheDocument();
  await new Promise((r) => setTimeout(r, 800));
  expect(asked).toBe(0);
}, 30_000);

it("fills the condition tree from a template preset and undoes it", async () => {
  setup({ items: [] });
  const user = userEvent.setup();
  const sheet = await openCreate(user);
  const preset = within(sheet).getByRole("combobox", { name: "Preset" });
  await waitFor(() =>
    expect(within(preset).getByRole("option", { name: "Node overload" })).toBeInTheDocument(),
  );
  await user.selectOptions(preset, "nodeOverload");
  expect(
    within(sheet).getByRole("button", {
      name: /^Condition: node\.cpu > 90 for 5m and node\.mem_percent > 90/,
    }),
  ).toBeVisible();
  expect(within(sheet).getByRole("button", { name: /^Name: rule/ })).toBeVisible();
  const tree = await openPanel(user, "Condition");
  expect(within(tree).getByRole("region", { name: "And group" })).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await user.click(within(sheet).getByRole("button", { name: "Undo" }));
  expect(within(sheet).getByRole("button", { name: /^Condition: Node CPU % > 90/ })).toBeVisible();
}, 30_000);

it("creates a similar rule from the row with a new name and the same condition", async () => {
  const sent = setup({ targets: [] });
  const user = userEvent.setup();
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click((await rowMenuItem("cpu-hot", "Create similar…"))!);
  const sheet = await screen.findByRole("dialog", { name: "Create alert rule" });
  expect(within(sheet).getByRole("button", { name: /^Name: cpu-hot-2/ })).toBeVisible();
  expect(within(sheet).getByRole("button", { name: /^Watch: node-a/ })).toBeVisible();
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({ name: "cpu-hot-2", spec: RULE.spec });
}, 30_000);

it("opens a similar rule from the address", async () => {
  setup();
  renderPage(<AlertsPage />, {
    path: "/alerts/rules/-new",
    url: "/alerts/rules/-new?create=1&from=cpu-hot",
  });
  const sheet = await screen.findByRole("dialog", { name: "Create alert rule" });
  expect(within(sheet).getByRole("button", { name: /^Name: cpu-hot-2/ })).toBeVisible();
  expect(
    within(sheet).getByRole("button", { name: /^Severity and duration: Critical/ }),
  ).toBeVisible();
});

it("makes a webhook target in the notify panel when there is none and picks it", async () => {
  const sent = setup({ items: [] });
  const targets: unknown[] = [];
  let made: unknown[] = [];
  server.use(
    http.get(apiUrl("/notification-targets"), () =>
      HttpResponse.json({ revision: 1, items: targets }),
    ),
    http.post(apiUrl("/notification-targets"), async ({ request }) => {
      const body = (await request.json()) as { name: string };
      made = [...made, body];
      targets.push({
        id: "t9",
        name: body.name,
        revision: 1,
        enabled: true,
        target: {
          kind: "webhook",
          url: "https://h/…",
          format: "json",
          header_names: [],
          has_token: false,
        },
      });
      return HttpResponse.json(targets[0] as object, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const sheet = await openCreate(user);
  const notify = await openPanel(user, "Notify");
  expect(within(notify).getByText(/There are no notification targets/)).toBeInTheDocument();
  const card = within(notify).getByRole("form", { name: "New webhook target" });
  await expectNoAxeViolations(notify);
  await user.type(within(card).getByLabelText("URL"), "https://hooks.example.com/x");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  await waitFor(() =>
    expect(made).toEqual([
      {
        name: "webhook",
        enabled: true,
        target: { kind: "webhook", url: "https://hooks.example.com/x", format: "json" },
      },
    ]),
  );
  // 만든 대상이 바로 골라진다
  await waitFor(() =>
    expect(within(sheet).getByRole("button", { name: /^Notify: webhook/ })).toBeVisible(),
  );
  await user.keyboard("{Escape}");
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({ spec: { targets: ["webhook"] } });
}, 30_000);

it("keeps the hardware kinds out of reach until every node watches hardware", async () => {
  setup({ items: [] });
  const user = userEvent.setup();
  await openCreate(user);
  const pop = await openPanel(user, "Condition");
  const fan = within(within(pop).getByRole("group", { name: "Hardware" })).getByRole("option", {
    name: /^Fan failed/,
  });
  expect(fan).toHaveAttribute("aria-disabled", "true");
  await choose(user, pop, "VM failed");
  await waitFor(() => expect(pop).not.toBeInTheDocument());
}, 30_000);
