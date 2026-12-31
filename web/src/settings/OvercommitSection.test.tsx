import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { SettingsPage } from "@/settings/SettingsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { OC_NODE_A, OC_NODE_B, PREVIEW } from "@/test/overcommit";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const SETTINGS = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 3,
  labels: {},
  spec: { updates: { channel: "stable" } },
  status: {},
};

const ON = {
  ...SETTINGS,
  spec: { ...SETTINGS.spec, overcommit: { cpu_pct: 400, memory_pct: 100 } },
};

const EMPTY_CAPACITY = {
  nodes: [],
  shared_pools: [],
  totals: {
    nodes: 0,
    cpu: {
      threads: 0,
      reserved: 0,
      dedicated_total: 0,
      dedicated_used: 0,
      vcpus_allocated: 0,
      vcpus_running: 0,
      vcpus_shared: 0,
    },
    memory: { total_mib: 0, reserved_mib: 0, allocated_mib: 0 },
    storage: { total_bytes: 0, used_bytes: 0, provisioned_bytes: 0, volumes: 0 },
  },
};

interface Sent {
  patches: unknown[];
  previews: unknown[];
}

function setup({
  settings = SETTINGS as object,
  suggested = false,
  nodes = [OC_NODE_A, OC_NODE_B],
}: { settings?: object; suggested?: boolean; nodes?: object[] } = {}): Sent {
  const sent: Sent = { patches: [], previews: [] };
  mockLists({ node: nodes });
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/settings"), () => HttpResponse.json(settings)),
    http.get(apiUrl("/capacity"), () =>
      HttpResponse.json({ ...EMPTY_CAPACITY, ...(suggested && { overcommit_suggested: true }) }),
    ),
    http.post(apiUrl("/overcommit/preview"), async ({ request }) => {
      sent.previews.push(await request.json());
      return HttpResponse.json(PREVIEW);
    }),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = await request.json();
      sent.patches.push(body);
      return HttpResponse.json({ ...settings, revision: 4 });
    }),
  );
  return sent;
}

const card = () => screen.findByRole("region", { name: "Overcommit (allocation ratios)" });
const bar = () => screen.getByRole("region", { name: "Save changes" });
const saveAll = () => userEvent.click(within(bar()).getByRole("button", { name: "Save" }));

it("suggests the recommended values on an upgraded cluster and previews them in the save bar", async () => {
  const sent = setup({ suggested: true });
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  const oc = await card();
  expect(within(oc).getByText("Off — no limit")).toBeInTheDocument();
  await userEvent.click(within(oc).getByRole("button", { name: "Fill in recommended values" }));
  expect(within(oc).getByRole("switch", { name: "Allocation limit" })).toBeChecked();
  expect(bar()).toHaveTextContent("1 change — Allocation limit");
  // 미리 보기(쓰지 않음): 지금은 한도 없음 → 64, 바로 넘치는 노드, 더는 켤 수 없는 VM과 볼 수 없는 수, HA 전 → 후
  const preview = await within(bar()).findByText(/Allocatable vCPUs no limit → 64/);
  expect(preview).toHaveTextContent("memory no limit → 32 GiB · HA N+1 met → short");
  expect(within(bar()).getByText(/node-b \(vCPU 40 \/ 32\) immediately over/)).toBeInTheDocument();
  expect(bar()).toHaveTextContent(
    "Stopped VMs that could no longer start: big-db · 2 VMs you cannot see could not start either",
  );
  expect(sent.previews).toEqual([{ cpu_pct: 400, memory_pct: 100 }]);
  await expectNoAxeViolations(oc);
  await saveAll();
  expect(await screen.findByText("Settings saved.")).toBeInTheDocument();
  expect(sent.patches).toEqual([{ overcommit: { cpu_pct: 400, memory_pct: 100 } }]);
});

it("keeps the suggestion dismissed for this user", async () => {
  setup({ suggested: true });
  const { unmount } = renderPage(<SettingsPage />, { path: "/settings/resources" });
  const oc = await card();
  await userEvent.click(within(oc).getByRole("button", { name: "Dismiss" }));
  expect(within(oc).queryByText(/The overcommit limit is off/)).not.toBeInTheDocument();
  expect(window.localStorage.getItem(`opl.${ADMIN.user}.overcommit.nudge`)).toBe("dismissed");
  unmount();
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  const again = await card();
  expect(within(again).getByText("Off — no limit")).toBeInTheDocument();
  expect(within(again).queryByText(/The overcommit limit is off/)).not.toBeInTheDocument();
});

it("does not save ratios out of range", async () => {
  const sent = setup({ settings: ON });
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  const oc = await card();
  expect(within(oc).getByText("×4.0")).toBeInTheDocument();
  await userEvent.click(within(oc).getByRole("button", { name: /Change CPU ratio/i }));
  const cpu = within(oc).getByRole("spinbutton", { name: "CPU ratio" });
  expect(cpu).toHaveAttribute("min", "1");
  expect(cpu).toHaveAttribute("max", "16");
  expect(cpu).toHaveAttribute("step", "0.5");
  await userEvent.clear(cpu);
  await userEvent.type(cpu, "20");
  expect(bar()).toHaveTextContent("1 change — CPU ratio");
  await saveAll();
  expect(
    within(oc).getByText("Enter a number from 1.0 to 16.0 (up to two decimals)."),
  ).toBeVisible();
  expect(within(bar()).getByRole("alert")).toHaveTextContent(/Overcommit/);
  // 범위 밖이면 미리 보지도 않는다
  expect(sent.previews).toEqual([]);
  await userEvent.click(within(oc).getByRole("button", { name: /Change memory ratio/i }));
  const memory = within(oc).getByRole("spinbutton", { name: "Memory ratio" });
  expect(memory).toHaveAttribute("min", "0.5");
  expect(memory).toHaveAttribute("max", "1.5");
  expect(memory).toHaveAttribute("step", "0.1");
  await userEvent.clear(cpu);
  await userEvent.type(cpu, "8.5");
  await within(bar()).findByText(/Allocatable vCPUs/);
  // 입력이 멈춘 뒤 한 번만 묻는다 — 치는 중의 "8"은 보내지 않는다
  expect(sent.previews).toEqual([{ cpu_pct: 850, memory_pct: 100 }]);
  await saveAll();
  // 바뀐 값만 보낸다
  await vi.waitFor(() => expect(sent.patches).toEqual([{ overcommit: { cpu_pct: 850 } }]));
});

it("needs the memory risk acknowledged above ×1.0", async () => {
  const sent = setup({ settings: ON });
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  const oc = await card();
  await userEvent.click(within(oc).getByRole("button", { name: /Change memory ratio/i }));
  const memory = within(oc).getByRole("spinbutton", { name: "Memory ratio" });
  await userEvent.clear(memory);
  await userEvent.type(memory, "1.3");
  const risk = within(oc).getByText(/Memory reclaim takes back only/);
  expect(risk).toBeVisible();
  await saveAll();
  expect(within(oc).getByRole("alert")).toHaveTextContent(
    "Memory above ×1.0 needs the risk acknowledged before saving.",
  );
  expect(sent.patches).toEqual([]);
  await userEvent.click(
    within(oc).getByRole("checkbox", { name: "I understand the risk and apply it (up to ×1.3)" }),
  );
  await expectNoAxeViolations(oc);
  await saveAll();
  await vi.waitFor(() =>
    expect(sent.patches).toEqual([
      { overcommit: { memory_pct: 130 }, acknowledge_memory_risk: true },
    ]),
  );
});

// 리뷰 M4: 확인한 뒤 메모리 배율을 바꾸면 확인을 다시 받는다(앞 확인은 그 값의 것이 아니다).
it("asks for the memory risk again after the memory ratio changes", async () => {
  const sent = setup({ settings: ON });
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  const oc = await card();
  await userEvent.click(within(oc).getByRole("button", { name: /Change memory ratio/i }));
  const memory = within(oc).getByRole("spinbutton", { name: "Memory ratio" });
  await userEvent.clear(memory);
  await userEvent.type(memory, "1.2");
  await userEvent.click(
    within(oc).getByRole("checkbox", { name: "I understand the risk and apply it (up to ×1.2)" }),
  );
  await userEvent.clear(memory);
  await userEvent.type(memory, "1.5");
  expect(
    within(oc).getByRole("checkbox", { name: "I understand the risk and apply it (up to ×1.5)" }),
  ).not.toBeChecked();
  await saveAll();
  expect(within(oc).getByRole("alert")).toHaveTextContent(
    "Memory above ×1.0 needs the risk acknowledged before saving.",
  );
  expect(sent.patches).toEqual([]);
});

// 리뷰 M3: 지운 노드에 남은 덮어쓰기(×1.5)는 위험 확인을 요구하지 않는다(서버도 걷어 낸다).
it("ignores overrides of nodes that are gone", async () => {
  const sent = setup({
    settings: {
      ...ON,
      spec: {
        ...ON.spec,
        overcommit: { cpu_pct: 400, memory_pct: 100, nodes: { gone: { memory_pct: 150 } } },
      },
    },
  });
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  const oc = await card();
  await userEvent.click(within(oc).getByRole("button", { name: /Change CPU ratio/i }));
  const cpu = within(oc).getByRole("spinbutton", { name: "CPU ratio" });
  await userEvent.clear(cpu);
  await userEvent.type(cpu, "8");
  expect(within(oc).queryByRole("checkbox")).not.toBeInTheDocument();
  await saveAll();
  await vi.waitFor(() => expect(sent.patches).toEqual([{ overcommit: { cpu_pct: 800 } }]));
});

it("shows who acknowledged the memory risk and when", async () => {
  const at = Date.UTC(2026, 11, 3, 1, 2, 3) / 1000;
  setup({
    settings: {
      ...ON,
      spec: {
        ...ON.spec,
        overcommit: {
          cpu_pct: 400,
          memory_pct: 130,
          memory_ack: { by: "alice", at, max_pct: 130 },
          nodes: { n2: { cpu_pct: 800 } },
        },
      },
    },
  });
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  const oc = await card();
  expect(within(oc).getByText("Acknowledged by alice up to ×1.3")).toBeInTheDocument();
  // 절대 시각(해 포함)
  expect(within(oc).getByText(/^2026-12-03 /)).toBeInTheDocument();
  expect(within(oc).queryByRole("checkbox")).not.toBeInTheDocument();
  // 노드별 배율: 노드 상세로 가는 링크
  expect(within(oc).getByRole("link", { name: "node-b" })).toHaveAttribute("href", "/nodes/node-b");
  expect(within(oc).getByText("CPU ×8.0 · memory cluster value")).toBeInTheDocument();
});

it("explains that turning it off returns to no limit", async () => {
  const sent = setup({ settings: ON });
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  const oc = await card();
  await userEvent.click(within(oc).getByRole("switch", { name: "Allocation limit" }));
  expect(within(oc).getByText(/Turning it off returns to "no limit"/)).toBeInTheDocument();
  expect(bar()).toHaveTextContent(/Turning it off returns to "no limit"/);
  expect(within(oc).queryByRole("button", { name: /Change CPU ratio/i })).not.toBeInTheDocument();
  await saveAll();
  await vi.waitFor(() => expect(sent.patches).toEqual([{ overcommit: null }]));
  expect(sent.previews).toEqual([]);
});

it("hides the card until every node knows overcommit", async () => {
  setup({ settings: ON, nodes: [OC_NODE_A, { ...NODE, id: "n2", name: "node-b" }] });
  renderPage(<SettingsPage />, { path: "/settings/resources" });
  expect(await screen.findByRole("region", { name: "CPU & compatibility" })).toBeInTheDocument();
  expect(
    screen.queryByRole("region", { name: "Overcommit (allocation ratios)" }),
  ).not.toBeInTheDocument();
});
