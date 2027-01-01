import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Principal } from "@/api/types";
import { RoutersPage } from "@/routing/RoutersPage";
import type { Router } from "@/routing/routing";
import { expectNoAxeViolations } from "@/test/axe";
import {
  providerNetwork,
  readyChassis,
  routerView,
  sdnNetwork,
  sdnNode,
  sdnView,
} from "@/test/fixtures";
import { ADMIN, findEnabledButton, mockLists, renderPage } from "@/test/render";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
});

const VIEWER: Principal = { ...ADMIN, name: "view", role: "viewer" };
const N1 = sdnNode(1, readyChassis(1, "leader"));
const EXT = providerNetwork("ext", "ext", [{ cidr: "203.0.113.0/24", gateway: "203.0.113.1" }]);
const T1 = sdnNetwork("t1", [{ cidr: "10.10.0.0/24" }]);
const T2 = sdnNetwork("t2", [{ cidr: "10.20.0.0/24", gateway: "10.20.0.254" }]);
const BARE = sdnNetwork("bare");

/** SDN이 세워진 클러스터 */
function sdnIsReady() {
  server.use(http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([N1], [N1]))));
}

/**
 * 서버처럼: 목록(`live=false`)은 NB의 지금 주인을 비우고, `GET /routers/{key}`가 그것을 채운다. `routed`는 모든
 * 라우터(읽을 수 없는 `hidden`도)의 인터페이스다. 부른 질의를 적는다.
 */
const asked: string[] = [];
function routers(items: Router[], hidden: Router[] = []) {
  server.use(
    http.get(apiUrl("/routers"), ({ request }) => {
      asked.push(`list ${new URL(request.url).search}`);
      const spec = items.map((r) => ({
        ...r,
        hosting: undefined,
        gateways: r.gateways?.map((g) => ({ ...g, active: false })),
      }));
      const routed = [...items, ...hidden].flatMap((r) =>
        (r.spec.interfaces ?? []).map((i) => ({
          network: i.network,
          ...(r.spec.external && { external: r.spec.external.network }),
        })),
      );
      return HttpResponse.json({ revision: 9, items: spec, routed });
    }),
    http.get(apiUrl("/routers/:key"), ({ params, request }) => {
      asked.push(`get ${String(params.key)} ${new URL(request.url).search}`);
      return HttpResponse.json(items.find((r) => r.id === params.key));
    }),
  );
}

beforeEach(() => {
  asked.length = 0;
});

/** 서버 `router_view`의 모양: 외부·게이트웨이 순위·지금 주인·IPv6 윗단 경로 */
const R1 = routerView(
  "r1",
  {
    external: { network: "ext", ips: ["203.0.113.100", "2001:db8::5"] },
    interfaces: [{ network: "t1" }],
  },
  {
    gateways: [
      { node: "node-a", priority: 32767, node_priority: 200, active: true, online: true },
      { node: "node-b", priority: 32766, node_priority: 100, active: false, online: true },
    ],
    hosting: "node-a",
    upstream_routes: ["fd00:20::/64 via 2001:db8::5"],
  },
);

it("shows the empty state and blocks creating before SDN is set up", async () => {
  mockLists({ node: [N1] });
  const { container } = renderPage(<RoutersPage />);
  expect(await screen.findByText("No routers")).toBeVisible();
  expect(
    await screen.findByText(
      "Routers and floating IPs need SDN set up first, under Infrastructure › Networking › SDN status.",
    ),
  ).toBeVisible();
  expect(screen.getByRole("button", { name: "Create a router" })).toBeDisabled();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("lists routers with the active gateway and opens the drawer", async () => {
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1, T2, BARE] });
  routers([R1, routerView("r2", {}, {})]);
  const sent: { ifMatch: string | null; body: unknown }[] = [];
  server.use(
    http.patch(apiUrl(`/routers/${R1.id}`), async ({ request }) => {
      sent.push({ ifMatch: request.headers.get("If-Match"), body: await request.json() });
      return HttpResponse.json({ ...R1, revision: 8 });
    }),
  );
  renderPage(<RoutersPage />);
  const row = (await screen.findByRole("button", { name: "Open router r1" })).closest("tr")!;
  // 목록은 NB를 읽지 않는다(리뷰 1 웹 I1): "1순위 게이트웨이" 칸은 순위가 가장 높은 후보와 보이는 안내 줄이다(리뷰 2
  // 웹 I2 — 제목 칸 이름과 마우스 없이도 보이는 안내).
  expect(screen.getByRole("columnheader", { name: "Preferred gateway" })).toBeVisible();
  expect(within(row).getByText("node-a")).toBeVisible();
  expect(within(row).getByText("Top-ranked. The active one is in the router.")).toBeVisible();
  expect(within(row).queryByText("down — a standby takes over")).not.toBeInTheDocument();
  expect(asked).toEqual(["list ?live=false"]);
  expect(within(row).getByText("203.0.113.100, 2001:db8::5")).toBeVisible();
  const r2 = screen.getByRole("button", { name: "Open router r2" }).closest("tr")!;
  expect(within(r2).getAllByText("None")[0]).toBeVisible();
  // 인터페이스가 남은 라우터는 지울 수 없다 — ⋯ 메뉴 항목은 키보드로 닿고 까닭을 보인다(리뷰 2 웹 m5).
  const user = userEvent.setup();
  const del = (await rowMenuItem("r1", "Delete"))!;
  expect(del).toHaveAttribute("aria-disabled", "true");
  expect(del).toHaveAccessibleDescription("Remove the interfaces first.");
  await user.click(del);
  expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("button", { name: "Open router r1" }));
  const sheet = await screen.findByRole("dialog", { name: "Router r1" });
  const gateways = within(sheet).getByRole("table", { name: "Gateway nodes" });
  expect(within(gateways).getAllByRole("row")).toHaveLength(3);
  // 지금 주인은 연 서랍의 라우터 하나만 NB까지 읽어 보인다.
  expect(await within(gateways).findByText("active")).toBeVisible();
  expect(asked).toContain(`get ${R1.id} `);
  expect(asked.filter((a) => a.startsWith("get"))).toHaveLength(1);
  expect(within(sheet).getByText("fd00:20::/64 via 2001:db8::5")).toBeVisible();
  // 붙일 수 있는 것: 서브넷 있는 오버레이이고 다른 라우터에 없는 것(t2). 공급자·서브넷 없는 것은 빠진다.
  const add = within(sheet).getByLabelText("Add an interface");
  expect(
    within(add)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["t2"]);
  await user.click(within(sheet).getByRole("button", { name: "Add" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    ifMatch: "7",
    body: { interfaces: [{ network: "t1" }, { network: "t2" }] },
  });
});

it("warns when no gateway node has the physnet and shows server errors", async () => {
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1] });
  const lonely = routerView(
    "r1",
    { external: { network: "ext", ips: ["203.0.113.100"] }, interfaces: [{ network: "t1" }] },
    { gateway_error: "no gateway node has physnet ext ready" },
  );
  routers([lonely]);
  server.use(
    http.patch(apiUrl(`/routers/${lonely.id}`), () =>
      HttpResponse.json(
        {
          code: "fip_in_use",
          message:
            'floating IPs 203-0-113-120 are routed through router "r1" this way; detach them first',
        },
        { status: 409 },
      ),
    ),
  );
  renderPage(<RoutersPage />);
  const row = (await screen.findByRole("button", { name: "Open router r1" })).closest("tr")!;
  expect(within(row).getByText("No gateway node")).toBeVisible();
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "Open router r1" }));
  const sheet = await screen.findByRole("dialog", { name: "Router r1" });
  // 까닭은 웹이 외부 네트워크로 쓴다(리뷰 2 웹 m7 — 서버의 영어 문장을 그대로 넣지 않는다).
  expect(within(sheet).getAllByRole("alert")[0]).toHaveTextContent(
    /^No gateway node has the physical network of ext ready\. The router's outside port stays off .* SDN physical networks\.$/,
  );
  await user.click(within(sheet).getByRole("button", { name: "Remove interface t1" }));
  const ask = await screen.findByRole("alertdialog", {
    name: "Remove network t1 from the router?",
  });
  await user.click(within(ask).getByRole("button", { name: "Remove" }));
  expect(
    await within(sheet).findByText(/A floating IP is in the way: floating IPs 203-0-113-120/),
  ).toBeVisible();
});

it("adds a static route after checking it", async () => {
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1] });
  routers([R1]);
  const sent: unknown[] = [];
  server.use(
    http.patch(apiUrl(`/routers/${R1.id}`), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(R1);
    }),
  );
  renderPage(<RoutersPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Open router r1" }));
  const sheet = await screen.findByRole("dialog", { name: "Router r1" });
  await user.type(within(sheet).getByLabelText("Destination"), "0.0.0.0/0");
  await user.type(within(sheet).getByLabelText("Next hop"), "10.10.0.254");
  await user.click(within(sheet).getByRole("button", { name: "Add a route" }));
  expect(
    within(sheet).getByText("With an external network the default route is set automatically."),
  ).toBeVisible();
  await user.clear(within(sheet).getByLabelText("Destination"));
  await user.type(within(sheet).getByLabelText("Destination"), "10.30.0.0/16");
  await user.click(within(sheet).getByRole("button", { name: "Add a route" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({ routes: [{ destination: "10.30.0.0/16", nexthop: "10.10.0.254" }] });
});

it("adds and removes router policies", async () => {
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1] });
  const r1 = {
    ...R1,
    spec: {
      ...R1.spec,
      policies: [
        { priority: 50, protocol: "tcp" as const, ports: "23", action: { type: "drop" as const } },
      ],
    },
  };
  routers([r1]);
  const sent: unknown[] = [];
  server.use(
    http.patch(apiUrl(`/routers/${R1.id}`), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(r1);
    }),
  );
  renderPage(<RoutersPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Open router r1" }));
  const sheet = await screen.findByRole("dialog", { name: "Router r1" });
  const table = within(sheet).getByRole("table", { name: "Policies" });
  expect(within(table).getByText("tcp 23")).toBeVisible();
  expect(within(table).getByText("Drop")).toBeVisible();
  await user.click(within(sheet).getByRole("button", { name: "Add policy" }));
  await user.type(within(sheet).getByLabelText("Priority"), "100");
  await user.click(within(sheet).getByRole("button", { name: "Add" }));
  expect(within(sheet).getByRole("alert")).toHaveTextContent("Choose at least one condition");
  await user.selectOptions(within(sheet).getByLabelText("Coming from network"), "t1");
  await user.type(within(sheet).getByLabelText("Destination (CIDR)"), "0.0.0.0/0");
  await user.type(within(sheet).getByLabelText("Reroute next hop"), "10.10.0.5");
  await user.click(within(sheet).getByRole("button", { name: "Add" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    policies: [
      r1.spec.policies[0],
      {
        priority: 100,
        from_network: "t1",
        destination: "0.0.0.0/0",
        action: { type: "reroute", nexthop: "10.10.0.5" },
      },
    ],
  });
  await user.click(within(table).getByRole("button", { name: "Remove policy with priority 50" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]).toEqual({ policies: [] });
  await expectNoAxeViolations(sheet);
});

it("creates a router with an external network, SNAT off and interfaces", async () => {
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1, T2] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/routers"), async ({ request }) => {
      body = await request.json();
      // 서버는 리소스(보기가 아님)를 201로 돌려주고, 게이트웨이 후보가 없으면 경고 헤더를 단다.
      return HttpResponse.json(routerView("r9", { external: { network: "ext", snat: false } }), {
        status: 201,
        headers: { "orbivisor-warning": "no gateway node has physnet ext ready" },
      });
    }),
  );
  renderPage(<RoutersPage />);
  const user = userEvent.setup();
  await user.click(await findEnabledButton("Create a router"));
  await screen.findByRole("dialog", { name: "Create a router" });
  // 외부 망이 하나뿐이면 그것(자동, SNAT 켬), 이름은 겹치지 않는 router
  expect(
    screen.getByRole("button", { name: "External network: ext · SNAT on" }),
  ).toBeInTheDocument();
  expect(
    within(screen.getByRole("group", { name: "External network" })).getByText("Auto"),
  ).toHaveAttribute("title", "The only one you can use");
  expect(screen.getByRole("button", { name: "Router: router" })).toBeInTheDocument();
  const name = await openPanel(user, "Router");
  await fillIn(user, "Name", "r9", name);
  await user.keyboard("{Enter}");
  const external = await openPanel(user, "External network");
  await user.click(within(external).getByLabelText(/^Let private VMs reach the internet/));
  expect(within(external).getByText(/With SNAT off/)).toBeVisible();
  await user.keyboard("{Escape}");
  const nets = await openPanel(user, "Interfaces");
  await choose(user, nets, "t2");
  await user.keyboard("{Escape}");
  expect(screen.getByRole("button", { name: "Interfaces: t2" })).toBeInTheDocument();
  await create(user);
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toEqual({
    name: "r9",
    spec: { external: { network: "ext", snat: false }, interfaces: [{ network: "t2" }] },
  });
  // 경고 헤더는 아는 꼴이면 번역한다(리뷰 2 웹 m7).
  expect(await screen.findByText("No gateway node has physical network ext ready")).toBeVisible();
});

it("opens from the address and draws the router between its outside and inside networks", async () => {
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1, T2] });
  routers([R1]);
  renderPage(<RoutersPage />, { path: "/routers", url: "/routers?create=1" });
  await screen.findByRole("dialog", { name: "Create a router" });
  // 겹치지 않는 이름
  expect(screen.getByRole("button", { name: "Router: router" })).toBeInTheDocument();
  const canvas = screen.getByRole("group", { name: "Create a router" });
  expect(
    within(canvas)
      .getAllByRole("button")
      .map((b) => b.getAttribute("aria-label"))
      .filter(Boolean),
  ).toEqual(["External network: ext · SNAT on", "Router: router", "Interfaces: None yet"]);
  await expectNoAxeViolations(document.body);
});

it("creates an external network inside the external picker when there is none", async () => {
  sdnIsReady();
  const physnetNode = sdnNode(1, {
    ...readyChassis(1, "leader"),
    physnets: [{ name: "uplink", bridge: "vmbr1", ready: true }],
  });
  mockLists({ node: [physnetNode], network: [T1] });
  const posted: unknown[] = [];
  server.use(
    http.post(apiUrl("/networks"), async ({ request }) => {
      posted.push(await request.json());
      return HttpResponse.json(providerNetwork("ext", "uplink"), { status: 201 });
    }),
    http.post(apiUrl("/routers"), async ({ request }) => {
      posted.push(await request.json());
      return HttpResponse.json(routerView("router"), { status: 201 });
    }),
  );
  renderPage(<RoutersPage />);
  const user = userEvent.setup();
  await user.click(await findEnabledButton("Create a router"));
  await screen.findByRole("dialog", { name: "Create a router" });
  expect(screen.getByRole("button", { name: "External network: None" })).toBeInTheDocument();
  const external = await openPanel(user, "External network");
  await user.click(within(external).getByRole("button", { name: "Create an external network" }));
  const card = within(external).getByRole("form", { name: "Create an external network" });
  expect(within(card).getByLabelText("Name")).toHaveValue("ext");
  expect(within(card).getByLabelText("Physical network")).toHaveValue("uplink");
  await user.type(within(card).getByLabelText("CIDR"), "203.0.113.0/24{Enter}");
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "External network: ext · SNAT on" }),
    ).toBeInTheDocument(),
  );
  expect(posted[0]).toEqual({
    name: "ext",
    spec: { sdn: { provider: { physnet: "uplink" } }, subnets: [{ cidr: "203.0.113.0/24" }] },
  });
  await create(user);
  await waitFor(() => expect(posted).toHaveLength(2));
  expect(posted[1]).toEqual({ name: "router", spec: { external: { network: "ext" } } });
});

it("hides changes from viewers", async () => {
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1] });
  routers([R1]);
  renderPage(<RoutersPage />, { as: VIEWER });
  await screen.findByRole("button", { name: "Open router r1" });
  expect(screen.queryByRole("button", { name: "Create" })).not.toBeInTheDocument();
  expect(await rowMenuItem("r1", "Delete")).toBeNull();
  await userEvent.keyboard("{Escape}");
  await userEvent.click(screen.getByRole("button", { name: "Open router r1" }));
  const sheet = await screen.findByRole("dialog", { name: "Router r1" });
  expect(within(sheet).queryByLabelText("Add an interface")).not.toBeInTheDocument();
  expect(within(sheet).queryByRole("button", { name: "Change" })).not.toBeInTheDocument();
});

it("offers only provider networks with a subnet as externals and only networks the user configures as interfaces", async () => {
  // 리뷰 1 웹 M3: 서브넷 없는 공급자는 서버가 400 invalid_router로 거절한다.
  // 리뷰 1 #1: 인터페이스는 그 네트워크의 network.config가 있어야 한다(network.assign만으로는 안 된다).
  sdnIsReady();
  const EMPTY_EXT = providerNetwork("ext2", "ext");
  const SHARED = { ...sdnNetwork("shared", [{ cidr: "10.40.0.0/24" }]), id: "net-shared" };
  server.use(
    http.get(apiUrl("/permissions/mine"), () =>
      HttpResponse.json({
        all: false,
        root: ["system.read"],
        root_contents: ["system.read", "network.config", "network.assign"],
        folders: {},
        // 다른 폴더의 네트워크는 붙이기(network.assign)만 받았다.
        contents: { "f-other": ["system.read", "network.assign"] },
        objects: [],
      }),
    ),
  );
  const NOT_MINE = { ...SHARED, spec: { ...SHARED.spec, folder: "f-other" } };
  mockLists({ node: [N1], network: [EXT, EMPTY_EXT, T1, NOT_MINE] });
  routers([]);
  renderPage(<RoutersPage />, { as: { ...ADMIN, role: "none" } });
  const user = userEvent.setup();
  await user.click(await findEnabledButton("Create a router"));
  await screen.findByRole("dialog", { name: "Create a router" });
  const external = await openPanel(user, "External network");
  expect(
    within(external)
      .getAllByRole("option")
      .map((o) => o.getAttribute("data-label")),
  ).toEqual(["None", "ext"]);
  // 루트 관리자가 아니면 외부 망을 먼저 만드는 카드가 없다
  expect(
    within(external).queryByRole("button", { name: "Create an external network" }),
  ).not.toBeInTheDocument();
  await user.keyboard("{Escape}");
  const nets = await openPanel(user, "Interfaces");
  expect(within(nets).getByRole("option", { name: /^t1/ })).toBeVisible();
  expect(within(nets).queryByRole("option", { name: /^shared/ })).not.toBeInTheDocument();
});

it("shows a placeholder when the server hides gateway node names", async () => {
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1, T2, BARE] });
  // 루트 cluster.read가 없는 사용자에게 서버는 노드 이름을 비운다(리뷰 1 M-4).
  const hidden = {
    ...R1,
    hosting: "",
    gateways: R1.gateways?.map((g) => ({ ...g, node: "" })),
  };
  routers([hidden]);
  renderPage(<RoutersPage />);
  const row = (await screen.findByRole("button", { name: "Open router r1" })).closest("tr")!;
  expect(within(row).getByText("(node name hidden)")).toBeVisible();
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "Open router r1" }));
  const sheet = await screen.findByRole("dialog", { name: "Router r1" });
  const gateways = within(sheet).getByRole("table", { name: "Gateway nodes" });
  expect(within(gateways).getAllByText("(node name hidden)")).toHaveLength(2);
});

it("flags a preferred gateway that is down and tells folder users to ask an administrator", async () => {
  // 리뷰 2 웹 I2·m4: 1순위 후보가 죽었으면 칩, 노드 SDN을 바꿀 수 없는 사용자에게는 관리자에게 부탁하라고 한다.
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1] });
  const down = {
    ...R1,
    gateways: R1.gateways?.map((g, i) => ({ ...g, online: i !== 0 })),
  };
  const lonely = routerView(
    "r2",
    { external: { network: "ext", ips: ["203.0.113.101"] } },
    { gateway_error: "no gateway node has physnet ext ready" },
  );
  routers([down, lonely]);
  renderPage(<RoutersPage />, { as: { ...ADMIN, role: "operator" } });
  const row = (await screen.findByRole("button", { name: "Open router r1" })).closest("tr")!;
  expect(within(row).getByText("down — a standby takes over")).toBeVisible();
  const user = userEvent.setup();
  await user.click(screen.getByRole("button", { name: "Open router r1" }));
  const sheet = await screen.findByRole("dialog", { name: "Router r1" });
  const gateways = within(sheet).getByRole("table", { name: "Gateway nodes" });
  expect(within(gateways).getAllByText("down — a standby takes over")).toHaveLength(1);
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("button", { name: "Open router r2" }));
  const sheet2 = await screen.findByRole("dialog", { name: "Router r2" });
  expect(within(sheet2).getAllByRole("alert")[0]).toHaveTextContent(
    /Ask an administrator to give a gateway node that physical network\.$/,
  );
});

it("does not call every gateway standby when the live read failed", async () => {
  // 리뷰 2 웹 m1: NB를 읽지 못했으면(`live_error`) 주인을 모른다("?"), 요청이 실패하면 그 까닭을 보인다.
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1] });
  routers([R1]);
  server.use(
    http.get(apiUrl("/routers/:key"), () =>
      HttpResponse.json({
        ...R1,
        hosting: undefined,
        gateways: R1.gateways?.map((g) => ({ ...g, active: false })),
        live_error: "cannot reach OVN NB",
      }),
    ),
  );
  renderPage(<RoutersPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Open router r1" }));
  const sheet = await screen.findByRole("dialog", { name: "Router r1" });
  const gateways = within(sheet).getByRole("table", { name: "Gateway nodes" });
  expect(await within(gateways).findAllByText("Unknown: OVN could not be read")).toHaveLength(2);
  expect(within(gateways).queryByText("standby")).not.toBeInTheDocument();
  expect(within(sheet).getByText(/cannot reach OVN NB/)).toBeVisible();
});

it("shows why the live read failed", async () => {
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1] });
  routers([R1]);
  server.use(
    http.get(apiUrl("/routers/:key"), () =>
      // 다시 시도하지 않는 실패(4xx)로 — 5xx는 질의가 두 번 더 묻는다.
      HttpResponse.json({ code: "busy", message: "leader lost" }, { status: 409 }),
    ),
  );
  renderPage(<RoutersPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Open router r1" }));
  const sheet = await screen.findByRole("dialog", { name: "Router r1" });
  expect(
    await within(sheet).findByText(/Could not read the active gateway from OVN/),
  ).toBeVisible();
  const gateways = within(sheet).getByRole("table", { name: "Gateway nodes" });
  expect(within(gateways).getAllByText("Unknown: OVN could not be read")).toHaveLength(2);
});

it("does not offer networks that a router the user cannot see already has", async () => {
  // 리뷰 2 웹 I1: 다른 폴더의 라우터가 t2를 가졌다 — 목록에는 없지만 서버의 `routed`가 알린다(409 network_in_use를
  // 미리 막는다).
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1, T2] });
  routers([], [routerView("theirs", { interfaces: [{ network: "t2" }] })]);
  renderPage(<RoutersPage />);
  const user = userEvent.setup();
  await user.click(await findEnabledButton("Create a router"));
  await screen.findByRole("dialog", { name: "Create a router" });
  const nets = await openPanel(user, "Interfaces");
  expect(within(nets).getByRole("option", { name: /^t1/ })).toBeVisible();
  expect(within(nets).queryByRole("option", { name: /^t2/ })).not.toBeInTheDocument();
});

it("removes the route of a later page, not the one at the same place on the first", async () => {
  const routes = Array.from({ length: 12 }, (_, i) => ({
    destination: `10.${i + 20}.0.0/16`,
    nexthop: "10.10.0.254",
  }));
  const long = { ...R1, spec: { ...R1.spec, routes } };
  sdnIsReady();
  mockLists({ node: [N1], network: [EXT, T1] });
  routers([long]);
  const sent: { routes: unknown[] }[] = [];
  server.use(
    http.patch(apiUrl(`/routers/${R1.id}`), async ({ request }) => {
      sent.push((await request.json()) as { routes: unknown[] });
      return HttpResponse.json(long);
    }),
  );
  renderPage(<RoutersPage />);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Open router r1" }));
  const sheet = await screen.findByRole("dialog", { name: "Router r1" });
  expect(within(sheet).queryByText("10.31.0.0/16")).not.toBeInTheDocument();
  await user.click(within(sheet).getByRole("button", { name: "Next" }));
  await user.click(within(sheet).getByRole("button", { name: /10\.31\.0\.0\/16/ }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.routes).toEqual(routes.slice(0, 11));
});
