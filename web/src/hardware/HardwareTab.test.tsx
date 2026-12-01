// 계획 82-6 노드 상세 "하드웨어" 탭: 부품 묶음·PSU 띠·무시·SMART·ECC·원천 줄·이벤트·경보 만들기 주소·기능 없음 안내·폴링은 탭이 열려
// 있고 문서가 보일 때만.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { pollInterval } from "@/hardware/model";
import { NodeDetailPage } from "@/nodes/NodeDetailPage";
import { expectNoAxeViolations } from "@/test/axe";
import { history, NODE, NODE_FIELDS } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const NOW = Math.floor(Date.now() / 1000);
const NODE_HW = {
  ...NODE,
  status: { ...NODE.status, features: ["hardware-health"] },
};

/** PSU 하나 빠짐·디스크 마모·무시한 PSU 슬롯·ECC 정정 */
export const HW_INFO = {
  node: "node-a",
  hardware: {
    overall: "critical",
    sources: [
      { kind: "hwmon", state: "ok" },
      { kind: "edac", state: "ok" },
      { kind: "smart", state: "ok" },
      { kind: "ipmi", state: "unavailable" },
      { kind: "redfish", state: "ok" },
    ],
    components: [
      { kind: "psu", id: "PSU2", health: "critical", reason: "no input power", source: "redfish" },
      {
        kind: "disk",
        id: "nvme0n1",
        health: "warning",
        reason: "wear 93 %",
        source: "smart",
        wear_percent: 93,
      },
      { kind: "psu", id: "PSU1", health: "ok", source: "redfish" },
      { kind: "psu", id: "PSU3", health: "ok", reason: "ignored", source: "redfish" },
    ],
    psu_redundancy: "lost",
    memory: { corrected_total: 40, uncorrected_total: 0, corrected_1h: 3 },
    bmc: { reachable: true, kind: "redfish", since: NOW - 3600 },
  },
  live: {
    at: NOW,
    sources: [
      { kind: "hwmon", state: "ok", read_at: NOW - 3 },
      { kind: "edac", state: "ok", read_at: NOW - 30 },
      { kind: "smart", state: "ok", read_at: NOW - 600 },
      { kind: "ipmi", state: "unavailable" },
      { kind: "redfish", state: "ok", read_at: NOW - 12 },
    ],
    readings: [
      {
        kind: "disk",
        id: "nvme0n1",
        health: "warning",
        reason: "wear 93 %",
        source: "smart",
        smart: { wear_percent: 93, temperature_c: 41, passed: true, protocol: "nvme" },
      },
      { kind: "fan", id: "Fan1", health: "ok", source: "redfish", value: 5400, unit: "rpm" },
      {
        kind: "memory",
        id: "DIMM_A1",
        health: "warning",
        reason: "corrected errors",
        source: "edac",
      },
      { kind: "psu", id: "PSU1", health: "ok", source: "redfish", value: 240, unit: "watts" },
      { kind: "psu", id: "PSU2", health: "critical", reason: "no input power", source: "redfish" },
      { kind: "psu", id: "PSU3", health: "ok", reason: "ignored", source: "redfish" },
      {
        kind: "temperature",
        id: "CPU1 Temp",
        health: "ok",
        source: "hwmon",
        value: 47.4,
        unit: "celsius",
      },
      { kind: "voltage", id: "12V", health: "ok", source: "redfish", value: 12.054, unit: "volts" },
    ],
    events: [
      { at: NOW - 120, level: "critical", source: "redfish", text: "Power supply PSU2 lost input" },
    ],
  },
};

function mockHardware(info: object = HW_INFO) {
  const asked: string[] = [];
  server.use(
    http.get(apiUrl("/nodes/:key/hardware"), ({ params }) => {
      asked.push(String(params.key));
      return HttpResponse.json(info);
    }),
    http.get(apiUrl("/nodes/:key/metrics/history"), () => HttpResponse.json(history(NODE_FIELDS))),
  );
  return asked;
}

const at = { path: "/nodes/:name", url: "/nodes/node-a?tab=hardware" };

it("shows parts in groups with the PSU band, SMART, ECC, ignored parts, sources and events", async () => {
  mockLists({ node: [NODE_HW], vm: [] });
  mockHardware();
  const { container } = renderPage(<NodeDetailPage />, at);
  const tab = await screen.findByRole("region", { name: "Hardware health" });
  expect(await within(tab).findByText("Overall")).toBeInTheDocument();
  // 원천 줄: BMC Redfish만 몇 초 전, IPMI 없음
  const sources = within(tab).getByRole("list", { name: "Sources" });
  expect(sources).toHaveTextContent(/hwmon.*EDAC.*SMART.*IPMInone.*BMC Redfish/);
  expect(within(sources).getAllByLabelText("read")).toHaveLength(4);
  expect(sources).toHaveTextContent(/BMC Redfish1[2-9] sec\. ago/);
  // 묶음 차례: 전원 → 팬 → 온도 → 전압 → 메모리 → 디스크
  const groups = within(tab)
    .getAllByRole("heading", { level: 3 })
    .map((h) => h.textContent);
  expect(groups).toEqual([
    "Power",
    "Fans",
    "Temperature",
    "Voltage",
    "Memory",
    "Disks",
    "Recent hardware events",
  ]);
  const power = within(tab).getByRole("region", { name: "Power" });
  // 무시한 PSU3는 세지 않는다: 2개 중 1개 정상 · 이중화 상실
  expect(power.querySelector("[data-psu-band]")).toHaveTextContent("1 of 2 OK·redundancy lost");
  const psu2 = power.querySelector('[data-part="PSU2"]')!;
  expect(psu2).toHaveTextContent("PSU2Critical—");
  expect(psu2).toHaveTextContent("no input power");
  expect(power.querySelector('[data-part="PSU1"]')).toHaveTextContent("240 W");
  const psu3 = power.querySelector('[data-part="PSU3"]')!;
  expect(psu3).toHaveAttribute("data-ignored");
  expect(psu3).toHaveClass("opacity-60");
  expect(psu3).toHaveTextContent("Ignored");
  // 나쁜 것 먼저, 무시한 것 맨 뒤
  expect(
    [...power.querySelectorAll("[data-part]")].map((e) => e.getAttribute("data-part")),
  ).toEqual(["PSU2", "PSU1", "PSU3"]);
  // 값: 단위
  expect(tab.querySelector('[data-part="CPU1 Temp"]')).toHaveTextContent("47 °C");
  expect(tab.querySelector('[data-part="12V"]')).toHaveTextContent("12.05 V");
  expect(tab.querySelector('[data-part="Fan1"]')).toHaveTextContent("5400 RPM");
  // 메모리 ECC, 디스크 SMART 요약
  expect(tab.querySelector("[data-ecc]")).toHaveTextContent(
    "ECC corrected in 1 h: 3 · uncorrectable total: 0",
  );
  expect(tab.querySelector('[data-part="nvme0n1"]')).toHaveTextContent(
    "wear 93% · 41°C · SMART passed",
  );
  // 이 부품 경보 만들기 → 규칙 편집기(약속 문서의 주소)
  expect(
    within(power).getByRole("link", { name: "Create an alert for part PSU2" }),
  ).toHaveAttribute(
    "href",
    "/alerts/rules/-new?when=hw.psu_failed&nodes=node-a&name=hw-node-a-psu2",
  );
  expect(
    within(tab).getByRole("link", { name: "Create an alert for part CPU1 Temp" }),
  ).toHaveAttribute(
    "href",
    `/alerts/rules/-new?when=${encodeURIComponent("hw.temperature(level=critical)")}&nodes=node-a&name=hw-node-a-cpu1-temp`,
  );
  // 이벤트
  const events = within(tab).getByRole("region", { name: "Recent hardware events" });
  expect(events).toHaveTextContent("Power supply PSU2 lost input");
  expect(events).toHaveTextContent("Critical");
  await expectNoAxeViolations(container);
});

it("says when a node does not know hardware-health and does not ask", async () => {
  mockLists({ node: [NODE_HW, { ...NODE, id: "n2", name: "node-b" }], vm: [] });
  const asked = mockHardware();
  renderPage(<NodeDetailPage />, at);
  expect(
    await screen.findByText(
      "Available after every node is upgraded. Nodes still on an older version: node-b",
    ),
  ).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "BMC settings" })).not.toBeInTheDocument();
  expect(asked).toEqual([]);
});

it("polls only while the hardware tab is open and the page is visible", async () => {
  mockLists({ node: [NODE_HW], vm: [] });
  const asked = mockHardware();
  const { queryClient } = renderPage(<NodeDetailPage />, {
    path: "/nodes/:name",
    url: "/nodes/node-a",
  });
  await screen.findByRole("tab", { name: "Hardware" });
  // 지표 탭에서는 묻지 않는다.
  expect(asked).toEqual([]);
  await userEvent.click(screen.getByRole("tab", { name: "Hardware" }));
  await screen.findByRole("region", { name: "Power" });
  expect(asked).toEqual(["n1"]);
  const observer = queryClient.getQueryCache().find({ queryKey: ["node-hardware", "n1"] })!
    .observers[0]!;
  expect(observer.options.refetchInterval).toBe(pollInterval);
  expect(observer.options.refetchIntervalInBackground).toBe(false);
  expect(pollInterval()).toBe(10_000);
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  expect(pollInterval()).toBe(false);
  hidden.mockRestore();
  // 다른 탭으로 가면 조각이 사라져 폴링도 멈춘다.
  await userEvent.click(screen.getByRole("tab", { name: "VMs" }));
  await waitFor(() =>
    expect(
      queryClient.getQueryCache().find({ queryKey: ["node-hardware", "n1"] })!.observers,
    ).toHaveLength(0),
  );
});

it("shows the last state when the node cannot be asked, and the truncation note", async () => {
  mockLists({ node: [NODE_HW], vm: [] });
  mockHardware({
    node: "node-a",
    hardware: { ...HW_INFO.hardware, truncated: true },
    live_missing: "offline",
  });
  renderPage(<NodeDetailPage />, at);
  expect(
    await screen.findByText(
      "The node is offline, so live values are missing. Showing the last reported state.",
    ),
  ).toBeInTheDocument();
  expect(
    screen.getByText("More than 128 parts: only the worst 128 are shown."),
  ).toBeInTheDocument();
  // 값은 없고 단계만(요약의 부품)
  const power = screen.getByRole("region", { name: "Power" });
  expect(power.querySelector('[data-part="PSU1"]')).toHaveTextContent("PSU1OK—");
  expect(screen.queryByRole("region", { name: "Recent hardware events" })).not.toBeInTheDocument();
});

it("tells a witness has no hardware watch", async () => {
  mockLists({ node: [{ ...NODE_HW, spec: { ...NODE_HW.spec, witness: true } }], vm: [] });
  const asked = mockHardware();
  renderPage(<NodeDetailPage />, at);
  expect(await screen.findByText("Witness nodes do not watch hardware.")).toBeInTheDocument();
  expect(asked).toEqual([]);
});
