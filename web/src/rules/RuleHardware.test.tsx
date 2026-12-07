import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { subjectText, type AlertRule, type AlertSubject } from "@/alerts/alerts";
import { AlertsPage } from "@/alerts/AlertsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { NODE } from "@/test/fixtures";
import { mockLists, findEnabledButton, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

// 계획 82-6: 규칙 편집기의 하드웨어 묶음(카드 칸, 기능 없음 흐림, 평가 자리), 템플릿, 미리 채우기, 부품 경보 대상. 만들기 개편
// CX-7부터 규칙은 작성기 서랍 — 조건 종류는 "조건" 창의 묶음 목록, 빌더는 같은 창 안.

const HW = {
  ...NODE,
  status: { ...NODE.status, features: ["rule-builder", "hardware-health"] },
};
const OLD = { ...NODE, status: { ...NODE.status, features: ["rule-builder"] } };

function setup(nodes = [HW], items: AlertRule[] = []) {
  mockLists({ node: nodes });
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/alert-rules"), () => HttpResponse.json({ revision: 1, items })),
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.post(apiUrl("/alert-rules"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json({}, { status: 201 });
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
  await fillIn(user, "Name", "hw-rule", name);
  await user.click(within(name).getByRole("button", { name: "Apply" }));
  return openPanel(user, "Condition");
}

/** 조건 창의 종류 항목(하드웨어 묶음은 모든 노드가 하드웨어 감시를 알 때만 고를 수 있다) */
const kindOption = (dialog: HTMLElement, name: string) =>
  within(dialog).getByRole("option", { name: new RegExp(`^${name}`) });

/** 빌더 카드의 종류 고르기(`select`)의 묶음 */
const optgroup = (select: HTMLElement, prefix: string) =>
  [...select.querySelectorAll("optgroup")].find((g) => g.label.startsWith(prefix))!;

/** 하드웨어 종류를 고를 수 있을 때까지 기다렸다 고른다 */
async function pickHw(user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement, name: string) {
  await waitFor(() => expect(kindOption(dialog, name)).not.toHaveAttribute("aria-disabled"));
  await choose(user, dialog, name);
}

it("edits a single hardware condition on one card and saves it unwrapped", async () => {
  const sent = setup();
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  await pickHw(user, dialog, "Temperature");
  const card = await within(dialog).findByRole("group", { name: "Condition 1: Temperature" });
  // 단계 고르기(주의 이상·위험)
  const level = within(card).getByLabelText("Condition 1: Temperature level");
  expect(level).toHaveValue("critical");
  // 디스크: 단계 + 마모 %
  await user.selectOptions(
    within(card).getByLabelText("Condition 1: Temperature Condition type"),
    "hw_disk_failing",
  );
  const disk = within(dialog).getByRole("group", { name: "Condition 1: Disk failing" });
  expect(within(disk).getByLabelText("Condition 1: Disk failing level")).toHaveValue("warning");
  const wear = within(disk).getByLabelText("Condition 1: Disk failing Wear");
  expect(wear).toHaveValue("90");
  await user.clear(wear);
  await user.type(wear, "85");
  expect(within(dialog).getByText(/wear 85%|85% worn/)).toBeInTheDocument();
  await expectNoAxeViolations(dialog, { disable: ["region"] });
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({
    name: "hw-rule",
    spec: {
      condition: { kind: "hw_disk_failing", level: "warning", wear_percent: 85 },
      for_secs: 0,
    },
  });
});

it("shows memory, sensor and link fields on the cards", async () => {
  setup();
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  await pickHw(user, dialog, "Memory errors");
  const card = await within(dialog).findByRole("group", { name: "Condition 1: Memory errors" });
  expect(within(card).getByLabelText("Condition 1: Memory errors Corrected ECC")).toHaveValue("10");
  await user.selectOptions(
    within(card).getByLabelText("Condition 1: Memory errors Condition type"),
    "hw_sensor",
  );
  const sensor = within(dialog).getByRole("group", { name: "Condition 1: Other sensors" });
  const kinds = within(sensor).getByRole("group", {
    name: "Condition 1: Other sensors sensor kinds",
  });
  expect(within(kinds).getByRole("checkbox", { name: "Voltage" })).toBeChecked();
  await user.click(within(kinds).getByRole("checkbox", { name: "Chassis" }));
  expect(within(dialog).getByText(/a sensor \(Voltage\/Chassis\) is critical/)).toBeInTheDocument();
  // 간단 폼이 고치는 조건으로 바꾸면 간단 폼으로 돌아간다.
  await user.selectOptions(
    within(sensor).getByLabelText("Condition 1: Other sensors Condition type"),
    "node_link_down",
  );
  expect(await within(dialog).findByLabelText("Ports to watch")).toBeInTheDocument();
  // 링크 끊김 카드: "속도가 낮아져도"(묶음 안)
  await user.click(within(dialog).getByRole("button", { name: "Add condition" }));
  const link = await within(dialog).findByRole("group", { name: /^Condition 1: / });
  await user.click(within(link).getByRole("checkbox", { name: "Also when slower" }));
  expect(within(dialog).getByText(/goes down or slows down/)).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Expression" }));
  expect(within(dialog).getByLabelText("Condition expression")).toHaveValue(
    "node_link_down(role=uplink, speed_drop=true) and node.mem_percent > 90",
  );
});

it("dims the hardware group until every node is upgraded", async () => {
  setup([HW, { ...OLD, id: "n2", name: "node-b" }]);
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  await waitFor(() =>
    expect(within(dialog).getByRole("button", { name: "Add condition" })).toBeEnabled(),
  );
  const group = within(dialog).getByRole("group", { name: "Hardware" });
  const temperature = within(group).getByRole("option", { name: /^Temperature/ });
  expect(temperature).toHaveAttribute("aria-disabled", "true");
  expect(temperature).toHaveTextContent("Available after every node is upgraded");
  // 고를 수 없다(창도 그대로)
  await user.click(temperature);
  expect(within(dialog).queryByRole("group", { name: /^Condition 1/ })).toBeNull();
  // 빌더 카드의 종류 고르기도 같은 묶음이 흐리다(지표 temp_max도)
  await user.click(within(dialog).getByRole("button", { name: "Add condition" }));
  const card = await within(dialog).findByRole("group", { name: "Condition 2: Node metric" });
  expect(
    optgroup(within(card).getByLabelText("Condition 2: Node metric Condition type"), "Hardware")
      .disabled,
  ).toBe(true);
  const metric = within(card).getByLabelText("Metric") as HTMLSelectElement;
  expect([...metric.options].find((o) => o.value === "temp_max")!.disabled).toBe(true);
});

it("dims leaves that would mix evaluation places", async () => {
  setup();
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  const add = within(dialog).getByRole("button", { name: "Add condition" });
  await waitFor(() => expect(add).toBeEnabled());
  await user.click(add);
  const second = await within(dialog).findByRole("group", { name: "Condition 2: Node metric" });
  const kindOf = (name: string) =>
    within(dialog).getByLabelText(`${name} Condition type`) as HTMLSelectElement;
  const option = (select: HTMLSelectElement, value: string) =>
    [...select.options].find((o) => o.value === value)!;
  // 노드 지표 옆: 하드웨어(either)는 되고 노드 전원 꺼짐(리더)은 흐림
  const kind2 = kindOf("Condition 2: Node metric");
  expect(option(kind2, "hw_psu_failed").disabled).toBe(false);
  expect(option(kind2, "node_power_off").disabled).toBe(true);
  // 하드웨어 + 노드 오프라인(리더)도 된다
  await user.selectOptions(kind2, "hw_fan_failed");
  const kind1 = kindOf("Condition 1: Node metric");
  await user.selectOptions(kind1, "node_offline");
  expect(within(dialog).getByText("Leader evaluates")).toBeInTheDocument();
  expect(option(kindOf("Condition 2: Fan failed"), "node_power_off").disabled).toBe(false);
  expect(second).toBeInTheDocument();
});

it("fills the tree from the hardware-critical template", async () => {
  setup();
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  const tpl = within(dialog).getByRole("button", { name: "Templates" });
  await waitFor(() => expect(tpl).toBeEnabled());
  await user.click(tpl);
  await user.click(await screen.findByRole("menuitem", { name: /Hardware critical/ }));
  const root = await within(dialog).findByRole("region", { name: "Or group" });
  expect(within(root).getAllByRole("group", { name: /^Condition \d/ })).toHaveLength(3);
  const words = within(dialog).getByRole("region", { name: "In words" });
  expect(words).toHaveTextContent("power supply redundancy is lost, or");
  expect(words).toHaveTextContent("a fan fails, or");
  expect(words).toHaveTextContent("a temperature is critical");
  await expectNoAxeViolations(dialog, { disable: ["region"] });
});

it("opens a prefilled new rule from /alerts/rules/-new", async () => {
  setup();
  const user = userEvent.setup();
  const when = encodeURIComponent("hw.sensor(kinds=[voltage], level=critical)");
  renderPage(<AlertsPage />, {
    path: "/alerts/rules/-new",
    url: `/alerts/rules/-new?when=${when}&nodes=node-a&name=node-a-voltage`,
  });
  const sheet = await screen.findByRole("dialog", { name: "Create alert rule" });
  expect(within(sheet).getByRole("button", { name: /^Name: node-a-voltage/ })).toBeVisible();
  expect(within(sheet).getByRole("button", { name: /^Watch: node-a/ })).toBeVisible();
  const dialog = await openPanel(user, "Condition");
  const card = await within(dialog).findByRole("group", { name: "Condition 1: Other sensors" });
  expect(within(card).getByRole("checkbox", { name: "Voltage" })).toBeChecked();
  expect(within(card).getByRole("checkbox", { name: "Chassis" })).not.toBeChecked();
  await expectNoAxeViolations(sheet, { disable: ["region"] });
});

it("opens an empty editor with an error when the prefilled expression is wrong", async () => {
  setup();
  renderPage(<AlertsPage />, {
    path: "/alerts/rules/-new",
    url: `/alerts/rules/-new?when=${encodeURIComponent("hw.psu")}&name=x`,
  });
  const sheet = await screen.findByRole("dialog", { name: "Create alert rule" });
  expect(await screen.findByText(/Couldn't read the condition/)).toHaveTextContent(
    'unknown condition "hw.psu"',
  );
  expect(within(sheet).getByRole("button", { name: /^Name: x/ })).toBeVisible();
  const dialog = await openPanel(userEvent.setup(), "Condition");
  expect(within(dialog).queryByRole("group", { name: /^Condition 1/ })).not.toBeInTheDocument();
});

it("shows single hardware rules in the list and part alerts as node/part", async () => {
  setup(
    [HW],
    [
      {
        id: "r1",
        name: "default-hw-disk-failing",
        revision: 1,
        labels: { "orbivisor.io/default": "" },
        spec: {
          enabled: true,
          condition: { kind: "hw_disk_failing", level: "warning", wear_percent: 90 },
          for_secs: 0,
          severity: "warning",
          targets: [],
          repeat_secs: 14_400,
          send_resolved: true,
        },
        status: {},
      } as unknown as AlertRule,
    ],
  );
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=rules" });
  expect(await screen.findByText("Disk failing (warning or worse · wear 90%)")).toBeInTheDocument();
  const subject = { kind: "node", id: "n1", name: "node-a", component: "PSU2" };
  expect(subjectText(subject as AlertSubject)).toBe("node-a/PSU2");
  expect(subjectText({ ...subject, port: "eno1" } as AlertSubject)).toBe("node-a/eno1");
});

it("shows only the rule duration for a single card and keeps it through the expression", async () => {
  const sent = setup();
  const user = userEvent.setup();
  let dialog = await openCreate(user);
  await pickHw(user, dialog, "Temperature");
  const card = await within(dialog).findByRole("group", { name: "Condition 1: Temperature" });
  // 카드 하나: 카드의 지속 시간 칸은 없고 규칙 칸 하나만(심각도·지속 패널)
  expect(within(card).queryByLabelText("Condition 1: Temperature Duration")).toBeNull();
  await user.keyboard("{Escape}");
  let timing = await openPanel(user, "Severity and duration");
  await fillIn(user, "For (seconds)", "300", timing);
  await user.click(within(timing).getByRole("button", { name: "Apply" }));
  dialog = await openPanel(user, "Condition");
  // 블록 → 식 → 블록 → 식: 같은 규칙
  await user.click(within(dialog).getByRole("button", { name: "Expression" }));
  const text = (within(dialog).getByLabelText("Condition expression") as HTMLTextAreaElement).value;
  expect(text).toMatch(/for 5m$/);
  await user.click(within(dialog).getByRole("button", { name: "Blocks" }));
  const again = await within(dialog).findByRole("group", { name: "Condition 1: Temperature" });
  expect(within(again).queryByLabelText("Condition 1: Temperature Duration")).toBeNull();
  await user.click(within(dialog).getByRole("button", { name: "Expression" }));
  expect(within(dialog).getByLabelText("Condition expression")).toHaveValue(text);
  await user.keyboard("{Escape}");
  // 식 보기에서는 지속 시간을 식이 든다(규칙 칸 없음)
  timing = await openPanel(user, "Severity and duration");
  expect(within(timing).queryByLabelText("For (seconds)")).toBeNull();
  await user.keyboard("{Escape}");
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({
    spec: { condition: { kind: "hw_temperature", level: "critical" }, for_secs: 300 },
  });
});

it("hides the time window and the rule duration for a single event card", async () => {
  const sent = setup();
  const user = userEvent.setup();
  let dialog = await openCreate(user);
  await pickHw(user, dialog, "Hardware event");
  const card = await within(dialog).findByRole("group", { name: "Condition 1: Hardware event" });
  expect(within(card).queryByLabelText("Condition 1: Hardware event Time window")).toBeNull();
  const forField = async () => {
    await user.keyboard("{Escape}");
    const timing = await openPanel(user, "Severity and duration");
    const found = within(timing).queryByLabelText("For (seconds)");
    await user.keyboard("{Escape}");
    return found;
  };
  expect(await forField()).toBeNull();
  // 카드가 둘이면 다시 보인다(묶음 안의 이벤트는 "지난 N 안에")
  dialog = await openPanel(user, "Condition");
  await user.click(
    within(dialog).getByRole("button", { name: "Add a condition to the And group" }),
  );
  expect(
    await within(dialog).findByLabelText("Condition 1: Hardware event Time window"),
  ).toBeInTheDocument();
  expect(await forField()).not.toBeNull();
  dialog = await openPanel(user, "Condition");
  await user.click(within(dialog).getByRole("button", { name: /^Remove Condition 2/ }));
  expect(await forField()).toBeNull();
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({ spec: { condition: { kind: "hw_event" }, for_secs: 0 } });
});

it("asks for a condition instead of evaluating an empty group", async () => {
  setup();
  let asked = 0;
  server.use(
    http.post(apiUrl("/alert-rules/-preview"), () => {
      asked += 1;
      return HttpResponse.json({}, { status: 500 });
    }),
  );
  const user = userEvent.setup();
  const dialog = await openCreate(user);
  // 간단 모드의 rail도 묻는다 — 빌더로 간 뒤의 물음만 센다
  asked = 0;
  await pickHw(user, dialog, "Fan failed");
  asked = 0;
  await user.click(
    await within(dialog).findByRole("button", { name: "Remove Condition 1: Fan failed" }),
  );
  const preview = within(dialog).getByRole("region", { name: "Evaluate now" });
  expect(within(preview).getByText("Add a condition to evaluate.")).toBeInTheDocument();
  expect(within(preview).getByRole("button", { name: "Evaluate now" })).toBeDisabled();
  expect(asked).toBe(0);
});
