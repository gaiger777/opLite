import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { expectNoAxeViolations } from "@/test/axe";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { REFRESH_ON } from "@/api/live";
import { sampleGraph, scaleGraph, topoId } from "@/test/topology";
import { TopologyPage } from "@/topology/TopologyPage";

// 보기(통신 경로·노드 배치)는 브라우저에 기억한다.
afterEach(() => localStorage.clear());

const LAN = "019a0f3c-0000-7000-8001-000000000009";
const WEB = "019a0f3c-0000-7000-8002-000000000009";

/** SDN을 세우기 전 클러스터(svc01과 같은 모양): 단순 네트워크 `lan`과 VM 하나. 빈 배열·`hidden`은 늘 온다. */
const SIMPLE_ONLY = {
  networks: [{ id: LAN, name: "lan", kind: "bridge", cidrs: [] }],
  routers: [],
  load_balancers: [],
  floating_ips: [],
  vms: [
    { id: WEB, name: "web", power: "running", node: "node-a", nics: [{ network: LAN, ips: [] }] },
  ],
  hidden: { networks: 0, routers: 0, load_balancers: 0, floating_ips: 0, vms: 2 },
};

function topology(body: object, seen: URL[] = []) {
  server.use(
    http.get(apiUrl("/network-topology"), ({ request }) => {
      seen.push(new URL(request.url));
      return HttpResponse.json(body);
    }),
  );
}

const diagram = () => screen.findByRole("list", { name: "Network topology" });
const PATH = { path: "/networks/topology" };

it("draws a cluster with only simple networks and switches to the node placement", async () => {
  mockLists({});
  const seen: URL[] = [];
  topology(SIMPLE_ONLY, seen);
  const user = userEvent.setup();
  const { container } = renderPage(<TopologyPage />, PATH);
  const picture = await diagram();
  expect(within(picture).getByText("Physical network (host bridge)")).toBeVisible();
  expect(within(picture).getByRole("button", { name: /^lan/ })).toBeVisible();
  expect(within(picture).getByRole("button", { name: /^web/ })).toHaveTextContent("Running");
  // 그림은 OVN을 읽지 않는 `live=false`, 살아 있는 상태는 따로 `live=true`(리뷰 1 I3)
  const lives = seen.map((u) => u.searchParams.get("live"));
  expect(lives).toContain("false");
  expect(lives).toContain("true");
  expect(screen.getByText("2 items you can't see are left out.")).toBeVisible();
  await expectNoAxeViolations(container, { disable: ["region"] });

  await user.click(screen.getByRole("radio", { name: "Node placement" }));
  const table = screen.getByRole("table", { name: "Node placement of VMs by network" });
  expect(within(table).getByRole("columnheader", { name: /node-a/ })).toBeVisible();
  expect(within(table).getByRole("button", { name: /^web/ })).toBeVisible();
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("highlights the path of a load balancer, explains it in steps and opens it", async () => {
  mockLists({});
  topology(sampleGraph());
  const user = userEvent.setup();
  const { container, router } = renderPage(<TopologyPage />, PATH);
  const picture = await diagram();
  const lb = within(picture).getByRole("button", { name: /^web-lb/ });
  expect(lb).toHaveTextContent("10.10.0.50 : 80");
  await user.click(lb);
  expect(lb).toHaveAttribute("aria-pressed", "true");
  expect(router.state.location.search).toBe(`?focus=lb%3A${topoId("00c", 1)}`);
  const panel = screen.getByRole("complementary", { name: "Selected item" });
  expect(within(panel).getByText("1 target, healthy")).toBeVisible();
  const steps = within(panel).getAllByRole("list")[0]!;
  expect([...steps.children].map((li) => li.textContent)).toEqual([
    "1extPhysical network · 203.0.113.0/24",
    "2r1Router · active gateway node-a",
    "3t1Network · SDN · 10.10.0.0/24",
    "4web-lbLoad balancer · 10.10.0.50 : 80",
    "5webVM · 10.10.0.2, 10.20.0.2 · node-a",
  ]);
  // 대상만 강조하고 아닌 VM은 그대로 두며, 단계에서 다른 항목으로 옮긴다
  expect(within(picture).getAllByRole("button", { name: /^web(?!-lb)/ })[0]).toHaveClass(
    "bg-brand/10",
  );
  expect(within(picture).getByRole("button", { name: /^db/ })).not.toHaveClass("bg-brand/10");
  expect(picture.querySelector("[class*=opacity-35]")).toBeNull();
  await expectNoAxeViolations(container, { disable: ["region", "color-contrast"] });
  await user.click(within(panel).getByRole("button", { name: "r1" }));
  expect(within(panel).getByRole("heading", { level: 2 })).toHaveTextContent("r1");
  await user.click(within(panel).getByRole("button", { name: "Open details" }));
  expect(router.state.location.pathname + router.state.location.search).toBe(
    `/routers?open=${topoId("00a", 1)}`,
  );
});

it("highlights what is behind an outside box", async () => {
  mockLists({});
  topology(SIMPLE_ONLY);
  const user = userEvent.setup();
  renderPage(<TopologyPage />, PATH);
  const picture = await diagram();
  const outside = within(picture).getByRole("button", { name: "Physical network (host bridge)" });
  await user.click(outside);
  expect(outside).toHaveAttribute("aria-pressed", "true");
  expect(within(picture).getByRole("button", { name: /^web/ })).toHaveClass("bg-brand/10");
  const panel = screen.getByRole("complementary", { name: "Selected item" });
  expect(within(panel).getByRole("heading", { level: 2 })).toHaveTextContent(
    "Physical network (host bridge)",
  );
  expect(within(panel).queryByRole("button", { name: "Open details" })).toBeNull();
});

it("clears the selection with the close button or a second click", async () => {
  mockLists({});
  topology(sampleGraph());
  const user = userEvent.setup();
  renderPage(<TopologyPage />, { ...PATH, url: `/networks/topology?focus=vm:${topoId("002", 1)}` });
  const picture = await diagram();
  await user.click(screen.getByRole("button", { name: "Clear selection" }));
  expect(screen.queryByRole("complementary", { name: "Selected item" })).toBeNull();
  const db = within(picture).getByRole("button", { name: /^db/ });
  await user.click(db);
  await user.click(db);
  expect(db).toHaveAttribute("aria-pressed", "false");
});

it("finds a VM in both views", async () => {
  mockLists({});
  topology(sampleGraph());
  const user = userEvent.setup();
  renderPage(<TopologyPage />, PATH);
  const picture = await diagram();
  await user.type(screen.getByRole("searchbox", { name: "Find" }), "db");
  await waitFor(() => expect(within(picture).queryByRole("button", { name: /^lan/ })).toBeNull());
  expect(within(picture).getByRole("button", { name: /^db/ })).toHaveTextContent("Stopped");
  await user.click(screen.getByRole("radio", { name: "Node placement" }));
  const table = screen.getByRole("table");
  expect(within(table).getByRole("columnheader", { name: "No node (stopped VMs)" })).toBeVisible();
  expect(within(table).queryByRole("button", { name: /^old/ })).toBeNull();
});

it("reads only the chosen network folder", async () => {
  const FOLDER = "019a0f3c-0000-7000-8009-000000000001";
  mockLists({
    folder: [
      {
        id: FOLDER,
        name: "tenant-a",
        revision: 1,
        spec: { kind: "network", name: "tenant-a" },
        status: {},
      },
    ],
  });
  const seen: URL[] = [];
  topology(sampleGraph(), seen);
  const user = userEvent.setup();
  renderPage(<TopologyPage />, PATH);
  await diagram();
  await user.click(screen.getByRole("button", { name: "Filter by Network folder" }));
  await user.click(await screen.findByRole("button", { name: "/tenant-a" }));
  expect(screen.getByRole("button", { name: "Network folder: /tenant-a" })).toBeVisible();
  await waitFor(() => expect(seen.at(-1)?.searchParams.get("folder")).toBe(FOLDER));
});

it("shows what a node failure affects", async () => {
  mockLists({});
  topology(sampleGraph());
  const user = userEvent.setup();
  renderPage(<TopologyPage />, PATH);
  await user.click(await screen.findByRole("radio", { name: "Node placement" }));
  await user.click(await screen.findByRole("button", { name: /^node-a/ }));
  const impact = screen.getByRole("region", { name: "If node-a fails" });
  expect(impact).toHaveTextContent("2 VMs affectedold, web");
  expect(impact).toHaveTextContent("1 load balancer stops servingweb-lb (1 → 0)");
  expect(impact).toHaveTextContent("Gateway of 1 routerr1");
});

it("counts every target in the effect of a node failure while searching (Q-1988)", async () => {
  const graph = sampleGraph();
  Object.assign(graph.vms[1]!, { node: "node-a", power: "running" });
  graph.load_balancers[0]!.members.push({
    vm: graph.vms[1]!.id,
    ip: "10.10.0.3",
    health: "online",
  });
  mockLists({});
  topology(graph);
  const user = userEvent.setup();
  renderPage(<TopologyPage />, PATH);
  await user.click(await screen.findByRole("radio", { name: "Node placement" }));
  await user.type(screen.getByRole("searchbox", { name: "Find" }), "10.10.0.2");
  await user.click(await screen.findByRole("button", { name: /^node-a/ }));
  const impact = screen.getByRole("region", { name: "If node-a fails" });
  expect(impact).toHaveTextContent("1 load balancer stops servingweb-lb (2 → 0)");
  expect(impact).toHaveTextContent("3 VMs affected");
});

it("counts targets outside the chosen folder in the effect of a node failure", async () => {
  const FOLDER = "019a0f3c-0000-7000-8009-000000000001";
  mockLists({
    folder: [
      {
        id: FOLDER,
        name: "tenant-a",
        revision: 1,
        spec: { kind: "network", name: "tenant-a" },
        status: {},
      },
    ],
  });
  const whole = sampleGraph();
  server.use(
    http.get(apiUrl("/network-topology"), ({ request }) =>
      HttpResponse.json(
        new URL(request.url).searchParams.has("folder")
          ? { ...whole, load_balancers: [], vms: whole.vms.slice(0, 1) }
          : whole,
      ),
    ),
  );
  const user = userEvent.setup();
  renderPage(<TopologyPage />, PATH);
  await user.click(await screen.findByRole("radio", { name: "Node placement" }));
  await user.click(screen.getByRole("button", { name: "Filter by Network folder" }));
  await user.click(await screen.findByRole("button", { name: "/tenant-a" }));
  await waitFor(() => expect(screen.queryByText("old")).toBeNull());
  await user.click(await screen.findByRole("button", { name: /^node-a/ }));
  const impact = await screen.findByRole("region", { name: "If node-a fails" });
  expect(impact).toHaveTextContent("2 VMs affectedold, web");
  expect(impact).toHaveTextContent("1 load balancer stops servingweb-lb (1 → 0)");
});

it("names the networks without a router when the address selects them (Q-2001)", async () => {
  mockLists({});
  topology(sampleGraph());
  renderPage(<TopologyPage />, { ...PATH, url: "/networks/topology?focus=outside:isolated" });
  expect((await screen.findAllByText("Networks without a router"))[0]).toBeVisible();
  expect(screen.queryByText("topology.path.isolated")).toBeNull();
});

it("shortens many networks to a line each, names only problems and unfolds one", async () => {
  mockLists({});
  const graph = scaleGraph(3, 5, 30);
  graph.vms[1]!.power = "failed";
  topology(graph);
  const user = userEvent.setup();
  const { container } = renderPage(<TopologyPage />, PATH);
  const picture = await diagram();
  expect(within(picture).queryByRole("button", { name: /^vm-/ })).toBeNull();
  expect(within(picture).getByText("vm-0001 failed")).toBeVisible();
  await expectNoAxeViolations(container, { disable: ["region"] });
  await user.click(within(picture).getByRole("button", { name: "Expand net-00-00" }));
  expect(within(picture).getAllByRole("button", { name: /^vm-/ })).toHaveLength(2);
  await user.click(within(picture).getByRole("button", { name: "Collapse" }));
  expect(within(picture).queryByRole("button", { name: /^vm-/ })).toBeNull();
  // 확인할 것을 누르면 그 VM의 네트워크가 펼쳐진다
  await user.click(screen.getByRole("button", { name: "Check: vm-0001" }));
  expect(within(picture).getByRole("button", { name: /^vm-0001/ })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
});

it("summarizes a network with many VMs by node and pages through one node", async () => {
  const user = userEvent.setup();
  const graph = scaleGraph(1, 1, 150);
  graph.vms[1]!.power = "failed";
  topology(graph);
  renderPage(<TopologyPage />);
  const net = await screen.findByRole("region", { name: "net-00-00" });
  expect(within(net).getByText("150 VMs")).toBeInTheDocument();
  // 확인할 VM만 카드로 보인다
  expect(within(net).getByText("vm-0001")).toBeInTheDocument();
  expect(within(net).queryByText("vm-0002")).not.toBeInTheDocument();
  const nodes = within(net).getByRole("list", { name: "VMs by node" });
  const third = within(nodes).getByRole("button", { name: /n3.*50 VMs/ });
  await user.click(third);
  expect(within(nodes).getByText("vm-0002")).toBeInTheDocument();
  expect(within(nodes).getByText("1–24 / 50")).toBeInTheDocument();
  await user.click(within(nodes).getByRole("button", { name: "Next" }));
  await user.click(within(nodes).getByRole("button", { name: "Next" }));
  expect(within(nodes).getByText("49–50 / 50")).toBeInTheDocument();
  expect(within(nodes).getByRole("button", { name: "Next" })).toBeDisabled();
  expect(within(nodes).queryByText("vm-0002")).not.toBeInTheDocument();
});

it("shows failed VMs first in a crowded cell of the node placement and the rest on demand", async () => {
  const user = userEvent.setup();
  const graph = scaleGraph(1, 1, 90);
  graph.vms[88]!.power = "failed";
  topology(graph);
  renderPage(<TopologyPage />);
  await user.click(await screen.findByRole("radio", { name: "Node placement" }));
  const table = screen.getByRole("table");
  expect(within(table).getByText("vm-0088")).toBeInTheDocument();
  expect(within(table).queryByText("vm-0032")).not.toBeInTheDocument();
  await user.click(within(table).getAllByRole("button", { name: "20 more VMs" })[2]!);
  expect(within(table).getByText("vm-0032")).toBeInTheDocument();
});

it("shows targets of a load balancer in another network, there and here", async () => {
  const user = userEvent.setup();
  const graph = sampleGraph();
  const api = topoId("003", 1);
  graph.vms.push({
    id: api,
    name: "api",
    power: "running",
    node: "node-b",
    nics: [{ network: topoId("001", 3), ips: ["10.20.0.11"] }],
  });
  graph.load_balancers[0]!.members.push({ vm: api, ip: "10.20.0.11", health: "offline" });
  topology(graph);
  renderPage(<TopologyPage />);
  const home = await screen.findByRole("region", { name: "t1" });
  const there = screen.getByRole("region", { name: "t2" });
  expect(within(home).getByRole("button", { name: /Targets in t2.*via r1/ })).toBeInTheDocument();
  expect(within(home).queryByText("10.20.0.11")).not.toBeInTheDocument();
  expect(within(there).getByRole("button", { name: /^api\s*Not responding/ })).toBeInTheDocument();
  await user.click(
    within(there).getByRole("button", { name: /web-lb.*Load balancer in t1 · via r1/ }),
  );
  const panel = await screen.findByRole("complementary", { name: "Selected item" });
  for (const name of ["r1", "t1", "t2", "web", "api"]) {
    expect(within(panel).getByText(name)).toBeInTheDocument();
  }
});

it("re-reads the picture without live state on watch events and overlays the live state (review 1 I3)", async () => {
  mockLists({});
  const seen: URL[] = [];
  server.use(
    http.get(apiUrl("/network-topology"), ({ request }) => {
      const url = new URL(request.url);
      seen.push(url);
      const graph = sampleGraph();
      if (url.searchParams.get("live") !== "true") {
        // OVN을 읽지 않은 응답에는 게이트웨이 주인·멤버 건강이 없다.
        graph.routers[0]!.gateway = { state: "unknown" };
        graph.load_balancers[0]!.members[0]!.health = "unchecked";
      }
      return HttpResponse.json(graph);
    }),
  );
  const { queryClient } = renderPage(<TopologyPage />, {
    ...PATH,
    url: `/networks/topology?focus=router:${topoId("00a", 1)}`,
  });
  const picture = await diagram();
  // 살아 있는 읽기의 게이트웨이와 멤버 건강이 그림에 얹힌다.
  const panel = await screen.findByRole("complementary", { name: "Selected item" });
  await waitFor(() => expect(panel).toHaveTextContent("active gateway node-a"));
  expect(within(picture).getByText("1 target, healthy")).toBeVisible();
  const live = () => seen.filter((u) => u.searchParams.get("live") === "true").length;
  const plain = () => seen.filter((u) => u.searchParams.get("live") === "false").length;
  const before = { live: live(), plain: plain() };
  // watch 사건(`LiveProvider`가 `network-topology`를 버림)은 그림만 다시 읽는다.
  await queryClient.invalidateQueries({ queryKey: ["network-topology"] });
  await waitFor(() => expect(plain()).toBe(before.plain + 1));
  expect(live()).toBe(before.live);
  expect(REFRESH_ON.vm).not.toContainEqual(["network-topology-live"]);
});

it("shows VMs that only have NICs on physical networks (review 1 I4)", async () => {
  mockLists({});
  const graph = sampleGraph();
  graph.vms.push({
    id: topoId("002", 9),
    name: "edge",
    power: "running",
    nics: [{ network: topoId("001", 1), ips: ["203.0.113.9"] }],
  });
  topology(graph);
  renderPage(<TopologyPage />, PATH);
  const picture = await diagram();
  expect(within(picture).getByRole("button", { name: /^edge/ })).toHaveTextContent("203.0.113.9");
});

it("leaves out VMs that are only on networks the user can't see and says so (review 2 m7)", async () => {
  mockLists({});
  const GHOST = "019a0f3c-0000-7000-8002-000000000010";
  topology({
    ...SIMPLE_ONLY,
    vms: [...SIMPLE_ONLY.vms, { id: GHOST, name: "ghost", power: "running", nics: [] }],
  });
  renderPage(<TopologyPage />, PATH);
  const picture = await diagram();
  expect(
    screen.getByText("1 VM is only on networks you can't see and is not shown."),
  ).toBeVisible();
  expect(within(picture).queryByRole("button", { name: /ghost/ })).toBeNull();
});

it("explains an empty topology with a link to create a network and more help", async () => {
  mockLists({});
  topology({
    networks: [],
    routers: [],
    load_balancers: [],
    floating_ips: [],
    vms: [],
    hidden: { networks: 0, routers: 0, load_balancers: 0, floating_ips: 0, vms: 0 },
  });
  renderPage(<TopologyPage />, { path: "/networks/topology" });
  expect(await screen.findByText("No networks")).toBeVisible();
  expect(screen.getByRole("link", { name: "Create a network" })).toHaveAttribute(
    "href",
    "/networks?create=1",
  );
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
});

it("never names a selected item or router the user can't see", async () => {
  mockLists({});
  // 서버는 볼 수 없는 라우터를 빼고 그 수만 준다
  const graph = sampleGraph();
  graph.hidden.routers = 1;
  topology(graph);
  renderPage(<TopologyPage />, {
    ...PATH,
    url: `/networks/topology?focus=router:${topoId("00a", 9)}`,
  });
  const picture = await diagram();
  expect(
    screen.getByText("The chosen item isn't in the diagram. Showing everything."),
  ).toBeVisible();
  expect(screen.queryByRole("complementary", { name: "Selected item" })).toBeNull();
  // 아무것도 강조하지 않는다
  expect(within(picture).getByRole("button", { name: /^db/ })).not.toHaveClass("bg-brand/10");
  expect(screen.getByText("1 item you can't see is left out.")).toBeVisible();
});
