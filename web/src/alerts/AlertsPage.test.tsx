import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { type AlertRule, withRuleDefaults } from "@/alerts/alerts";
import { AlertsPage } from "@/alerts/AlertsPage";
import { assistantState } from "@/layout/assistantEntry";
import { expectNoAxeViolations } from "@/test/axe";
import { FLOW_NODE } from "@/test/flows";
import { findEnabledButton, mockLists, renderPage } from "@/test/render";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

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
  },
  status: {},
};

const VIEWER = {
  user: "00000000-0000-0000-0000-000000000002",
  name: "eve",
  role: "viewer" as const,
};

function rules(items: AlertRule[] = [RULE]) {
  return http.get(apiUrl("/alert-rules"), () => HttpResponse.json({ revision: 1, items }));
}

type User = ReturnType<typeof userEvent.setup>;

// 만들기 개편 CX-7: 규칙은 작성기 서랍 — 패널을 눌러 고르기 창에서 고친다. 요청 본문은 옛 서랍과 같다.
async function nameRule(user: User, name: string) {
  const pop = await openPanel(user, "Name");
  await fillIn(user, "Name", name, pop);
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
}

/** 조건 창에서 종류를 고른다(칸이 있는 종류면 창이 열린 채 — 그 창을 돌려준다) */
async function pickCondition(user: User, kind: string) {
  const pop = await openPanel(user, "Condition");
  await choose(user, pop, kind);
  return pop;
}

// 용량 예측 경보(계획 81)는 값 대신 남은 날을 말하고, 원인·해결에서 그 대상의 예측으로 간다(사용자 2026-12-20: "값 20"으로는
// 무엇인지·어떻게 고칠지 몰랐다).
it("tells how many days a capacity runway alert has left and links its forecast", async () => {
  server.use(
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({
        alerts: [
          {
            rule: "r9",
            rule_name: "default-capacity-runway",
            severity: "warning",
            condition: "capacity_runway",
            subject: { kind: "pool", id: "p1", name: "bk", node: "svc01" },
            state: "firing",
            since: 1_800_000_000_000,
            value: 20,
          },
        ],
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  renderPage(<AlertsPage />, { path: "/alerts" });
  const list = await screen.findByRole("list", { name: "Active" });
  expect(list).toHaveTextContent("about 20 days left");
  expect(list).not.toHaveTextContent("value 20");
  await userEvent.click(within(list).getByText("Cause and fix", { selector: "summary" }));
  expect(within(list).getByRole("link", { name: "See the forecast" })).toHaveAttribute(
    "href",
    "/capacity-planning?scope=pool%3Ap1",
  );
});

it("lists active alerts and nodes that did not answer", async () => {
  server.use(
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({
        alerts: [
          {
            rule: "r1",
            rule_name: "cpu-hot",
            severity: "critical",
            condition: "node_metric",
            subject: { kind: "node", id: "n1", name: "node-a" },
            state: "pending",
            since: 1_800_000_000_000,
            value: 93.5,
            threshold: 90,
          },
        ],
        unreachable: ["node-b"],
        unsupported: ["node-c"],
      }),
    ),
  );
  renderPage(<AlertsPage />, { path: "/alerts" });
  expect(await screen.findByRole("heading", { level: 1, name: "Alerts" })).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Active" })).toHaveAttribute("aria-current", "page");
  const list = await screen.findByRole("list", { name: "Active" });
  expect(list).toHaveTextContent("cpu-hot");
  expect(list).toHaveTextContent("Pending");
  expect(list).toHaveTextContent("value 93.5 · threshold 90");
  // 조건별 원인·해결(계획 77-2): 접혀 있다가 펼친다.
  const runbook = within(list).getByText("Cause and fix", { selector: "summary" });
  expect(runbook).toHaveAccessibleName("Cause and fix: cpu-hot");
  await userEvent.click(runbook);
  expect(runbook.closest("details")).toHaveAttribute("open");
  expect(runbook.closest("details")).toHaveTextContent("crossed the rule's threshold");
  expect(
    screen.getByText(/did not answer, so their alerts are missing: node-b/),
  ).toBeInTheDocument();
  expect(screen.getByText(/older version without alerts: node-c/)).toBeInTheDocument();
  // 원인 찾기(계획 138-3): 경보 키로 연다
  expect(within(list).getByRole("link", { name: "Diagnose cpu-hot" })).toHaveAttribute(
    "href",
    "/diagnose?kind=alert&id=r1%2Fnode%2Fn1",
  );
  // AI 도우미(계획 84): 이 경보를 맥락으로 연다
  await userEvent.click(within(list).getByRole("button", { name: "Ask AI about cpu-hot" }));
  expect(assistantState()).toEqual({
    open: true,
    ask: { context: { kind: "alert", name: "cpu-hot" } },
  });
});

it("explains an empty list of active alerts", async () => {
  server.use(
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({ alerts: [], unreachable: [], unsupported: [] }),
    ),
  );
  renderPage(<AlertsPage />, { path: "/alerts" });
  const empty = (await screen.findByText("No active alerts.")).closest<HTMLElement>(
    "[data-slot=empty-state]",
  )!;
  expect(empty).toHaveTextContent("When a problem matches a rule, it shows up here.");
  expect(within(empty).queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  expect(screen.queryByRole("list", { name: "Active" })).not.toBeInTheDocument();
});

it("shows rules read-only to a viewer", async () => {
  server.use(rules());
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules", as: VIEWER });
  const table = await screen.findByRole("table", { name: "Rules" });
  const row = await within(table).findByRole("row", { name: /cpu-hot/ });
  expect(row).toHaveTextContent("Node CPU % > 90");
  expect(row).toHaveTextContent("for 300 s");
  expect(row).toHaveTextContent("Critical");
  expect(row).toHaveTextContent("ops-mail");
  expect(screen.queryByRole("button", { name: "Create rule" })).not.toBeInTheDocument();
  expect(within(row).queryByRole("button", { name: "Edit cpu-hot" })).not.toBeInTheDocument();
});

it("creates a rule with the chosen targets", async () => {
  const sent: unknown[] = [];
  server.use(
    rules([]),
    http.get(apiUrl("/notification-targets"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          {
            id: "t1",
            name: "ops-mail",
            revision: 1,
            enabled: true,
            target: {
              kind: "webhook",
              url: "https://h/…",
              format: "json",
              header_names: [],
              has_token: false,
            },
          },
        ],
      }),
    ),
    http.post(apiUrl("/alert-rules"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(RULE, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  // 빈 목록은 빈 상태(설명·만들기)로 보인다. "자세히"는 화면 머리의 도움말과 겹쳐 두지 않는다.
  const empty = (await screen.findByText("No alert rules.")).closest<HTMLElement>(
    "[data-slot=empty-state]",
  )!;
  expect(empty).toHaveTextContent("A rule watches a condition");
  expect(within(empty).queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 만들기 단추는 비었어도 화면 머리에 하나만 있다(빈 상태 판에는 없다)
  expect(within(empty).queryByRole("button", { name: "Create rule" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Create rule" }));
  const sheet = await screen.findByRole("dialog", { name: "Create alert rule" });
  // 똑똑한 기본값: 노드 CPU > 90, 이름은 조건에서(자동), 심각도·지속은 권하는 기본값, 화면에만
  expect(within(sheet).getByRole("button", { name: /^Name: node-cpu/ })).toBeVisible();
  expect(within(sheet).getByRole("button", { name: /^Notify: Screen only/ })).toBeVisible();
  const pop = await pickCondition(user, "Storage pool usage");
  await fillIn(user, "Used above (%)", "90", pop);
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  // 이름이 조건을 따라 바뀐다(사람이 고치기 전)
  expect(within(sheet).getByRole("button", { name: /^Name: pool-usage/ })).toBeVisible();
  await nameRule(user, "pool-full");
  // 대상을 고르지 않으면 화면에만 울린다고 알려 준다(계획 79).
  const notify = await openPanel(user, "Notify");
  expect(within(notify).getByText(/only show the alert on the Alerts page/)).toBeInTheDocument();
  await choose(user, notify, "ops-mail");
  await user.keyboard("{Escape}");
  expect(within(sheet).getByRole("button", { name: /^Notify: ops-mail/ })).toBeVisible();
  await expectNoAxeViolations(sheet);
  await create(user);
  expect(await screen.findByText("Alert rule pool-full created.")).toBeInTheDocument();
  expect(sent).toEqual([
    {
      name: "pool-full",
      spec: {
        enabled: true,
        condition: { kind: "pool_usage", percent: 90 },
        for_secs: 300,
        severity: "warning",
        targets: ["ops-mail"],
        repeat_secs: 14_400,
        send_resolved: true,
      },
    },
  ]);
});

it("edits and deletes a rule with the revision it read", async () => {
  const puts: { ifMatch: string | null; body: unknown }[] = [];
  const deletes: (string | null)[] = [];
  server.use(
    rules(),
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.put(apiUrl("/alert-rules/:key"), async ({ request }) => {
      puts.push({ ifMatch: request.headers.get("If-Match"), body: await request.json() });
      return HttpResponse.json(RULE);
    }),
    http.delete(apiUrl("/alert-rules/:key"), ({ request }) => {
      deletes.push(request.headers.get("If-Match"));
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await screen.findByRole("button", { name: "Edit cpu-hot" }));
  const sheet = await screen.findByRole("dialog", { name: "Edit alert rule cpu-hot" });
  // 지금 없는 대상도 골라 둔 채로 보인다.
  const notify = await openPanel(user, "Notify");
  expect(within(notify).getByRole("option", { name: "ops-mail" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await user.keyboard("{Escape}");
  const pop = await openPanel(user, "Condition");
  await fillIn(user, "Threshold", "95", pop);
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  await user.click(within(sheet).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Alert rule cpu-hot saved.")).toBeInTheDocument();
  expect(puts).toEqual([
    {
      ifMatch: "7",
      body: {
        labels: {},
        spec: { ...RULE.spec, condition: { ...RULE.spec.condition, value: 95 } },
      },
    },
  ]);

  // 지우기는 ⋯ 메뉴 맨 아래(행에는 이름 있는 주 동작 "Edit" 하나 — 계획 85 틀 T1)
  await user.click((await rowMenuItem("cpu-hot", "Delete"))!);
  const confirm = await screen.findByRole("alertdialog", { name: "Delete alert rule cpu-hot?" });
  await user.click(within(confirm).getByRole("button", { name: "Delete" }));
  expect(await screen.findByText("Alert rule cpu-hot deleted.")).toBeInTheDocument();
  expect(deletes).toEqual(["7"]);
});

it("lists sent notifications for the chosen period", async () => {
  const since: number[] = [];
  server.use(
    http.get(apiUrl("/alerts/history"), ({ request }) => {
      since.push(Number(new URL(request.url).searchParams.get("since")));
      return HttpResponse.json({
        records: [
          {
            at: 1_800_000_000_000,
            node: "node-a",
            rule: "cpu-hot",
            subject: "node-a",
            state: "firing",
            target: "ops-mail",
            ok: true,
          },
          {
            at: 1_799_999_000_000,
            node: "node-a",
            state: "test",
            target: "phone",
            ok: false,
            error: "connection refused",
          },
          // admin이 아니면 대상 이름과 오류 문구가 없다.
          { at: 1_799_998_000_000, node: "node-b", state: "event", ok: false },
        ],
        unreachable: [],
        unsupported: [],
        truncated: true,
      });
    }),
  );
  const user = userEvent.setup();
  const { router } = renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=history" });
  const table = await screen.findByRole("table", { name: "Sent notifications" });
  await within(table).findByText("connection refused");
  const rows = within(table).getAllByRole("row");
  // 결과가 맨 앞, 시각은 끝(해·초까지)
  expect(rows[1]).toHaveTextContent(/^Sentcpu-hotFiringnode-aops-mailnode-a\d{4}-\d{2}-\d{2} /);
  expect(rows[2]).toHaveTextContent(/^Failedconnection refused—Test—phonenode-a/);
  expect(rows[3]).toHaveTextContent(/^Failed—Event——node-b/);
  expect(screen.getByText("Only the newest notifications are shown.")).toBeInTheDocument();
  // 다른 기록 화면과 같은 거르기 막대: 상태 칩(수)·찾기·칩, "적용" 없이 바로
  const bar = screen.getByRole("search", { name: "Filter sent notifications" });
  const statuses = within(bar).getByRole("list", { name: "Filter by status" });
  expect(
    within(statuses)
      .getAllByRole("button")
      .map((b) => b.textContent),
  ).toEqual(["All3", "Sent1", "Failed2"]);
  await user.click(within(statuses).getByRole("button", { name: /^Failed/ }));
  expect(within(table).getAllByRole("row")).toHaveLength(3);
  await user.click(within(bar).getByRole("button", { name: "Filter by Node" }));
  await user.click(await screen.findByRole("button", { name: "node-b" }));
  expect(within(table).getAllByRole("row")).toHaveLength(2);
  expect(router.state.location.search).toBe("?tab=history&status=failed&node=node-b");
  // 읽은 기록 안에서 아무것도 맞지 않으면 "맞는 것 없음"
  await user.type(within(bar).getByRole("searchbox"), "zzz");
  expect(within(table).getByText("Nothing matches the search or filter.")).toBeInTheDocument();
  await user.clear(within(bar).getByRole("searchbox"));
  await user.click(within(bar).getByRole("button", { name: "Period: Last 24 hours" }));
  await user.click(await screen.findByRole("button", { name: "Last 7 days" }));
  await vi.waitFor(() => expect(since).toHaveLength(2));
  // 24시간 전부터, 그다음 7일 전부터
  expect(since[0]! - since[1]!).toBeGreaterThan(5.9 * 86_400_000);
});

it("hides the rules tab from users with alert.read only in a folder", async () => {
  // `GET /alert-rules`는 루트 alert.read다(리뷰 2).
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read"],
        root_contents: ["system.read"],
        folders: { "019a0f3c-0000-7000-8009-00000000000a": ["alert.read"] },
        contents: { "019a0f3c-0000-7000-8009-00000000000a": ["alert.read"] },
        objects: [],
      }),
    ),
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({ alerts: [], unreachable: [], unsupported: [] }),
    ),
  );
  // 전역 역할로 본 값(viewer)이 받은 권한으로 바뀌면 탭이 사라진다.
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts", as: VIEWER });
  expect(await screen.findByRole("link", { name: "Active" })).toBeInTheDocument();
  await waitFor(() =>
    expect(screen.queryByRole("link", { name: "Rules" })).not.toBeInTheDocument(),
  );
});

it("offers the DR conditions with a recovery plan filter (plan 76)", async () => {
  const sent: unknown[] = [];
  server.use(
    rules([]),
    http.get(apiUrl("/dr-plans"), () =>
      HttpResponse.json({
        revision: 1,
        items: [{ id: "p1", name: "web-tier", revision: 1, spec: {}, status: {} }],
      }),
    ),
    http.get(apiUrl("/notification-targets"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          {
            id: "t1",
            name: "ops-mail",
            revision: 1,
            enabled: true,
            target: {
              kind: "webhook",
              url: "https://h/…",
              format: "json",
              header_names: [],
              has_token: false,
            },
          },
        ],
      }),
    ),
    http.post(apiUrl("/alert-rules"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(RULE, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await findEnabledButton("Create rule"));
  await screen.findByRole("dialog", { name: "Create alert rule" });
  await nameRule(user, "dr-runs");
  const condition = await openPanel(user, "Condition");
  expect(within(condition).getByRole("group", { name: "DR" })).toBeInTheDocument();
  // 칸이 없는 종류는 고르면 창이 닫힌다
  await choose(user, condition, "DR run failed");
  await waitFor(() => expect(condition).not.toBeInTheDocument());
  // 계획으로 거르고, 노드로는 거르지 않는다
  const scope = await openPanel(user, "Watch");
  expect(within(scope).queryByRole("group", { name: "Only nodes" })).not.toBeInTheDocument();
  const plans = within(scope).getByRole("group", { name: "Only recovery plans" });
  await choose(user, plans, "web-tier");
  await user.keyboard("{Escape}");
  const notify = await openPanel(user, "Notify");
  await choose(user, notify, "ops-mail");
  await user.keyboard("{Escape}");
  await create(user);
  await waitFor(() =>
    expect(sent).toEqual([
      {
        name: "dr-runs",
        spec: {
          enabled: true,
          condition: { kind: "dr_run_failed", plans: ["web-tier"] },
          for_secs: 0,
          severity: "warning",
          targets: ["ops-mail"],
          repeat_secs: 14_400,
          send_resolved: true,
        },
      },
    ]),
  );
});

it("suggests critical for the DR source-returned condition (plan 76 review 1)", async () => {
  server.use(
    rules([]),
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
  const user = userEvent.setup();
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await findEnabledButton("Create rule"));
  const sheet = await screen.findByRole("dialog", { name: "Create alert rule" });
  expect(
    within(sheet).getByRole("button", { name: /^Severity and duration: Warning/ }),
  ).toBeVisible();
  await pickCondition(user, "DR source cluster back");
  expect(
    within(sheet).getByRole("button", { name: /^Severity and duration: Critical/ }),
  ).toBeVisible();
  const timing = await openPanel(user, "Severity and duration");
  expect(within(timing).getByLabelText("Severity")).toHaveValue("critical");
  expect(within(timing).getByText(/Recommended: Critical/)).toBeInTheDocument();
  await user.keyboard("{Escape}");
  const scope = await openPanel(user, "Watch");
  expect(within(scope).getByRole("group", { name: "Only recovery plans" })).toBeInTheDocument();
});

it("marks screen-only rules and attaches targets to every default rule", async () => {
  const sent: unknown[] = [];
  const DEFAULT: AlertRule = {
    ...RULE,
    id: "r2",
    name: "default-node-offline",
    labels: { "orbivisor.io/default": "true" },
    spec: { ...RULE.spec, condition: { kind: "node_offline" }, for_secs: 60, targets: [] },
  };
  server.use(
    rules([RULE, DEFAULT]),
    http.get(apiUrl("/notification-targets"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          {
            id: "t1",
            name: "ops-mail",
            revision: 1,
            enabled: true,
            target: {
              kind: "webhook",
              url: "https://h/…",
              format: "json",
              header_names: [],
              has_token: false,
            },
          },
        ],
      }),
    ),
    http.post(apiUrl("/alert-rules/attach-defaults"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json({ updated: ["default-node-offline"], unchanged: [] });
    }),
  );
  const user = userEvent.setup();
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  const table = await screen.findByRole("table", { name: "Rules" });
  const row = await within(table).findByRole("row", { name: /default-node-offline/ });
  expect(row).toHaveTextContent("Default");
  expect(row).toHaveTextContent("On screen only");
  expect(within(table).getByRole("row", { name: /cpu-hot/ })).not.toHaveTextContent(
    "On screen only",
  );
  await user.click(screen.getByRole("button", { name: "Attach targets to default rules" }));
  const dialog = await screen.findByRole("dialog", { name: "Attach targets to default rules" });
  expect(dialog).toHaveTextContent("The 1 default safety rules");
  await user.click(within(dialog).getByRole("button", { name: "Attach" }));
  expect(within(dialog).getByText("Choose at least one notification target.")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("checkbox", { name: "ops-mail" }));
  await user.click(within(dialog).getByRole("button", { name: "Attach" }));
  expect(await screen.findByText("Attached the targets to 1 default rules.")).toBeInTheDocument();
  expect(sent).toEqual([{ targets: ["ops-mail"] }]);
});

// 계획 85 틀 T1: 규칙 목록은 공용 표 — 찾기(8줄 넘을 때)·거르기 칩·정렬·행 동작 "주 동작 하나 + ⋯"
it("finds, filters and sorts rules in the shared list and keeps the tab in the address", async () => {
  const user = userEvent.setup();
  const many: AlertRule[] = Array.from({ length: 9 }, (_, i) => ({
    ...RULE,
    id: `r${i}`,
    name: i === 3 ? "pool-full" : `cpu-hot-${i}`,
    spec: {
      ...RULE.spec,
      enabled: i % 2 === 0,
      severity: i === 3 ? "warning" : "critical",
      condition:
        i === 3 ? { kind: "pool_usage", percent: 85 } : { ...RULE.spec.condition, value: 80 + i },
      targets: i === 3 ? [] : ["ops-mail"],
    },
  }));
  server.use(
    rules(many),
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
  // 한 쪽 줄 수는 창 높이에 맞춘다 — 아홉 줄이 한 쪽에 드는 높이로
  vi.stubGlobal("innerHeight", 1200);
  const { router, container } = renderPage(<AlertsPage />, {
    path: "/alerts",
    url: "/alerts?tab=rules",
  });
  const table = await screen.findByRole("table", { name: "Rules" });
  // 머리 + 묶음 머리 둘(노드 8 · 스토리지·백업 1) + 노드 규칙 여덟 — 켜진 규칙이 없는 묶음(스토리지)은 처음에 접혀 있다
  await waitFor(() => expect(within(table).getAllByRole("row")).toHaveLength(11));
  expect(
    within(table)
      .getAllByRole("columnheader")
      .map((h) => h.textContent),
  ).toEqual(["Rule", "State", "Severity", "Notification targets", "Actions", "Details"]);
  expect(
    within(table)
      .getAllByRole("button", { expanded: true })
      .filter((b) => b.hasAttribute("data-group-toggle"))
      .map((b) => b.textContent),
  ).toEqual(["Nodes · 5 of 8 on"]);
  await user.click(within(table).getByRole("button", { name: "Storage and backups · 0 of 1 on" }));
  expect(within(table).getAllByRole("row")).toHaveLength(12);
  // 첫 열은 조건의 사람 말, 규칙 이름(id)은 아래 작은 글자
  const row = within(table).getByText("pool-full").closest("tr")!;
  expect(row).toHaveTextContent("Pool usage > 85 %");
  expect(within(row).getByRole("button", { name: "Edit pool-full" })).toHaveTextContent("Edit");
  expect(within(row).getByRole("button", { name: "Actions for pool-full" })).toBeInTheDocument();
  expect(row).toHaveTextContent("On screen only");
  await expectNoAxeViolations(container, { disable: ["region"] });

  // 찾기: 이름·조건·알림 받을 곳
  await user.type(
    screen.getByRole("textbox", { name: "Find by name, condition or target" }),
    "pool",
  );
  expect(within(table).getAllByRole("row")).toHaveLength(3);
  expect(router.state.location.search).toBe("?tab=rules&q=pool");
  await user.clear(screen.getByRole("textbox", { name: "Find by name, condition or target" }));

  // 거르기 칩: 꺼진 규칙만(노드 3 · 스토리지 1)
  await user.click(screen.getByRole("button", { name: "Filter by State" }));
  await user.click(await screen.findByRole("button", { name: "Off" }));
  expect(within(table).getAllByRole("row")).toHaveLength(7);
  expect(router.state.location.search).toBe("?tab=rules&enabled=off");
  expect(within(table).getByText("pool-full")).toBeInTheDocument();

  // 묶음 접기: 머리 줄은 남고 그 묶음의 줄만 감춘다
  await user.click(within(table).getByRole("button", { name: /^Nodes/ }));
  expect(within(table).getByRole("button", { name: /^Nodes/ })).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  expect(within(table).getAllByRole("row")).toHaveLength(4);
  await user.click(within(table).getByRole("button", { name: /^Nodes/ }));

  // 탭을 바꾸면 이 표의 찾기·정렬·거름은 주소에서 지운다(다른 탭의 표에 따라가지 않게)
  await user.click(screen.getByRole("button", { name: /^Rule/ }));
  expect(router.state.location.search).toBe("?tab=rules&enabled=off&sort=rule");
  server.use(
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({ alerts: [], unreachable: [], unsupported: [] }),
    ),
  );
  // 첫 보기는 ?tab 없이(계획 110-7)
  await user.click(screen.getByRole("link", { name: "Active" }));
  expect(router.state.location.search).toBe("");
  await user.click(screen.getByRole("link", { name: "Rules" }));
  expect(router.state.location.search).toBe("?tab=rules");
  expect(
    within(await screen.findByRole("table", { name: "Rules" })).getAllByRole("row"),
  ).toHaveLength(11);
  vi.unstubAllGlobals();
});

// 계획 85 리뷰 1: 파란 단추는 화면에 하나 — 비어도 머리의 단추 하나만, 읽는 동안은 막힌 채 자리를 지킨다
it("keeps one create button in the header: disabled while loading, there when there are no rules", async () => {
  let release = () => {};
  const gate = new Promise<void>((resolve) => (release = resolve));
  let items: AlertRule[] = [];
  server.use(
    http.get(apiUrl("/alert-rules"), async () => {
      await gate;
      return HttpResponse.json({ revision: 1, items });
    }),
  );
  const { unmount } = renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  const loading = await screen.findByRole("button", { name: "Create rule" });
  expect(loading).toBeDisabled();
  release();
  expect(await screen.findByText("No alert rules.")).toBeInTheDocument();
  expect(screen.getAllByRole("button", { name: "Create rule" })).toHaveLength(1);
  expect(await findEnabledButton("Create rule")).toBeInTheDocument();
  unmount();

  items = [RULE];
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await screen.findByRole("table", { name: "Rules" });
  expect(screen.getAllByRole("button", { name: "Create rule" })).toHaveLength(1);
});

it("leaves the repeat interval empty with the default as a placeholder for rules without one", async () => {
  const user = userEvent.setup();
  const spec = { ...RULE.spec, repeat_secs: undefined } as unknown as AlertRule["spec"];
  server.use(
    rules([{ ...RULE, spec }]),
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await screen.findByRole("button", { name: "Edit cpu-hot" }));
  await screen.findByRole("dialog", { name: "Edit alert rule cpu-hot" });
  const timing = await openPanel(user, "Severity and duration");
  const repeat = within(timing).getByLabelText("Repeat every (seconds)");
  expect(repeat).toHaveValue("");
  expect(repeat).toHaveAttribute("placeholder", "14400");
});

it("reads a rule the server wrote without its default fields as on", async () => {
  // 서버는 `enabled`·`send_resolved`(참)와 `for_secs`(0)를 적지 않는다 — 켜진 규칙이 꺼짐으로 보였다(계획 85-8)
  const bare: Partial<AlertRule["spec"]> = { ...RULE.spec };
  delete bare.enabled;
  delete bare.send_resolved;
  delete bare.for_secs;
  const rule = { ...RULE, spec: bare as AlertRule["spec"] };
  expect(withRuleDefaults(rule).spec).toEqual({ ...RULE.spec, for_secs: 0 });
  server.use(rules([rule]));
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  expect(await screen.findByRole("switch", { name: "Turn on Node CPU % > 90" })).toBeChecked();
});

it("turns a rule off from its row switch with the whole rule and undoes it", async () => {
  const user = userEvent.setup();
  const sent: { ifMatch: string | null; body: unknown }[] = [];
  server.use(
    rules([RULE]),
    http.put(apiUrl("/alert-rules/r1"), async ({ request }) => {
      const body = (await request.json()) as { spec: AlertRule["spec"] };
      sent.push({ ifMatch: request.headers.get("If-Match"), body });
      return HttpResponse.json({ ...RULE, revision: 8 + sent.length - 1, spec: body.spec });
    }),
  );
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await screen.findByText("cpu-hot");
  await user.click(await screen.findByRole("switch", { name: "Turn on Node CPU % > 90" }));
  expect(await screen.findByText('Turned off the rule "Node CPU % > 90".')).toBeInTheDocument();
  // 읽은 revision으로 규칙을 통째로 — 바뀐 것은 enabled뿐
  expect(sent).toEqual([
    { ifMatch: "7", body: { labels: {}, spec: { ...RULE.spec, enabled: false } } },
  ]);
  // 되돌리기는 서버가 준 새 revision으로
  fireEvent.click(screen.getByRole("button", { name: "Undo" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]).toEqual({
    ifMatch: "8",
    body: { labels: {}, spec: { ...RULE.spec, enabled: true } },
  });
});

it("says how many rules are on when nothing is firing", async () => {
  server.use(
    http.get(apiUrl("/alerts"), () =>
      HttpResponse.json({ alerts: [], unreachable: [], unsupported: [] }),
    ),
    rules([
      { ...RULE, spec: { ...RULE.spec, enabled: false } },
      { ...RULE, id: "r2", name: "b", spec: { ...RULE.spec, enabled: false } },
    ]),
  );
  const { unmount } = renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts" });
  // 조용한 까닭이 "아무것도 안 지켜봄"이다
  expect(
    await screen.findByText("0 of 2 rules on — nothing is being watched."),
  ).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "View rules" })).toHaveAttribute(
    "href",
    "/alerts?tab=rules&enabled=off",
  );
  unmount();
  server.use(
    rules([RULE, { ...RULE, id: "r2", name: "b", spec: { ...RULE.spec, enabled: false } }]),
  );
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts" });
  expect(await screen.findByText("1 of 2 rules on")).toBeInTheDocument();
});

it("reads the rules again when a switch hits a newer revision and says to flip it again", async () => {
  const user = userEvent.setup();
  let reads = 0;
  server.use(
    http.get(apiUrl("/alert-rules"), () => {
      reads += 1;
      // 두 번째 읽기부터는 다른 곳에서 바뀐 새 revision
      return HttpResponse.json({
        revision: 1,
        items: [reads === 1 ? RULE : { ...RULE, revision: 9 }],
      });
    }),
  );
  const sent: (string | null)[] = [];
  server.use(
    http.put(apiUrl("/alert-rules/r1"), ({ request }) => {
      sent.push(request.headers.get("If-Match"));
      return sent.length === 1
        ? HttpResponse.json(
            { code: "revision_mismatch", message: "revision 7 is not current" },
            { status: 412 },
          )
        : HttpResponse.json({ ...RULE, revision: 10, spec: { ...RULE.spec, enabled: false } });
    }),
  );
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await screen.findByRole("switch", { name: "Turn on Node CPU % > 90" }));
  expect(
    await screen.findByText(
      "It was changed elsewhere, so the list was read again — turn it on or off again.",
    ),
  ).toBeInTheDocument();
  await waitFor(() => expect(reads).toBe(2));
  // 다시 누르면 새로 읽은 revision으로 보낸다
  await user.click(screen.getByRole("switch", { name: "Turn on Node CPU % > 90" }));
  await waitFor(() => expect(sent).toEqual(["7", "9"]));
});

it("names a deleted notification target that keeps a rule from switching and offers to edit it", async () => {
  const user = userEvent.setup();
  server.use(
    rules([RULE]),
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.put(apiUrl("/alert-rules/r1"), () =>
      HttpResponse.json(
        { code: "invalid_request", message: 'notification target "ops-mail" not found' },
        { status: 400 },
      ),
    ),
  );
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await screen.findByRole("switch", { name: "Turn on Node CPU % > 90" }));
  expect(
    await screen.findByText(
      "This rule's notification target ops-mail no longer exists, so it cannot be saved — edit the rule.",
    ),
  ).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Edit" }));
  expect(await screen.findByRole("dialog", { name: /cpu-hot/ })).toBeVisible();
});

it("keeps each rule busy on its own when two switches are flipped one after another", async () => {
  const user = userEvent.setup();
  const other: AlertRule = {
    ...RULE,
    id: "r2",
    name: "pool-full",
    spec: { ...RULE.spec, condition: { kind: "pool_usage", percent: 85 } },
  };
  const gates = new Map<string, () => void>();
  server.use(
    rules([RULE, other]),
    http.put(apiUrl("/alert-rules/:key"), async ({ params }) => {
      await new Promise<void>((done) => gates.set(String(params.key), done));
      return HttpResponse.json({ ...RULE, id: String(params.key), revision: 8 });
    }),
  );
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  const cpu = () => screen.getByRole("switch", { name: "Turn on Node CPU % > 90" });
  const pool = () => screen.getByRole("switch", { name: "Turn on Pool usage > 85 %" });
  await user.click(await screen.findByRole("switch", { name: "Turn on Node CPU % > 90" }));
  await user.click(pool());
  await waitFor(() => expect(gates.size).toBe(2));
  gates.get("r1")!();
  await waitFor(() => expect(cpu()).not.toHaveAttribute("aria-busy"));
  expect(pool()).toHaveAttribute("aria-busy", "true");
  gates.get("r2")!();
  await waitFor(() => expect(pool()).not.toHaveAttribute("aria-busy"));
});

it("offers the denied-connections condition only when every node observes flows (plan 89-8)", async () => {
  const sent: unknown[] = [];
  mockLists({ node: [FLOW_NODE] });
  server.use(
    rules([]),
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.post(apiUrl("/alert-rules"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(RULE, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await findEnabledButton("Create rule"));
  await screen.findByRole("dialog", { name: "Create alert rule" });
  await nameRule(user, "denied");
  let pop = await pickCondition(user, "Denied connections");
  await user.selectOptions(within(pop).getByLabelText("Verdict"), "would_deny");
  await fillIn(user, "Connections", "0", pop);
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  await create(user);
  // 만들기는 첫 문제의 패널(조건)을 열고 그 칸으로
  pop = await screen.findByRole("dialog", { name: "Condition" });
  expect(within(pop).getByLabelText("Connections")).toHaveAccessibleDescription(
    /Use 1–1,000,000\./,
  );
  await fillIn(user, "Connections", "10", pop);
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  await create(user);
  expect(await screen.findByText("Alert rule denied created.")).toBeInTheDocument();
  expect(sent).toMatchObject([
    {
      name: "denied",
      spec: {
        condition: { kind: "flow_denied", verdict: "would_deny", min: 10, within_secs: 300 },
      },
    },
  ]);
});

it("hides the denied-connections condition on a cluster with older nodes (plan 89-8)", async () => {
  mockLists({ node: [{ ...FLOW_NODE, status: { ...FLOW_NODE.status, features: [] } }] });
  server.use(
    rules([]),
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
  const user = userEvent.setup();
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  await user.click(await findEnabledButton("Create rule"));
  await screen.findByRole("dialog", { name: "Create alert rule" });
  const condition = await openPanel(user, "Condition");
  expect(within(condition).queryByRole("option", { name: /Denied connections/ })).toBeNull();
  expect(within(condition).getByRole("option", { name: /VM failed/i })).toBeInTheDocument();
});
