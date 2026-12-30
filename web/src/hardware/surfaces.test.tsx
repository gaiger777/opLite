// 계획 82-6 하드웨어의 다른 자리: 모델(경보 식·이름·값 글·PSU), 대시보드 칩, 지도 카드의 작은 표·화면 읽기 이름, 물리 관계 포트의
// 초당 오류·"속도 낮아짐"(노드가 기억한 속도 — 인터페이스 대화상자와 사슬도).
import { render, screen, waitFor, within } from "@testing-library/react";
import { TooltipProvider } from "@/components/ui/tooltip";

import type { Node } from "@/api/types";
import { layoutCluster } from "@/clusterMap/layout";
import { mapLabels } from "@/clusterMap/labels";
import { NodeCard } from "@/clusterMap/MapCard";
import { toModel } from "@/clusterMap/model";
import { ChainDiagram } from "@/dashboard/ChainDiagram";
import { HardwareChip } from "@/hardware/HardwareChip";
import {
  alertExpr,
  type HwStatus,
  psuState,
  readingText,
  ruleLink,
  ruleName,
} from "@/hardware/model";
import i18n from "@/i18n";
import { NodeInterfacesDialog } from "@/nodes/NodeInterfacesDialog";
import { knownSpeeds, portRates, shortSpeed, speedDrop } from "@/physical/portHealth";
import { buildChain } from "@/physical/chain";
import { expectNoAxeViolations } from "@/test/axe";
import { mapNode } from "@/test/clusterMap";
import { NODE } from "@/test/fixtures";
import { NODE_A, RAILS } from "@/test/physical";
import { mockLists, renderPage } from "@/test/render";

const BAD: HwStatus = {
  overall: "critical",
  sources: [{ kind: "redfish", state: "ok" }],
  components: [
    { kind: "psu", id: "PSU2", health: "critical", reason: "no input power", source: "redfish" },
    { kind: "fan", id: "Fan3", health: "warning", source: "redfish" },
    { kind: "fan", id: "Fan4", health: "warning", source: "redfish" },
    { kind: "fan", id: "Fan5", health: "warning", source: "redfish" },
    { kind: "psu", id: "PSU3", health: "ok", reason: "ignored", source: "redfish" },
  ],
};

it("maps parts to alert expressions and safe rule names", () => {
  expect(alertExpr("psu")).toBe("hw.psu_failed");
  expect(alertExpr("disk")).toBe("hw.disk_failing(level=warning, wear_percent=90)");
  expect(alertExpr("voltage")).toBe("hw.sensor(kinds=[voltage], level=critical)");
  expect(alertExpr("bmc")).toBe("hw.bmc_unreachable");
  expect(ruleName("svc01", "coretemp Package id 0")).toBe("hw-svc01-coretemp-package-id-0");
  expect(ruleName("n1", "--DIMM_A1--")).toBe("hw-n1-dimm-a1");
  expect(ruleName("n".repeat(40), "x".repeat(40))).toMatch(/^hw-n+-x+$/);
  expect(ruleName("n".repeat(40), "x".repeat(40)).length).toBeLessThanOrEqual(63);
  expect(ruleLink("svc01", { kind: "memory", id: "DIMM_A1" })).toBe(
    "/alerts/rules/-new?when=hw.memory_errors(corrected_per_hour%3D10)&nodes=svc01&name=hw-svc01-dimm-a1",
  );
  expect(readingText({ value: 47.6, unit: "celsius" })).toBe("48 °C");
  expect(readingText({ value: 1.5, unit: "amps" })).toBe("1.5 A");
  expect(readingText({})).toBe("");
  // 무시한 PSU는 세지 않는다. BMC가 이중화 상실을 알리면 그대로.
  expect(psuState(BAD.components!, undefined)).toEqual({ total: 1, ok: 0, lost: false });
  expect(psuState(BAD.components!, "lost").lost).toBe(true);
});

it("shows a hardware chip on node cards only from warning", async () => {
  const { rerender } = render(<HardwareChip hw={BAD} />, { wrapper: TooltipProvider });
  const chip = screen.getByText("Hardware Critical");
  expect(chip.closest("[data-slot=status-chip]")).toHaveAttribute("data-tone", "danger");
  await waitFor(() =>
    expect(chip.closest("[data-slot=status-chip]")).toHaveAccessibleDescription(
      /PSU2, Fan3, Fan4 \+1 more/,
    ),
  );
  rerender(<HardwareChip hw={{ ...BAD, overall: "ok" }} />);
  expect(screen.queryByText(/Hardware/)).toBeNull();
  rerender(<HardwareChip hw={{ ...BAD, overall: "unknown" }} />);
  expect(screen.queryByText(/Hardware/)).toBeNull();
});

it("puts a small hardware table on the map card and in the node's spoken name", () => {
  const n1 = mapNode(1, "n1", { status: { hardware: BAD } as unknown as Partial<Node["status"]> });
  const n2 = mapNode(2, "n2");
  const model = toModel({ nodes: [n1, n2], vms: [] });
  const scene = layoutCluster(model);
  const item = scene.nodes.find((i) => i.id === n1.id)!;
  const node = model.nodes.find((n) => n.id === n1.id)!;
  const { container, rerender } = render(<NodeCard node={node} item={item} />);
  const mini = container.querySelector("[data-hardware-mini]")!;
  expect(mini).toHaveTextContent("HardwareCritical");
  expect(
    within(mini as HTMLElement)
      .getAllByRole("listitem")
      .map((li) => li.textContent),
  ).toEqual(["PSU2Critical · no input power", "Fan3Warning", "Fan4Warning", "+1 more"]);
  const labels = mapLabels(i18n.getFixedT("en"), model, scene);
  expect(labels.get(item.key)).toContain("Hardware Critical");
  // 하드웨어를 모르는 노드는 표가 없다.
  const other = model.nodes.find((n) => n.id === n2.id)!;
  rerender(<NodeCard node={other} item={scene.nodes.find((i) => i.id === n2.id)!} />);
  expect(container.querySelector("[data-hardware-mini]")).toBeNull();
});

it("reads port error rates and speed drops", () => {
  expect(portRates({ name: "eno1", rx_errors: 3, tx_errors: 2, rx_dropped: 1 })).toEqual({
    errors: 1,
    drops: 0.2,
  });
  expect(portRates(undefined)).toEqual({ errors: 0, drops: 0 });
  const node = {
    ...NODE,
    status: {
      ...NODE.status,
      known_ports: [
        { name: "eno1", kind: "ethernet", role: "uplink", last_seen_ms: 1, speed_mbps: 10000 },
        { name: "eno2", kind: "ethernet", role: "uplink", last_seen_ms: 1 },
      ],
    },
  } as Node;
  const known = knownSpeeds(node);
  expect(known).toEqual(new Map([["eno1", 10000]]));
  expect(speedDrop(known, "eno1", 1000)).toEqual({ from: 10000, to: 1000 });
  expect(speedDrop(known, "eno1", 10000)).toBeNull();
  expect(speedDrop(known, "eno2", 100)).toBeNull();
  expect(shortSpeed(10000)).toBe("10G");
  expect(shortSpeed(2500)).toBe("2.5G");
  expect(shortSpeed(100)).toBe("100M");
});

it("shows per-second port errors and the speed drop in the port table", async () => {
  const chain = buildChain(NODE_A, RAILS, new Map());
  const { container } = render(
    <ChainDiagram
      chain={chain}
      samples={[{ name: "eno2", rx_bps: 1024, tx_bps: 0, rx_errors: 4, tx_errors: 1 }]}
      known={new Map([["eno2", 25000]])}
    />,
    { wrapper: TooltipProvider },
  );
  const ports = screen.getByRole("table", { name: "Ports" });
  const row = within(ports).getByRole("row", { name: /^eno2/ });
  expect(row).toHaveTextContent("Speed dropped 25G→10G");
  expect(row).toHaveTextContent("1 errors/s");
  // 기억한 속도가 없거나 같으면 칩이 없다.
  expect(within(ports).getByRole("row", { name: /^eno3/ })).not.toHaveTextContent("Speed dropped");
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("marks a slower port in the node interfaces dialog", async () => {
  const node = {
    ...NODE,
    status: {
      ...NODE.status,
      interfaces: [
        { name: "eno1", kind: "ethernet", state: "up", carrier: true, speed_mbps: 1000 },
      ],
      known_ports: [
        { name: "eno1", kind: "ethernet", role: "uplink", last_seen_ms: 1, speed_mbps: 10000 },
      ],
    },
  } as Node;
  mockLists({ node: [node] });
  renderPage(<NodeInterfacesDialog node={node} onClose={() => {}} />);
  const table = await screen.findByRole("table", { name: "Interfaces" });
  expect(within(table).getByRole("row", { name: /eno1/ })).toHaveTextContent(
    "1 Gb/sSpeed dropped 10G→1G",
  );
});

// 계획 82-7: 다중 조건 HA 검사의 노드 보고(`parts`)는 "해당 없음" 대신 조건마다 센다.
it("counts the parts of a check with several conditions", async () => {
  const node = {
    ...NODE,
    status: {
      ...NODE.status,
      checks: [
        {
          name: "rack",
          state: "unknown",
          parts: ["failing", "ok"],
          rev: 3,
          error: "link(bond0): failing",
        },
        { name: "calm", state: "unknown", parts: ["ok", "ok", "ok"], rev: 1 },
      ],
    },
  } as Node;
  mockLists({ node: [node] });
  renderPage(<NodeInterfacesDialog node={node} onClose={() => {}} />);
  const table = await screen.findByRole("table", { name: "Health checks" });
  expect(within(table).getByRole("row", { name: /rack/ })).toHaveTextContent(
    "Several conditions · 1 of 2 failing",
  );
  expect(within(table).getByRole("row", { name: /rack/ })).toHaveTextContent(
    "link(bond0): failing",
  );
  expect(within(table).getByRole("row", { name: /calm/ })).toHaveTextContent(
    "Several conditions · 0 of 3 failing",
  );
});
