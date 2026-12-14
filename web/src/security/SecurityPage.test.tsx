import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { type BaselineItem, byTarget, countResults, SecurityPage } from "@/security/SecurityPage";
import { expectNoAxeViolations } from "@/test/axe";
import { vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

function item(
  check: string,
  kind: BaselineItem["target"]["kind"],
  name: string,
  result: BaselineItem["result"],
  detail?: string,
): BaselineItem {
  return { check, target: { kind, name }, result, weight: 1, ...(detail && { detail }) };
}

const ITEMS: BaselineItem[] = [
  item("lockdown", "cluster", "cluster", "fail", "lockdown mode is off"),
  item("two-factor", "cluster", "cluster", "pass"),
  item("node-lockdown", "node", "node-a", "pass"),
  item("ssh-root-login", "node", "node-a", "fail", "sshd permits root login"),
  item("host-secure-boot", "node", "node-a", "warn"),
  item("time-sync", "node", "node-b", "unknown"),
  item("vm-secure-boot", "vm", "web", "pass"),
  item("vm-encryption", "vm", "web", "fail"),
];

function open(items = ITEMS, score = 40) {
  mockLists({ vm: [vm("web", "stopped")] });
  server.use(
    http.get(apiUrl("/security-baseline"), () => HttpResponse.json({ score, items })),
    http.get(apiUrl("/key-providers"), () => HttpResponse.json({ revision: 1, items: [] })),
  );
  return renderPage(<SecurityPage />, { path: "/security" });
}

it("groups items by target and counts results", () => {
  expect(byTarget(ITEMS, "node").map((r) => [r.name, r.items.length])).toEqual([
    ["node-a", 3],
    ["node-b", 1],
  ]);
  expect(countResults(ITEMS)).toEqual({ pass: 3, fail: 3, warn: 1, unknown: 1 });
});

it("shows the score, counts and a chip per check for every node", async () => {
  const { container } = open();
  expect(await screen.findByRole("img", { name: "Security score 40 of 100" })).toBeInTheDocument();
  expect(screen.getByText("Failed 3")).toBeInTheDocument();
  expect(screen.getByText("Warnings 1")).toBeInTheDocument();
  // 탭마다 문제 있는 대상 수
  expect(screen.getByRole("tab", { name: "Nodes (1)" })).toHaveAttribute("aria-selected", "true");
  expect(screen.getByRole("tab", { name: "VMs (1)" })).toBeInTheDocument();
  const row = screen.getByRole("rowheader", { name: "node-a" }).closest("tr")!;
  expect(within(row).getByLabelText("Node follows lockdown: Passed")).toBeInTheDocument();
  expect(
    within(row).getByRole("button", { name: "SSH root login off: Failed" }),
  ).toBeInTheDocument();
  expect(
    within(row).getByRole("button", { name: "Node Secure Boot: Warning" }),
  ).toBeInTheDocument();
  expect(screen.getByLabelText("Time synchronised: Unknown")).toBeInTheDocument();
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("opens the fix text and a link to the lockdown settings from a failing chip", async () => {
  open();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "SSH root login off: Failed" }));
  expect(await screen.findByText("Found: sshd permits root login")).toBeInTheDocument();
  expect(
    screen.getByText(/it turns SSH off, or keeps it only for the exception users/),
  ).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Open lockdown settings" })).toHaveAttribute(
    "href",
    "/settings#card-lockdown",
  );
});

it("hides passing checks with only problems and opens the encrypt dialog for a VM", async () => {
  open();
  const user = userEvent.setup();
  await user.click(await screen.findByRole("tab", { name: "Cluster (1)" }));
  expect(screen.getByLabelText("Two-step sign-in: Passed")).toBeInTheDocument();
  await user.click(screen.getByRole("switch", { name: "Only problems" }));
  expect(screen.queryByLabelText("Two-step sign-in: Passed")).not.toBeInTheDocument();
  await user.click(screen.getByRole("tab", { name: "VMs (1)" }));
  expect(screen.queryByLabelText("VM Secure Boot: Passed")).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "VM disk encryption: Failed" }));
  await user.click(await screen.findByRole("button", { name: "Encrypt VM…" }));
  expect(await screen.findByRole("alertdialog", { name: /web/ })).toBeInTheDocument();
});

it("says when a tab has nothing to show", async () => {
  open([item("vm-tpm", "vm", "web", "pass")], 100);
  expect(await screen.findByRole("tab", { name: "VMs (0)" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  const user = userEvent.setup();
  await user.click(screen.getByRole("tab", { name: "Nodes (0)" }));
  await waitFor(() => expect(screen.getByText("No nodes to check.")).toBeInTheDocument());
});
