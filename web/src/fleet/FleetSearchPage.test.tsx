import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { FleetSearchPage } from "@/fleet/FleetSearchPage";
import { fleetCluster } from "@/test/fleet";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

beforeEach(() => {
  mockLists({});
  server.use(
    http.get(apiUrl("/fleet"), () =>
      HttpResponse.json({
        clusters: [fleetCluster("hub"), fleetCluster("Site B", { remote: "b" })],
        generated_at: Date.now(),
      }),
    ),
  );
});

it("searches every cluster and shows a moving VM as one row with the incomplete clusters", async () => {
  const asked: URLSearchParams[] = [];
  server.use(
    http.get(apiUrl("/fleet/search"), ({ request }) => {
      asked.push(new URL(request.url).searchParams);
      return HttpResponse.json({
        items: [
          {
            cluster: { name: "Site B", remote: "b", state: "fresh" },
            row: {
              k: "vm",
              id: "v1",
              name: "web-1",
              state: "running",
              node: "b1",
              ips: ["10.0.5.7"],
            },
            moving_between: { from: "hub", to: "Site B" },
          },
          {
            cluster: { name: "hub", state: "fresh" },
            row: { k: "node", id: "n1", name: "web-node", state: "online", ips: ["192.168.0.1"] },
          },
        ],
        incomplete: [{ cluster: "lab", reason: "unreachable" }],
      });
    }),
  );
  const { router } = renderPage(<FleetSearchPage />, { path: "/fleet/search" });
  expect(await screen.findByText("Type a name or an address.")).toBeInTheDocument();
  await userEvent.type(screen.getByLabelText("Search for"), "web ip:10.0.");
  expect(await screen.findByText("2 results")).toBeInTheDocument();
  expect(asked.at(-1)?.get("q")).toBe("web ip:10.0.");
  expect(router.state.location.search).toBe("?q=web+ip%3A10.0.");
  expect(screen.getByText("Results may be incomplete for: lab (unreachable)")).toBeInTheDocument();
  const table = screen.getByRole("table");
  const web = within(table).getByRole("link", { name: "web-1" });
  expect(web).toHaveAttribute("href", "/fleet/c/b/vms/web-1");
  expect(within(table).getByText("Moving hub → Site B")).toBeInTheDocument();
  expect(within(table).getByRole("link", { name: "web-node" })).toHaveAttribute(
    "href",
    "/nodes/web-node",
  );
  expect(within(table).getByText("10.0.5.7")).toBeInTheDocument();
  // 휴대폰 카드도 같은 줄
  const cards = screen.getAllByRole("list").at(-1)!;
  expect(within(cards).getByRole("link", { name: "web-1" })).toBeInTheDocument();
});

it("filters by kind and cluster through the address", async () => {
  const asked: URLSearchParams[] = [];
  server.use(
    http.get(apiUrl("/fleet/search"), ({ request }) => {
      asked.push(new URL(request.url).searchParams);
      return HttpResponse.json({ items: [], truncated: false });
    }),
  );
  renderPage(<FleetSearchPage />, {
    path: "/fleet/search",
    url: "/fleet/search?q=db&kind=vm&cluster=b",
  });
  expect(await screen.findByText("Nothing matches.")).toBeInTheDocument();
  expect(Object.fromEntries(asked.at(-1)!)).toEqual({ q: "db", kind: "vm", cluster: "b" });
  expect(screen.getByLabelText("Kind")).toHaveValue("vm");
  expect(await screen.findByRole("option", { name: "Site B" })).toBeInTheDocument();
  expect(screen.getByLabelText("Cluster")).toHaveValue("b");
});

it("warns in red when the same VM runs in two clusters", async () => {
  const row = { k: "vm", id: "v9", name: "web-9", state: "running" };
  server.use(
    http.get(apiUrl("/fleet/search"), () =>
      HttpResponse.json({
        items: [
          { cluster: { name: "hub", state: "fresh" }, row },
          { cluster: { name: "Site B", remote: "b", state: "fresh" }, row },
        ],
      }),
    ),
  );
  renderPage(<FleetSearchPage />, { path: "/fleet/search", url: "/fleet/search?q=web" });
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Same VM running in two clusters: web-9 in Site B, hub. Turn one copy off.",
  );
});
