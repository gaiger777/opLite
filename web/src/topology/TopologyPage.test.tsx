import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { expectNoAxeViolations } from "@/test/axe";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";
import { REFRESH_ON } from "@/api/live";
import { sampleGraph, scaleGraph, topoId } from "@/test/topology";
import { TopologyPage } from "@/topology/TopologyPage";

// 보기(그림·목록)는 브라우저에 기억한다.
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

it("draws a cluster with only simple networks and switches to the list view", async () => {
  mockLists({});
  const seen: URL[] = [];
  topology(SIMPLE_ONLY, seen);
  const user = userEvent.setup();
  const { container } = renderPage(<TopologyPage />, { path: "/networks/topology" });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  const lan = within(picture).getByRole("button", { name: "Simple network lan, bridge, 1 VM" });
  expect(lan).toHaveAttribute("tabindex", "0");
  const web = within(picture).getByRole("button", { name: "VM web, Running, —" });
  expect(web).toHaveAttribute("tabindex", "-1");
  // 그림은 OVN을 읽지 않는 `live=false`, 살아 있는 상태는 따로 `live=true`(리뷰 1 I3)
  const lives = seen.map((u) => u.searchParams.get("live"));
  expect(lives).toContain("false");
  expect(lives).toContain("true");
  expect(screen.getByText("2 items you can't see are left out.")).toBeVisible();
  await expectNoAxeViolations(container, { disable: ["region"] });

  await user.click(screen.getByRole("radio", { name: "List" }));
  const list = screen.getByRole("region", { name: "Network topology as a list" });
  expect(within(list).getByRole("heading", { name: "Simple networks" })).toBeVisible();
  expect(within(list).getByRole("button", { name: "web" })).toBeVisible();
  await expectNoAxeViolations(container, { disable: ["region"] });
});

it("moves between items with the arrow keys and opens them with Enter", async () => {
  mockLists({});
  topology(sampleGraph());
  const { router } = renderPage(<TopologyPage />, { path: "/networks/topology" });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  const r1 = within(picture).getByRole("button", {
    name: "Router r1, 2 interfaces, active gateway node-a",
  });
  r1.focus();
  fireEvent.keyDown(r1, { key: "ArrowDown" });
  // 아래 층(네트워크)으로 초점이 옮겨 가고 그것만 탭 차례다
  await waitFor(() =>
    expect(document.activeElement?.getAttribute("aria-label")).toMatch(/^SDN network/),
  );
  expect(document.activeElement).toHaveAttribute("tabindex", "0");
  expect(r1).toHaveAttribute("tabindex", "-1");

  fireEvent.keyDown(r1, { key: "Enter" });
  await waitFor(() => expect(router.state.location.pathname).toBe("/routers"));
  expect(router.state.location.search).toBe("?open=019a0f3c-0000-7000-800a-000000000001");
});

it("filters by network folder and hides VMs", async () => {
  mockLists({
    folder: [
      {
        id: "019a0f3c-0000-7000-8009-000000000001",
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
  renderPage(<TopologyPage />, { path: "/networks/topology" });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  // web은 NIC가 둘이라 두 네트워크 아래에 하나씩
  expect(within(picture).getAllByRole("button", { name: /^VM / })).toHaveLength(4);
  await user.click(screen.getByLabelText("Hide VMs"));
  expect(within(picture).queryAllByRole("button", { name: /^VM / })).toHaveLength(0);
  // 거름은 이름이 든 칩이다(목록 화면의 거르기 줄과 같은 부품)
  await user.click(screen.getByRole("button", { name: "Filter by Network folder" }));
  await user.click(await screen.findByRole("button", { name: "/tenant-a" }));
  expect(screen.getByRole("button", { name: "Network folder: /tenant-a" })).toBeVisible();
  await waitFor(() =>
    expect(seen.at(-1)?.searchParams.get("folder")).toBe("019a0f3c-0000-7000-8009-000000000001"),
  );
});

it("finds a VM and filters by state, in the picture and the list", async () => {
  mockLists({});
  topology(sampleGraph());
  const user = userEvent.setup();
  const { container } = renderPage(<TopologyPage />, { path: "/networks/topology" });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  await expectNoAxeViolations(container, { disable: ["region"] });
  // 한 줄: 찾기(이름은 읽어 주기에, 자리 글이 무엇으로 찾는지 말한다) + 칩 + 감추기 + 보기 전환. 칸 위 이름표는 없다
  const bar = screen.getByRole("search", { name: "Filter the diagram" });
  expect(within(bar).getByRole("searchbox", { name: "Find" })).toHaveAttribute(
    "placeholder",
    "VM, IP, network, CIDR, router",
  );
  expect(bar.querySelectorAll("label")).toHaveLength(2);
  expect(within(bar).getByRole("radiogroup", { name: "View" })).toBeInTheDocument();
  expect(
    ["Network", "VM state"].map(
      (name) => within(bar).getByRole("button", { name: `Filter by ${name}` }).textContent,
    ),
  ).toEqual(["Network", "VM state"]);
  await user.type(screen.getByLabelText("Find"), "db");
  // db와 그 길(t1 → r1 → ext)만 남는다
  expect(
    within(picture)
      .getAllByRole("button", { name: /^VM / })
      .map((b) => b.getAttribute("aria-label")),
  ).toEqual(["VM db, Stopped, 10.10.0.3"]);
  expect(within(picture).getByRole("button", { name: /^Router r1, 1 interface/ })).toBeVisible();
  expect(within(picture).queryByRole("button", { name: /^Simple network lan/ })).toBeNull();
  await user.click(screen.getByRole("radio", { name: "List" }));
  const list = screen.getByRole("region", { name: "Network topology as a list" });
  expect(within(list).queryByRole("button", { name: "web" })).toBeNull();
  expect(within(list).getAllByRole("button", { name: "db" }).length).toBeGreaterThan(0);

  await user.click(screen.getByRole("radio", { name: "Diagram" }));
  await user.clear(screen.getByLabelText("Find"));
  await user.type(screen.getByLabelText("Find"), "no-such-thing");
  expect(screen.getByText("Nothing matches the search or filters.")).toBeVisible();
  await user.clear(screen.getByLabelText("Find"));
  await user.click(screen.getByRole("button", { name: "Filter by VM state" }));
  await user.click(await screen.findByRole("button", { name: "Running" }));
  const again = screen.getByRole("group", { name: "Network topology" });
  expect(
    within(again)
      .getAllByRole("button", { name: /^VM / })
      .map((b) => b.getAttribute("aria-label"))
      .sort(),
  ).toEqual(["VM old, Running, —", "VM web, Running, 10.10.0.2", "VM web, Running, 10.20.0.2"]);
});

it("unfolds a crowded network from the keyboard and folds it again", async () => {
  mockLists({});
  const graph = sampleGraph();
  for (let v = 0; v < 30; v++) {
    graph.vms.push({
      id: topoId("003", v),
      name: `bulk-${String(v).padStart(2, "0")}`,
      power: "running",
      nics: [{ network: topoId("001", 4), ips: [] }],
    });
  }
  topology(graph);
  renderPage(<TopologyPage />, { path: "/networks/topology" });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  const bulk = () => within(picture).queryAllByRole("button", { name: /^VM bulk-/ });
  expect(bulk()).toHaveLength(23);
  const more = within(picture).getByRole("button", { name: "Show 7 more VMs on t3" });
  more.focus();
  fireEvent.keyDown(more, { key: "Enter" });
  await waitFor(() => expect(bulk()).toHaveLength(30));
  // 초점은 "더" 카드 자리에 새로 보인 VM으로
  expect(document.activeElement?.getAttribute("aria-label")).toBe("VM bulk-23, Running, —");
  const fold = within(picture).getByRole("button", { name: "Fold the VMs on t3" });
  fireEvent.click(fold);
  await waitFor(() => expect(bulk()).toHaveLength(23));
  expect(document.activeElement?.getAttribute("aria-label")).toBe("Show 7 more VMs on t3");
});

it("re-reads the picture without live state on watch events and overlays the live gateway (review 1 I3)", async () => {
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
  const { queryClient } = renderPage(<TopologyPage />, { path: "/networks/topology" });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  // 살아 있는 읽기의 게이트웨이와 멤버 건강이 그림에 얹힌다.
  expect(
    await within(picture).findByRole("button", {
      name: "Router r1, 2 interfaces, active gateway node-a",
    }),
  ).toBeVisible();
  expect(
    within(picture).getByRole("button", { name: /^Load balancer web-lb.*1 of 1/ }),
  ).toBeVisible();
  const live = () => seen.filter((u) => u.searchParams.get("live") === "true").length;
  const plain = () => seen.filter((u) => u.searchParams.get("live") === "false").length;
  const before = { live: live(), plain: plain() };
  // watch 사건(`LiveProvider`가 `network-topology`를 버림)은 그림만 다시 읽는다.
  await queryClient.invalidateQueries({ queryKey: ["network-topology"] });
  await waitFor(() => expect(plain()).toBe(before.plain + 1));
  expect(live()).toBe(before.live);
  expect(REFRESH_ON.vm).not.toContainEqual(["network-topology-live"]);
});

it("shows VMs that only have NICs on provider networks (review 1 I4)", async () => {
  mockLists({});
  const graph = sampleGraph();
  graph.vms.push({
    id: topoId("002", 9),
    name: "edge",
    power: "running",
    nics: [{ network: topoId("001", 1), ips: ["203.0.113.9"] }],
  });
  topology(graph);
  const user = userEvent.setup();
  renderPage(<TopologyPage />, { path: "/networks/topology" });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  expect(
    within(picture).getByRole("button", { name: "VM edge, Running, 203.0.113.9" }),
  ).toBeVisible();
  expect(
    within(picture).getByRole("button", { name: /^Physical network ext, .*, 1 VM$/ }),
  ).toBeVisible();
  await user.click(screen.getByRole("radio", { name: "List" }));
  const list = screen.getByRole("region", { name: "Network topology as a list" });
  const providers = within(list).getByRole("heading", { name: "Physical networks" }).parentElement!;
  expect(within(providers).getByRole("button", { name: "edge" })).toBeVisible();
});

it("leaves out VMs that are only on networks the user can't see and says so (review 2 m7)", async () => {
  mockLists({});
  const GHOST = "019a0f3c-0000-7000-8002-000000000010";
  topology({
    ...SIMPLE_ONLY,
    vms: [...SIMPLE_ONLY.vms, { id: GHOST, name: "ghost", power: "running", nics: [] }],
  });
  const user = userEvent.setup();
  renderPage(<TopologyPage />, { path: "/networks/topology" });
  await screen.findByRole("group", { name: "Network topology" });
  expect(
    screen.getByText("1 VM is only on networks you can't see and is not shown."),
  ).toBeVisible();
  await user.click(screen.getByRole("radio", { name: "List" }));
  const list = screen.getByRole("region", { name: "Network topology as a list" });
  expect(within(list).queryByRole("button", { name: "ghost" })).toBeNull();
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

// 계획 132: 라우터 묶음 접기·초점 보기·"라우터 N개" 꼬리표

it("folds router groups when there are many networks and keeps the choice across live refreshes", async () => {
  mockLists({});
  let vms = 30;
  server.use(http.get(apiUrl("/network-topology"), () => HttpResponse.json(scaleGraph(3, 5, vms))));
  const { container, queryClient } = renderPage(<TopologyPage />, { path: "/networks/topology" });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  // 라우터 아래 네트워크 15개(문턱 12 넘음) → 라우터 카드 셋만
  expect(within(picture).queryAllByRole("button", { name: /^SDN network/ })).toHaveLength(0);
  expect(
    within(picture).getByRole("button", {
      name: "Router r01, collapsed, 6 networks, 12 VMs, active gateway n2",
    }),
  ).toBeVisible();
  const expand = within(picture).getByRole("button", { name: "Expand the networks of r01" });
  expect(expand).toHaveAttribute("aria-expanded", "false");
  expand.focus();
  fireEvent.keyDown(expand, { key: "Enter" });
  await waitFor(() =>
    expect(within(picture).getAllByRole("button", { name: /^SDN network/ })).toHaveLength(6),
  );
  // 초점은 같은 단추(이제 "접기")
  expect(document.activeElement?.getAttribute("aria-label")).toBe("Collapse the networks of r01");
  // 여러 라우터에 붙은 네트워크: 꼬리표와 다른 라우터 이름(읽어 주기에도)
  const shared = within(picture).getByRole("button", { name: /^SDN network net-00-00, / });
  expect(shared.getAttribute("aria-label")).toMatch(/on 2 routers, also r00$/);
  expect(within(shared).getByText("2 routers")).toBeInTheDocument();
  await expectNoAxeViolations(container, { disable: ["region"] });
  // 새로 읽어도(VM 하나 더) 고른 대로
  vms = 31;
  await queryClient.invalidateQueries({ queryKey: ["network-topology"] });
  await waitFor(() =>
    expect(
      within(picture).getByRole("button", { name: /^Router r00, collapsed, 5 networks, 11 VMs/ }),
    ).toBeVisible(),
  );
  expect(within(picture).getAllByRole("button", { name: /^SDN network/ })).toHaveLength(6);
  expect(
    within(picture).getByRole("button", { name: "Collapse the networks of r01" }),
  ).toBeVisible();
});

it("focuses on a network with F, shows its routers and goes back with the breadcrumb", async () => {
  mockLists({});
  topology(scaleGraph(3, 5, 30));
  const { router, container } = renderPage(<TopologyPage />, { path: "/networks/topology" });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  const r00 = within(picture).getByRole("button", { name: /^Router r00, collapsed/ });
  expect(r00).toHaveAttribute("aria-keyshortcuts", "F");
  fireEvent.keyDown(r00, { key: "f" });
  await waitFor(() =>
    expect(new URLSearchParams(router.state.location.search).get("focus")).toBe(
      `router:${topoId("022", 0)}`,
    ),
  );
  // 초점 보기는 접지 않는다: r00과 그 네트워크 다섯(r01과 함께 쓰는 것은 꼬리표)과 바깥
  await waitFor(() =>
    expect(within(picture).getAllByRole("button", { name: /^SDN network/ })).toHaveLength(5),
  );
  expect(within(picture).getAllByRole("button", { name: /^Router / })).toHaveLength(1);
  const crumbs = screen.getByRole("navigation", { name: "Focus" });
  expect(within(crumbs).getByText("Router r00")).toHaveAttribute("aria-current", "page");
  expect(screen.getByText("5 networks · 10 VMs")).toBeVisible();
  // 초점은 그 라우터로
  expect(document.activeElement?.getAttribute("aria-label")).toMatch(/^Router r00, 5 interfaces/);
  await expectNoAxeViolations(container, { disable: ["region"] });

  // 네트워크로 옮겨 초점: 붙은 라우터 둘
  const net = within(picture).getByRole("button", { name: /^SDN network net-00-00, / });
  fireEvent.keyDown(net, { key: "F" });
  await waitFor(() => expect(screen.getByText("2 routers: r00, r01")).toBeVisible());
  expect(within(picture).getAllByRole("button", { name: /^Router / })).toHaveLength(2);
  // Esc는 전체로, 접힌 그림으로 돌아간다(그 네트워크는 접힌 묶음 안이라 초점은 첫 원소로)
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  await waitFor(() => expect(router.state.location.search).toBe(""));
  await waitFor(() =>
    expect(within(picture).getAllByRole("button", { name: /^Router .*collapsed/ })).toHaveLength(3),
  );
  expect(screen.queryByRole("navigation", { name: "Focus" })).toBeNull();
  expect(document.activeElement?.getAttribute("aria-label")).toMatch(/^Physical network wan/);
});

it("opens a focus view from the address and goes back with Show all", async () => {
  mockLists({});
  topology(sampleGraph());
  const user = userEvent.setup();
  const WEB_ID = topoId("002", 1);
  const { router } = renderPage(<TopologyPage />, {
    path: "/networks/topology",
    url: `/networks/topology?focus=vm:${WEB_ID}`,
  });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  // VM web과 그 네트워크 둘, 라우터, 바깥 — 다른 VM·단순 네트워크는 없다
  expect(
    within(picture)
      .getAllByRole("button", { name: /^VM / })
      .map((b) => b.getAttribute("aria-label")),
  ).toEqual(["VM web, Running, 10.10.0.2", "VM web, Running, 10.20.0.2"]);
  expect(within(picture).queryByRole("button", { name: /^Simple network/ })).toBeNull();
  expect(screen.getByText("VM web")).toHaveAttribute("aria-current", "page");
  // 이미 그 VM만 보고 있으니 VM에는 과녁 표시·F가 없고, 이웃 네트워크에는 있다(무엇을 하는지 말하는 제목과 함께)
  for (const vm of within(picture).getAllByRole("button", { name: /^VM web/ })) {
    expect(vm).not.toHaveAttribute("aria-keyshortcuts");
    expect(vm.querySelector("g[aria-hidden] > title")).toBeNull();
  }
  const net = within(picture).getAllByRole("button", { name: /^SDN network/ })[0]!;
  expect(net).toHaveAttribute("aria-keyshortcuts", "F");
  expect(net.querySelector("g[aria-hidden] > title")).toHaveTextContent(
    "Show only what connects to this network",
  );
  // 목록 보기도 같은 범위
  await user.click(screen.getByRole("radio", { name: "List" }));
  const list = screen.getByRole("region", { name: "Network topology as a list" });
  expect(within(list).queryByRole("button", { name: "db" })).toBeNull();
  await user.click(screen.getByRole("button", { name: "Show all" }));
  expect(router.state.location.search).toBe("");
  expect(within(list).getAllByRole("button", { name: "db" }).length).toBeGreaterThan(0);
});

it("never names a focus target or router the user can't see", async () => {
  mockLists({});
  // 서버는 볼 수 없는 라우터를 빼고 그 수만 준다
  const graph = sampleGraph();
  graph.hidden.routers = 1;
  topology(graph);
  const HIDDEN = topoId("00a", 9);
  renderPage(<TopologyPage />, {
    path: "/networks/topology",
    url: `/networks/topology?focus=router:${HIDDEN}`,
  });
  const picture = await screen.findByRole("group", { name: "Network topology" });
  expect(
    screen.getByText("The chosen item isn't in the diagram. Showing everything."),
  ).toBeVisible();
  expect(screen.queryByRole("navigation", { name: "Focus" })).toBeNull();
  // 전체 그림을 그리고, 꼬리표(라우터 하나뿐)는 없다
  expect(within(picture).getAllByRole("button", { name: /^SDN network/ })).toHaveLength(3);
  expect(within(picture).queryByText(/^\d+ routers?$/)).toBeNull();
  expect(screen.getByText("1 item you can't see is left out.")).toBeVisible();
});
