import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import type { Network } from "@/api/types";
import { expectNoAxeViolations } from "@/test/axe";
import { NetworkGuideButton } from "@/networks/guide/NetworkGuideButton";
import {
  GUIDE_TOPICS,
  topicOfKind,
  topicOfNetwork,
  topicOfZoneKind,
} from "@/networks/guide/topics";

function net(spec: Network["spec"]): Network {
  return { id: "n", name: "n", revision: 1, labels: {}, spec, status: {} };
}

async function openGuide(topic: Parameters<typeof NetworkGuideButton>[0]["topic"]) {
  const user = userEvent.setup();
  render(<NetworkGuideButton topic={topic} />);
  await user.click(screen.getByRole("button", { name: "Explain the terms" }));
  const dialog = await screen.findByRole("dialog", { name: "Networking made easy" });
  return { user, dialog };
}

it("picks the topic of a network's kind", () => {
  expect(topicOfNetwork(undefined)).toBe("overview");
  expect(topicOfNetwork(net({ bridge: "vmbr0" }))).toBe("bridge");
  expect(topicOfNetwork(net({ bridge: "vmbr0", vlan: 10 }))).toBe("vlan");
  expect(topicOfNetwork(net({ vxlan: { vni: 100 } }))).toBe("vxlan");
  expect(topicOfNetwork(net({ sdn: {} }))).toBe("sdn");
  expect(topicOfNetwork(net({ sdn: { provider: { physnet: "ext", vlan: 100 } } }))).toBe(
    "provider",
  );
  expect(topicOfKind("bridge", true)).toBe("vlan");
  expect(topicOfKind("provider", true)).toBe("provider");
  // 영역 종류(계획 107): 오버레이는 SDN, 물리망은 외부(공급자)
  expect(topicOfZoneKind("overlay", false)).toBe("sdn");
  expect(topicOfZoneKind("physnet", true)).toBe("provider");
  expect(topicOfZoneKind("bridge", true)).toBe("vlan");
  expect(topicOfZoneKind("vxlan", false)).toBe("vxlan");
});

it("explains zones with the zone → network → subnet diagram and the built-in DHCP", async () => {
  const { user, dialog } = await openGuide("zone");
  const panel = within(dialog).getByRole("tabpanel");
  expect(within(panel).getByRole("img", { name: /^Zone diagram/ })).toBeVisible();
  expect(panel).toHaveTextContent("zone → network → subnet");
  expect(panel).toHaveTextContent("Overlay (SDN)");
  await user.click(within(dialog).getByRole("tab", { name: /^Getting an address/ }));
  // 브리지·VXLAN에도 서브넷·내장 DHCP — LAN에는 답하지 않는다
  expect(within(dialog).getByRole("tabpanel")).toHaveTextContent("never answers on the LAN");
});

it("opens at the given topic with a diagram and its explanation, without axe violations", async () => {
  const { dialog } = await openGuide("vxlan");
  const list = within(dialog).getByRole("tablist", { name: "Terms" });
  expect(list).toHaveAttribute("aria-orientation", "vertical");
  expect(within(list).getAllByRole("tab")).toHaveLength(GUIDE_TOPICS.length);
  expect(within(dialog).getByRole("tab", { name: "VXLAN" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  const panel = within(dialog).getByRole("tabpanel");
  expect(within(panel).getByRole("img", { name: /^Two nodes joined by a tunnel/ })).toBeVisible();
  expect(panel).toHaveTextContent("default MTU is 1450");
  expect(within(panel).getByRole("heading", { name: "When to choose it" })).toBeInTheDocument();
  await expectNoAxeViolations(dialog);
});

it("switches topics by click and by arrow keys", async () => {
  const { user, dialog } = await openGuide("overview");
  await user.click(within(dialog).getByRole("tab", { name: "MTU" }));
  expect(within(dialog).getByRole("tab", { name: "MTU" })).toHaveAttribute("aria-selected", "true");
  expect(within(dialog).getByRole("tabpanel")).toHaveTextContent("SDN 1442");
  await user.keyboard("{ArrowDown}");
  const sg = within(dialog).getByRole("tab", { name: "Security groups" });
  expect(sg).toHaveFocus();
  expect(sg).toHaveAttribute("aria-selected", "true");
  await user.keyboard("{ArrowUp}{ArrowUp}");
  expect(within(dialog).getByRole("tab", { name: /^Getting an address/ })).toHaveAttribute(
    "aria-selected",
    "true",
  );
});

it("draws a named diagram for every topic", async () => {
  const { user, dialog } = await openGuide("overview");
  const names = new Set<string>();
  for (const tab of within(dialog).getAllByRole("tab")) {
    await user.click(tab);
    const img = within(within(dialog).getByRole("tabpanel")).getByRole("img");
    expect(img.tagName.toLowerCase()).toBe("svg");
    const name = img.getAttribute("aria-label") ?? "";
    expect(name).not.toBe("");
    expect(name).not.toMatch(/^netGuide\./);
    // 그림 안의 글도 옮긴 문구다(빠진 키가 없다).
    expect(img.textContent).not.toMatch(/netGuide\./);
    names.add(name);
  }
  expect(names.size).toBe(GUIDE_TOPICS.length);
});

it("closes and gives focus back to the button", async () => {
  const { user } = await openGuide("bridge");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "Explain the terms" })).toHaveFocus(),
  );
});
