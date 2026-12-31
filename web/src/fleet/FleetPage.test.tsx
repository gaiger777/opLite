import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { FleetPage } from "@/fleet/FleetPage";
import type { FleetCluster } from "@/fleet/model";
import { fleetCluster } from "@/test/fleet";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

beforeEach(() => mockLists({}));

function mockFleet(...clusters: FleetCluster[]) {
  server.use(
    http.get(apiUrl("/fleet"), () => HttpResponse.json({ clusters, generated_at: Date.now() })),
  );
}

it("shows the totals strip and a card per cluster with freshness and node tiles", async () => {
  mockFleet(
    fleetCluster("hub", { nodes: 2, running: 3, vms: 4, critical: 1 }),
    fleetCluster("dr", { remote: "dr", nodes: 3, offline: 1, running: 1, vms: 2, warning: 2 }),
    {
      ...fleetCluster("lab", { remote: "lab", state: "stale", nodes: 1 }),
      fetched_at: Date.now() - 5 * 60_000,
    },
    {
      name: "old",
      remote: "old",
      state: "unreachable",
      inventory_rows: 0,
      error: "connection refused",
    },
  );
  renderPage(<FleetPage />, { path: "/fleet" });
  const strip = await screen.findByLabelText("Fleet totals");
  expect(strip).toHaveTextContent("Clusters4");
  expect(strip).toHaveTextContent("Nodes5 / 6");
  expect(strip).toHaveTextContent("VMs5 / 8");
  expect(strip).toHaveTextContent("AlertsCritical 1 · Warning 2");

  const hub = screen.getByRole("link", { name: "hub" });
  expect(hub).toHaveAttribute("href", "/");
  expect(screen.getByText("This cluster")).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "dr" })).toHaveAttribute("href", "/fleet/c/dr");
  expect(screen.getByRole("link", { name: "Enter dr" })).toHaveAttribute("href", "/fleet/c/dr");
  expect(screen.getAllByText("Fresh")).toHaveLength(2);
  expect(screen.getByText("Stale")).toBeInTheDocument();
  expect(screen.getByText(/5 min\. ago/)).toBeInTheDocument();
  expect(screen.getByText("Unreachable")).toBeInTheDocument();
  expect(screen.getByText("connection refused")).toBeInTheDocument();
  expect(screen.getByText("Not received yet")).toBeInTheDocument();

  // 노드 칸: 원격의 칸은 들어가기의 노드 화면, 자신의 칸은 이 클러스터의 노드 화면
  const tiles = screen.getByRole("list", { name: "dr Node health" });
  const links = within(tiles).getAllByRole("link");
  expect(links).toHaveLength(3);
  expect(links[0]).toHaveAttribute("href", "/fleet/c/dr/nodes/dr-n1");
  expect(links[0]).toHaveAttribute("data-state", "down");
  expect(links[0]).toHaveAccessibleName(/^dr-n1 · Offline/);
  expect(links[1]).toHaveAccessibleName("dr-n2 · Online · CPU 12 % · memory 25 % · 1 VMs running");
  expect(
    within(screen.getByRole("list", { name: "hub Node health" })).getAllByRole("link")[0],
  ).toHaveAttribute("href", "/nodes/hub-n1");
  expect(screen.queryByText("No remote clusters registered")).not.toBeInTheDocument();
});

it("hides the node tiles over the tile limit and keeps the cards", async () => {
  mockFleet(
    ...Array.from({ length: 65 }, (_, i) => fleetCluster(`c${i}`, { remote: `c${i}`, nodes: 64 })),
  );
  renderPage(<FleetPage />, { path: "/fleet" });
  expect(
    await screen.findByText(
      "There are 4160 nodes, over the display limit of 4096, so only cluster summaries are shown.",
    ),
  ).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "c0" })).toBeInTheDocument();
  expect(screen.queryByRole("list", { name: "c0 Node health" })).not.toBeInTheDocument();
});

it("folds the node tiles on phones behind a button", async () => {
  mockFleet(fleetCluster("hub", { nodes: 2 }));
  renderPage(<FleetPage />, { path: "/fleet" });
  const button = await screen.findByRole("button", { name: "Show node status (2)" });
  const tiles = screen.getByRole("list", { name: "hub Node health" });
  expect(tiles.parentElement).toHaveClass("hidden", "md:block");
  await userEvent.click(button);
  expect(tiles.parentElement).toHaveClass("block");
  expect(button).toHaveAttribute("aria-expanded", "true");
});

it("asks admins to add a remote when there is only this cluster", async () => {
  mockFleet(fleetCluster("hub"));
  renderPage(<FleetPage />, { path: "/fleet" });
  expect(await screen.findByText("No remote clusters registered")).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Add remote cluster" })).toHaveAttribute(
    "href",
    "/fleet/connections",
  );
});

it("does not offer adding a remote to viewers", async () => {
  mockFleet(fleetCluster("hub"));
  renderPage(<FleetPage />, { path: "/fleet", as: { ...ADMIN, role: "viewer" } });
  expect(await screen.findByText("No remote clusters registered")).toBeInTheDocument();
  expect(screen.queryByRole("link", { name: "Add remote cluster" })).not.toBeInTheDocument();
});

it("explains when the cluster is upgrading or the server is too old", async () => {
  server.use(
    http.get(apiUrl("/fleet"), () =>
      HttpResponse.json({ code: "cluster_upgrading", message: "upgrading" }, { status: 409 }),
    ),
  );
  const { unmount } = renderPage(<FleetPage />, { path: "/fleet" });
  expect(
    await screen.findByText(/opens once every node of this cluster runs the new version/),
  ).toBeInTheDocument();
  unmount();
  server.use(
    http.get(apiUrl("/fleet"), () =>
      HttpResponse.json({ code: "not_found", message: "no route" }, { status: 404 }),
    ),
  );
  renderPage(<FleetPage />, { path: "/fleet" });
  expect(await screen.findByText(/doesn't know the fleet screen yet/)).toBeInTheDocument();
});

it("tells a limited (old) remote to upgrade", async () => {
  mockFleet(fleetCluster("hub"), fleetCluster("old", { remote: "old", state: "limited" }));
  renderPage(<FleetPage />, { path: "/fleet" });
  expect(await screen.findByText("Limited")).toBeInTheDocument();
  expect(
    screen.getByText("Upgrade this cluster for full health, alerts and search."),
  ).toBeInTheDocument();
});
