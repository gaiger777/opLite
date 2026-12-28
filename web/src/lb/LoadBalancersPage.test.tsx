import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Vm } from "@/api/types";
import { LoadBalancersPage } from "@/lb/LoadBalancersPage";
import { expectNoAxeViolations } from "@/test/axe";
import {
  lbView,
  providerNetwork,
  readyChassis,
  routerView,
  sdnNetwork,
  sdnNode,
  sdnView,
  vm,
} from "@/test/fixtures";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
});

const N1 = sdnNode(1, readyChassis(1, "leader"));
const EXT = providerNetwork("ext", "ext", [{ cidr: "203.0.113.0/24", gateway: "203.0.113.1" }]);
const T1 = sdnNetwork("t1", [{ cidr: "10.10.0.0/24" }]);
const T2 = sdnNetwork("t2", [{ cidr: "10.20.0.0/24" }]);
const R1 = routerView("r1", {
  external: { network: "ext", ips: ["203.0.113.100"] },
  interfaces: [{ network: "t1" }, { network: "t2" }],
});

function withNics(v: Vm, nics: Vm["spec"]["nics"], template = false): Vm {
  return { ...v, spec: { ...v.spec, nics, ...(template && { template }) } };
}
const WEB = withNics(vm("web", "running"), [
  { network: "t1", model: "virtio", mac: "52:54:00:00:00:01", ips: ["10.10.0.2"] },
]);
const API = withNics(vm("api", "running"), [
  { network: "t2", model: "virtio", mac: "52:54:00:00:00:02", ips: ["10.20.0.2"] },
]);
const BARE = withNics(vm("bare", "stopped"), [
  { network: "t1", model: "virtio", mac: "52:54:00:00:00:03" },
]);
const GOLD = withNics(
  vm("gold", "stopped"),
  [{ network: "t1", model: "virtio", mac: "52:54:00:00:00:04", ips: ["10.10.0.4"] }],
  true,
);

/** 서버 모양의 부하 분산기 하나: 리스너 tcp/80(건강 검사), 멤버 셋(살아 있음·죽음+보안 그룹 경고·닿지 않음) */
const WEB_LB = lbView(
  "web-lb",
  {
    network: "t1",
    vip: "10.10.0.50",
    external: { network: "ext", ip: "203.0.113.130" },
    listeners: [
      {
        protocol: "tcp",
        port: 80,
        members: [
          { vm: WEB.id, mac: "52:54:00:00:00:01", port: 8080 },
          { vm: API.id, mac: "52:54:00:00:00:02", port: 8080 },
          { ip: "10.10.0.9", port: 8080 },
        ],
        health: { interval_secs: 5, timeout_secs: 3, rise: 2, fall: 3 },
      },
    ],
    monitors: [
      { network: "t1", ip: "10.10.0.60" },
      { network: "t2", ip: "10.20.0.60" },
    ],
  },
  {
    external_state: { state: "unrouted", reason: "no gateway node has physnet ext ready" },
    members: [
      {
        listener: "tcp/80",
        vm: WEB.id,
        vm_name: "web",
        mac: "52:54:00:00:00:01",
        ip: "10.10.0.2",
        port: 8080,
        health: "online",
      },
      {
        listener: "tcp/80",
        vm: API.id,
        vm_name: "api",
        mac: "52:54:00:00:00:02",
        ip: "10.20.0.2",
        port: 8080,
        health: "offline",
        warning:
          "the security groups of the member NIC 52:54:00:00:00:02 block health checks from 10.20.0.60 to tcp/8080",
      },
      {
        listener: "tcp/80",
        ip: "10.10.0.9",
        port: 8080,
        health: "missing",
        reason: 'address 10.10.0.9 is not in a subnet of an interface of router "r1"',
      },
    ],
  },
);

function noCertificates() {
  return ["/tls-certificates", "/certificates"].map((path) =>
    http.get(apiUrl(path), () => HttpResponse.json({ revision: 9, items: [] })),
  );
}

function ready(lbs: unknown[]) {
  server.use(
    http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([N1], [N1]))),
    http.get(apiUrl("/routers"), () =>
      HttpResponse.json({
        revision: 9,
        items: [R1],
        routed: [
          { network: "t1", external: "ext" },
          { network: "t2", external: "ext" },
        ],
      }),
    ),
    http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 9, items: lbs })),
    ...noCertificates(),
  );
}

it("shows the empty state before SDN is set up", async () => {
  mockLists({ node: [N1] });
  const { container } = renderPage(<LoadBalancersPage />);
  expect(await screen.findByText("No load balancers")).toBeVisible();
  // 사설망 안에서만 써도 되고, 밖에 열 때만 바깥 VIP(계획 132)
  expect(
    screen.getByText(
      /It can stay inside the private network; to open it to the outside, give it an external VIP\.$/,
    ),
  ).toBeVisible();
  expect(
    await screen.findByText(
      "Load balancers need SDN set up first, under Infrastructure › Networking › SDN status.",
    ),
  ).toBeVisible();
  expect(screen.getByRole("button", { name: "Create a load balancer" })).toBeDisabled();
  expect(screen.queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  await expectNoAxeViolations(container);
});

it("lists load balancers with a member health bar and opens the drawer", async () => {
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB, API] });
  ready([WEB_LB]);
  const user = userEvent.setup();
  const { container } = renderPage(<LoadBalancersPage />);
  const row = (await screen.findByRole("button", { name: "Open load balancer web-lb" })).closest(
    "tr",
  )!;
  expect(within(row).getByText("10.10.0.50")).toBeVisible();
  expect(within(row).getByText("203.0.113.130")).toBeVisible();
  expect(within(row).getByText("tcp/80")).toBeVisible();
  expect(
    within(row).getByRole("img", {
      name: "1 up · 1 down · 0 unchecked · 1 missing (of 3)",
    }),
  ).toBeVisible();
  await expectNoAxeViolations(container);

  await user.click(within(row).getByRole("button", { name: "Open load balancer web-lb" }));
  const sheet = await screen.findByRole("dialog", { name: "Load balancer web-lb" });
  expect(within(sheet).getByText("not reachable")).toBeVisible();
  // 서버의 영어 까닭·경고는 아는 꼴이면 번역한다.
  expect(within(sheet).getByText("No gateway node has physical network ext ready")).toBeVisible();
  expect(
    within(sheet).getByText(
      "the security groups of member NIC 52:54:00:00:00:02 block health checks from 10.20.0.60 to tcp/8080",
    ),
  ).toBeVisible();
  const table = within(sheet).getByRole("table", { name: "Listener tcp/80" });
  expect(within(table).getByText("up")).toBeVisible();
  expect(within(table).getByText("down")).toBeVisible();
  expect(within(table).getByText("missing")).toBeVisible();
  expect(within(table).getByRole("link", { name: "web" })).toHaveAttribute("href", "/vms/web");
  expect(within(sheet).getByText("10.10.0.60 (t1), 10.20.0.60 (t2)")).toBeVisible();
  expect(
    within(sheet).getByText("Health check every 5 s, timeout 3 s, up after 2, down after 3"),
  ).toBeVisible();
});

/** 패널을 열어 고르기 창의 칸을 채우고 적용한다 */
async function apply(user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement) {
  await user.click(within(dialog).getByRole("button", { name: "Apply" }));
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
}

it("creates a load balancer with VM members and says why other interfaces are blocked", async () => {
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB, API, BARE, GOLD] });
  ready([WEB_LB]);
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl("/load-balancers"), async ({ request }) => {
      const body = (await request.json()) as { name: string; spec: Record<string, unknown> };
      sent.push(body);
      return HttpResponse.json(
        {
          id: "019a0f3c-0000-7000-800c-00000000000f",
          name: body.name,
          revision: 3,
          spec: { ...body.spec, vip: "10.10.0.51" },
          status: {},
        },
        {
          status: 201,
          headers: {
            "orbivisor-warning":
              "the security groups of the member NIC 52:54:00:00:00:02 do not admit tcp/80 from clients",
          },
        },
      );
    }),
  );
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Create a load balancer" }));
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  // 이름·VIP 망·VIP는 자동(VIP 망은 첫 후보, VIP는 서버가 다음 빈 주소)
  expect(screen.getByRole("button", { name: /^VIP network: t1/ })).toBeVisible();
  expect(screen.getByRole("button", { name: /^VIP: Automatic/ })).toBeVisible();
  const name = await openPanel(user, "Name");
  await fillIn(user, "Name", "app-lb", name);
  await apply(user, name);

  // 대상 VM은 리스너와 따로 첫 화면에 있고, 고르기 전에는 비어 보인다
  expect(screen.getByRole("button", { name: /^Listener 1: TCP\/80 · Health check/ })).toBeVisible();
  const targets = await openPanel(user, "Member VMs");
  // 라우터의 다른 인터페이스(t2)의 NIC도 된다. 템플릿·IPv4 없는 NIC는 까닭과 함께 막힌다.
  expect(within(targets).getByText("bare #1 (t1, —) — no IPv4 address on t1")).toBeVisible();
  expect(within(targets).getByText("gold #1 (t1, 10.10.0.4) — a template")).toBeVisible();
  expect(within(targets).queryByRole("option", { name: /^gold/ })).not.toBeInTheDocument();
  await choose(user, targets, "api #1 (t2, 10.20.0.2)");
  await fillIn(user, /^Port/, "8080", targets);
  await apply(user, targets);
  expect(screen.getByRole("button", { name: "Member VMs: 1 member · api:8080" })).toBeVisible();

  const external = await openPanel(user, "External VIP");
  await user.click(within(external).getByRole("checkbox", { name: /External VIP on ext/ }));
  await apply(user, external);
  const affinity = await openPanel(user, "Source affinity");
  await fillIn(user, "Source affinity in seconds (optional)", "60", affinity);
  await apply(user, affinity);
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    name: "app-lb",
    spec: {
      network: "t1",
      listeners: [
        {
          protocol: "tcp",
          port: 80,
          members: [{ vm: API.id, mac: "52:54:00:00:00:02", port: 8080 }],
          health: { interval_secs: 5, timeout_secs: 3, rise: 2, fall: 3 },
        },
      ],
      external: { network: "ext" },
      affinity_secs: 60,
    },
  });
  expect(
    await screen.findByText("Created load balancer app-lb with VIP 10.10.0.51."),
  ).toBeInTheDocument();
  expect(
    await screen.findByText(
      "the security groups of member NIC 52:54:00:00:00:02 do not let clients reach tcp/80",
    ),
  ).toBeInTheDocument();
});

it("asks for the VIP network before talking about member VMs", async () => {
  mockLists({ node: [N1], network: [EXT], vm: [WEB] });
  ready([]);
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />, {
    path: "/load-balancers",
    url: "/load-balancers?create=1",
  });
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  const targets = await openPanel(user, "Member VMs");
  expect(within(targets).getByText(/^Choose the VIP network first\./)).toBeVisible();
  expect(within(targets).queryByText(/No VM interface on this router/)).not.toBeInTheDocument();
});

it("checks listeners before sending and adds listeners from the plus tile", async () => {
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB] });
  ready([WEB_LB]);
  const user = userEvent.setup();
  const { container } = renderPage(<LoadBalancersPage />, {
    path: "/load-balancers",
    url: "/load-balancers?create=1",
  });
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  const add = await openPanel(user, "Add a listener");
  // 더하기 칸은 쓰지 않은 다음 포트를 권한다
  expect(within(add).getByLabelText("VIP port")).toHaveValue("443");
  await fillIn(user, "VIP port", "80", add);
  await apply(user, add);
  expect(screen.getByRole("button", { name: /^Listener 2: TCP\/80/ })).toBeVisible();
  // 리스너마다 대상 VM 칸이 있다
  expect(screen.getByRole("button", { name: /^Member VMs of listener 2: / })).toBeVisible();
  await create(user);
  const second = await screen.findByRole("dialog", { name: /^Listener 2/ });
  expect(within(second).getByText("This protocol and port is already a listener.")).toBeVisible();
  await fillIn(user, "VIP port", "8443", second);
  await apply(user, second);
  expect(screen.getByRole("button", { name: /^Listener 2: TCP\/8443/ })).toBeVisible();
  await expectNoAxeViolations(container);
});

it("opens the member panel when a member is wrong", async () => {
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB] });
  ready([]);
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Create a load balancer" }));
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  const targets = await openPanel(user, "Member VMs");
  await user.click(within(targets).getByRole("button", { name: "Add an address" }));
  await fillIn(user, "Address", "nope", targets);
  await apply(user, targets);
  await create(user);
  const again = await screen.findByRole("dialog", { name: "Member VMs" });
  expect(within(again).getByLabelText("Address")).toHaveFocus();
});

it("sets up autoscaling while creating and needs a member VM to clone", async () => {
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB, API] });
  ready([]);
  const sent: { spec: Record<string, unknown> }[] = [];
  server.use(
    http.post(apiUrl("/load-balancers"), async ({ request }) => {
      const body = (await request.json()) as { name: string; spec: Record<string, unknown> };
      sent.push(body);
      return HttpResponse.json(
        { id: "019a0f3c-0000-7000-800c-00000000000e", revision: 1, status: {}, ...body },
        { status: 201 },
      );
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Create a load balancer" }));
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  // 대상 VM이 없으면 켤 수 없다
  expect(screen.getByRole("button", { name: "Autoscaling: Off" })).toBeVisible();
  let autoscale = await openPanel(user, "Autoscaling");
  expect(within(autoscale).getByRole("checkbox", { name: "Turn on autoscaling" })).toBeDisabled();
  await user.keyboard("{Escape}");

  let targets = await openPanel(user, "Member VMs");
  await choose(user, targets, "web #1");
  await apply(user, targets);
  autoscale = await openPanel(user, "Autoscaling");
  await user.click(within(autoscale).getByRole("checkbox", { name: "Turn on autoscaling" }));
  // 대상 VM이 하나면 그것을 고른다
  expect(within(autoscale).getByLabelText("VM to clone")).toHaveValue(WEB.id);
  await fillIn(user, "CPU (% or more)", "80", autoscale);
  await expectNoAxeViolations(container);
  await apply(user, autoscale);
  expect(
    screen.getByRole("button", { name: "Autoscaling: Clones web, up to 3 · CPU 80% or more" }),
  ).toBeVisible();

  // 복제할 VM을 대상에서 빼면 보내지 않고 그 칸을 연다
  targets = await openPanel(user, "Member VMs");
  await choose(user, targets, "web #1");
  await choose(user, targets, "api #1");
  await apply(user, targets);
  await create(user);
  autoscale = await screen.findByRole("dialog", { name: /^Autoscaling/ });
  expect(within(autoscale).getByText("Choose a VM.")).toBeVisible();
  expect(sent).toEqual([]);
  await user.selectOptions(within(autoscale).getByLabelText("VM to clone"), API.id);
  await apply(user, autoscale);
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.spec.autoscale).toEqual({
    enabled: true,
    source: API.id,
    max_clones: 3,
    scale_out: { cpu_percent: 80, minutes: 5 },
    scale_in: { percent: 50, minutes: 10 },
  });
});

it("starts from a preset or from an existing load balancer", async () => {
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB, API] });
  ready([WEB_LB]);
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl("/load-balancers"), async ({ request }) => {
      const body = (await request.json()) as { name: string; spec: Record<string, unknown> };
      sent.push(body);
      return HttpResponse.json(
        {
          id: "019a0f3c-0000-7000-800c-00000000000f",
          name: body.name,
          revision: 1,
          spec: body.spec,
          status: {},
        },
        { status: 201 },
      );
    }),
  );
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  // 비슷하게 만들기: 같은 망·듣개·멤버·바깥 VIP, 이름은 겹치지 않게, 주소는 서버가 다시
  await user.click((await rowMenuItem("web-lb", "Create similar…"))!);
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  expect(screen.getByRole("button", { name: /^Name: web-lb-2/ })).toBeVisible();
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    name: "web-lb-2",
    spec: {
      network: "t1",
      listeners: WEB_LB.spec.listeners,
      external: { network: "ext" },
    },
  });
  await waitFor(() =>
    expect(
      screen.queryByRole("dialog", { name: "Create a load balancer" }),
    ).not.toBeInTheDocument(),
  );

  // 프리셋: HTTPS 443 그대로 넘기기(머리에서 고른다)
  await user.click(screen.getByRole("button", { name: "Create a load balancer" }));
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  await user.selectOptions(screen.getByLabelText("Preset"), "HTTPS 443 passthrough");
  expect(screen.getByRole("button", { name: /^Listener 1: TCP\/443/ })).toBeVisible();
});

it("edits only the changed fields with If-Match and deletes", async () => {
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB, API] });
  ready([WEB_LB]);
  const sent: { method: string; ifMatch: string | null; body?: unknown }[] = [];
  server.use(
    http.patch(apiUrl(`/load-balancers/${WEB_LB.id}`), async ({ request }) => {
      sent.push({
        method: "PATCH",
        ifMatch: request.headers.get("If-Match"),
        body: await request.json(),
      });
      // 서버는 리소스(보기 아님)를 돌려준다.
      return HttpResponse.json({
        id: WEB_LB.id,
        name: WEB_LB.name,
        revision: 10,
        spec: WEB_LB.spec,
        status: {},
      });
    }),
    http.delete(apiUrl(`/load-balancers/${WEB_LB.id}`), ({ request }) => {
      sent.push({ method: "DELETE", ifMatch: request.headers.get("If-Match") });
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Edit web-lb" }));
  await screen.findByRole("dialog", { name: "Edit load balancer web-lb" });
  // 같은 작성기: VIP 망·VIP는 만든 뒤 바꿀 수 없다
  const network = await openPanel(user, "VIP network");
  expect(
    within(network).getByText("This can’t change after the load balancer is created."),
  ).toBeVisible();
  await user.keyboard("{Escape}");
  const description = await openPanel(user, "Description (optional)");
  await user.type(within(description).getByLabelText("Description (optional)"), "front");
  await apply(user, description);
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    method: "PATCH",
    ifMatch: "9",
    body: {
      description: "front",
      listeners: [
        {
          protocol: "tcp",
          port: 80,
          members: [
            { vm: WEB.id, mac: "52:54:00:00:00:01", port: 8080 },
            { vm: API.id, mac: "52:54:00:00:00:02", port: 8080 },
            { ip: "10.10.0.9", port: 8080 },
          ],
          health: { interval_secs: 5, timeout_secs: 3, rise: 2, fall: 3 },
        },
      ],
      affinity_secs: null,
    },
  });
  await user.click((await rowMenuItem("web-lb", "Delete"))!);
  await user.click(await screen.findByRole("button", { name: "Delete" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]).toEqual({ method: "DELETE", ifMatch: "9" });
});

it("reads health apart from the list and translates each of a member's warnings (review 1 I3, M7)", async () => {
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB, API] });
  ready([]);
  const seen: string[] = [];
  const clients =
    "the security groups of the member NIC 52:54:00:00:00:02 do not admit tcp/8080 from clients";
  const health =
    "the security groups of the member NIC 52:54:00:00:00:02 block health checks from 10.20.0.60 to tcp/8080";
  server.use(
    http.get(apiUrl("/load-balancers"), ({ request }) => {
      const live = new URL(request.url).searchParams.get("live") ?? "true";
      seen.push(live);
      // OVN을 읽지 않은 목록에는 건강이 없다(`unchecked`).
      const members = WEB_LB.members.map((m, i) => ({
        ...m,
        ...(live === "false" && { health: "unchecked" }),
        ...(i === 1 && { warning: `${clients}; ${health}` }),
      }));
      return HttpResponse.json({ revision: 9, items: [{ ...WEB_LB, members }] });
    }),
  );
  const user = userEvent.setup();
  const { queryClient } = renderPage(<LoadBalancersPage />);
  const row = (await screen.findByRole("button", { name: "Open load balancer web-lb" })).closest(
    "tr",
  )!;
  // 살아 있는 읽기의 건강이 목록에 얹힌다.
  expect(
    await within(row).findByRole("img", {
      name: "1 up · 1 down · 0 unchecked · 1 missing (of 3)",
    }),
  ).toBeVisible();
  expect(seen).toContain("false");
  expect(seen).toContain("true");
  const lives = seen.filter((s) => s === "true").length;
  const plain = seen.filter((s) => s === "false").length;
  // watch 사건은 목록만 다시 읽는다(SB를 읽지 않음).
  await queryClient.invalidateQueries({ queryKey: ["load-balancers"] });
  await waitFor(() => expect(seen.filter((s) => s === "false").length).toBe(plain + 1));
  expect(seen.filter((s) => s === "true").length).toBe(lives);

  await user.click(within(row).getByRole("button", { name: "Open load balancer web-lb" }));
  const sheet = await screen.findByRole("dialog", { name: "Load balancer web-lb" });
  expect(
    within(sheet).getByText(
      /^the security groups of member NIC 52:54:00:00:00:02 do not let clients reach tcp\/8080; the security groups of member NIC 52:54:00:00:00:02 block health checks/,
    ),
  ).toBeVisible();
});

it("keeps an external VIP on a network the user can't see and sends it only when changed (review 2 #1, m4)", async () => {
  mockLists({ node: [N1], network: [T1, T2], vm: [WEB, API] });
  // 테넌트는 라우터도 외부 네트워크도 읽을 수 없다: 라우터 목록은 비고, 외부 이름은 빈 글이다.
  server.use(
    http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([N1], [N1]))),
    http.get(apiUrl("/routers"), () =>
      HttpResponse.json({
        revision: 9,
        items: [],
        routed: [
          { network: "t1", external: "" },
          { network: "t2", external: "" },
        ],
      }),
    ),
    http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 9, items: [WEB_LB] })),
    ...noCertificates(),
  );
  const sent: unknown[] = [];
  server.use(
    http.patch(apiUrl(`/load-balancers/${WEB_LB.id}`), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json({ ...WEB_LB, revision: 10, status: {} });
    }),
  );
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Edit web-lb" }));
  await screen.findByRole("dialog", { name: "Edit load balancer web-lb" });
  // LB가 가진 외부 네트워크 이름을 보인다.
  const external = await openPanel(user, "External VIP");
  expect(within(external).getByRole("checkbox", { name: /External VIP on ext/ })).toBeChecked();
  await user.keyboard("{Escape}");
  // 라우터를 읽을 수 없어도 다른 인터페이스(t2)의 NIC를 고를 수 있다(서버가 판단).
  const targets = await openPanel(user, "Member VMs");
  expect(within(targets).getByRole("option", { name: "api #1 (t2, 10.20.0.2)" })).toBeVisible();
  await user.keyboard("{Escape}");
  const description = await openPanel(user, "Description (optional)");
  await user.type(within(description).getByLabelText("Description (optional)"), "front");
  await apply(user, description);
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).not.toHaveProperty("external");
  expect(sent[0]).toMatchObject({ description: "front" });

  // 바깥 VIP 주소를 바꾸면 LB의 외부 네트워크로 보낸다.
  await user.click(await screen.findByRole("button", { name: "Edit web-lb" }));
  await screen.findByRole("dialog", { name: "Edit load balancer web-lb" });
  const again = await openPanel(user, "External VIP");
  await fillIn(user, "External VIP address (optional)", "203.0.113.131", again);
  await apply(user, again);
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent[1]).toMatchObject({ external: { network: "ext", ip: "203.0.113.131" } });
});

it("says the router's external network is hidden when creating (review 2 #1)", async () => {
  mockLists({ node: [N1], network: [T1], vm: [] });
  server.use(
    http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([N1], [N1]))),
    http.get(apiUrl("/routers"), () =>
      HttpResponse.json({ revision: 9, items: [], routed: [{ network: "t1", external: "" }] }),
    ),
    http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 9, items: [] })),
    ...noCertificates(),
  );
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Create a load balancer" }));
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  const external = await openPanel(user, "External VIP");
  expect(
    within(external).getByText("External VIP (the router's external network isn't visible to you)"),
  ).toBeVisible();
});

it("shows NIC members of VMs the user can't read without their details (server review 2 m1)", async () => {
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB] });
  const hidden = {
    ...WEB_LB,
    members: [WEB_LB.members[0]!, { listener: "tcp/80", port: 8080, health: "online" as const }],
  };
  ready([hidden]);
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Open load balancer web-lb" }));
  const sheet = await screen.findByRole("dialog", { name: "Load balancer web-lb" });
  const table = within(sheet).getByRole("table", { name: "Listener tcp/80" });
  expect(within(table).getByText("A VM you can't see")).toBeVisible();
  expect(within(table).queryAllByRole("cell", { name: "Address" })).toHaveLength(0);
});

/** 프록시를 켤 수 있는 노드 */
const PROXY_NODE = {
  ...N1,
  status: {
    ...N1.status,
    features: [...(N1.status.features ?? []), "lb-proxy"],
    containers: { ready: true, isolation: { ready: true } },
  },
};

/** 프록시와 HTTP 규칙, 검사할 경로가 있는 부하 분산기 */
const HTTP_LB = {
  ...lbView(
    "http-lb",
    {
      network: "t1",
      vip: "10.10.0.51",
      proxy: { count: 2, vcpus: 1, memory_mib: 256 },
      listeners: [
        {
          protocol: "tcp",
          port: 80,
          members: [{ ip: "10.10.0.9", port: 8080 }],
          health: { interval_secs: 5, timeout_secs: 3, rise: 2, fall: 3, http_path: "/ok" },
          http: {
            rules: [
              {
                hosts: ["a.test", "*.b.test"],
                path_prefix: "/api",
                members: [{ vm: WEB.id, mac: "52:54:00:00:00:01", port: 9000 }],
              },
            ],
          },
        },
      ],
    },
    {
      members: [
        { listener: "tcp/80", ip: "10.10.0.9", port: 8080, health: "unchecked" },
        {
          listener: "tcp/80",
          rule: 1,
          vm: WEB.id,
          vm_name: "web",
          mac: "52:54:00:00:00:01",
          ip: "10.10.0.2",
          port: 9000,
          health: "unchecked",
        },
      ],
    },
  ),
  status: {
    proxy: {
      serving: true,
      failures: 0,
      retry_at: 0,
      vms: [{ vm: API.id, mac: "52:54:00:00:00:02", phase: "in-service", since: 1_790_000_000 }],
    },
  },
};

it("creates a load balancer with proxies and HTTP rules (plan 178-2)", async () => {
  mockLists({ node: [PROXY_NODE], network: [EXT, T1, T2], vm: [WEB, API] });
  ready([]);
  const sent: { spec: Record<string, unknown> }[] = [];
  server.use(
    http.post(apiUrl("/load-balancers"), async ({ request }) => {
      const body = (await request.json()) as { name: string; spec: Record<string, unknown> };
      sent.push(body);
      return HttpResponse.json(
        { id: "019a0f3c-0000-7000-800c-00000000000e", revision: 1, status: {}, ...body },
        { status: 201 },
      );
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Create a load balancer" }));
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  // SDN으로 나누면 HTTP로 읽을 수 없다
  let listener = await openPanel(user, "Listener 1");
  expect(within(listener).getByRole("checkbox", { name: "Read as HTTP" })).toBeDisabled();
  await user.keyboard("{Escape}");

  const mode = await openPanel(user, "How it spreads traffic");
  await user.click(within(mode).getByRole("radio", { name: "Proxies" }));
  await user.clear(within(mode).getByRole("textbox", { name: "Proxies" }));
  await user.type(within(mode).getByRole("textbox", { name: "Proxies" }), "5");
  expect(within(mode).getByText("Use 2 to 4.")).toBeVisible();
  await user.clear(within(mode).getByRole("textbox", { name: "Proxies" }));
  await user.type(within(mode).getByRole("textbox", { name: "Proxies" }), "3");
  await expectNoAxeViolations(container);
  await apply(user, mode);
  expect(
    screen.getByRole("button", {
      name: "How it spreads traffic: 3 proxies · 1 vCPU · 256 MiB",
    }),
  ).toBeVisible();

  listener = await openPanel(user, "Listener 1");
  await user.click(within(listener).getByRole("checkbox", { name: "Read as HTTP" }));
  await fillIn(user, "Path to check (optional)", "/healthz", listener);
  await apply(user, listener);

  const targets = await openPanel(user, "Member VMs");
  await user.click(within(targets).getByRole("button", { name: "Add a rule" }));
  const rule = within(targets).getByRole("group", { name: "Rule 1" });
  expect(within(rule).getByText("Give a host or a path.")).toBeVisible();
  await fillIn(user, "Hosts", "bad host_name", rule);
  expect(within(rule).getByText(/^Use a host name/)).toBeVisible();
  await fillIn(user, "Hosts", "www.a.test, *.b.test", rule);
  await fillIn(user, "Path", "/api", rule);
  await choose(user, rule, "web #1");
  await expectNoAxeViolations(container);
  await apply(user, targets);
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]!.spec).toEqual({
    network: "t1",
    proxy: { count: 3, vcpus: 1, memory_mib: 256 },
    listeners: [
      {
        protocol: "tcp",
        port: 80,
        health: { interval_secs: 5, timeout_secs: 3, rise: 2, fall: 3, http_path: "/healthz" },
        http: {
          rules: [
            {
              hosts: ["www.a.test", "*.b.test"],
              path_prefix: "/api",
              members: [{ vm: WEB.id, mac: "52:54:00:00:00:01", port: 80 }],
            },
          ],
        },
      },
    ],
  });
});

it("says why proxies can't be chosen", async () => {
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB, API] });
  ready([]);
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Create a load balancer" }));
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  const mode = await openPanel(user, "How it spreads traffic");
  expect(within(mode).getByRole("radio", { name: "Proxies" })).toBeDisabled();
  expect(within(mode).getByText(/Available once every node runs this version/)).toBeVisible();
});

it("shows proxies and rules, and keeps the rules when something else is edited", async () => {
  mockLists({ node: [PROXY_NODE], network: [EXT, T1, T2], vm: [WEB, API] });
  ready([HTTP_LB]);
  const bodies: Record<string, unknown>[] = [];
  server.use(
    http.patch(apiUrl(`/load-balancers/${HTTP_LB.id}`), async ({ request }) => {
      bodies.push((await request.json()) as Record<string, unknown>);
      return HttpResponse.json({ ...HTTP_LB, revision: 10 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Open load balancer http-lb" }));
  const sheet = await screen.findByRole("dialog", { name: "Load balancer http-lb" });
  const rule = await within(sheet).findByRole("region", { name: "Rule 1 a.test, *.b.test /api" });
  expect(within(rule).getByRole("link", { name: "web" })).toBeVisible();
  expect(within(rule).getByText("checked by proxies")).toBeVisible();
  const proxies = await within(sheet).findByRole("table", { name: "Proxy VMs" });
  expect(await within(proxies).findByRole("link", { name: "api" })).toBeVisible();

  await user.click(within(sheet).getByRole("button", { name: "Edit" }));
  await screen.findByRole("dialog", { name: "Edit load balancer http-lb" });
  const description = await openPanel(user, "Description (optional)");
  await user.type(within(description).getByLabelText("Description (optional)"), "x");
  await apply(user, description);
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0]!.listeners).toEqual(HTTP_LB.spec.listeners);
  expect(bodies[0]).not.toHaveProperty("proxy");

  // 규칙이 있는데 SDN으로 바꾸면 규칙을 몰래 버리지 않고 막는다
  await user.click(await screen.findByRole("button", { name: "Edit" }));
  await screen.findByRole("dialog", { name: "Edit load balancer http-lb" });
  const mode = await openPanel(user, "How it spreads traffic");
  await user.click(within(mode).getByRole("radio", { name: "SDN" }));
  expect(within(mode).getByText(/^A listener uses HTTP/)).toBeVisible();
});

const OWN = "019a0f3c-0000-7000-800d-000000000001";
const HIDDEN = "019a0f3c-0000-7000-800d-000000000002";
const TLS_NODE = {
  ...PROXY_NODE,
  status: { ...PROXY_NODE.status, features: [...PROXY_NODE.status.features, "lb-tls"] },
};
/** 올린 인증서 하나를 답하는 목록 */
function withOwnCertificate() {
  server.use(
    http.get(apiUrl("/tls-certificates"), () =>
      HttpResponse.json({
        revision: 9,
        items: [
          {
            id: OWN,
            name: "own",
            revision: 3,
            labels: {},
            spec: { chain_pem: "C" },
            status: {},
            names: ["www.a.test"],
            not_before: 0,
            not_after: 1_990_000_000,
          },
        ],
      }),
    ),
  );
}

it("creates an HTTPS listener with a certificate and a redirect (plan 178-3)", async () => {
  mockLists({ node: [TLS_NODE], network: [EXT, T1, T2], vm: [WEB, API] });
  ready([]);
  withOwnCertificate();
  const sent: { spec: Record<string, unknown> }[] = [];
  server.use(
    http.post(apiUrl("/load-balancers"), async ({ request }) => {
      const body = (await request.json()) as { name: string; spec: Record<string, unknown> };
      sent.push(body);
      return HttpResponse.json(
        { id: "019a0f3c-0000-7000-800c-00000000000e", revision: 1, status: {}, ...body },
        { status: 201 },
      );
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Create a load balancer" }));
  await screen.findByRole("dialog", { name: "Create a load balancer" });
  let listener = await openPanel(user, "Listener 1");
  expect(within(listener).getByRole("checkbox", { name: "Accept TLS (HTTPS)" })).toBeDisabled();
  await user.keyboard("{Escape}");
  const mode = await openPanel(user, "How it spreads traffic");
  await user.click(within(mode).getByRole("radio", { name: "Proxies" }));
  await apply(user, mode);

  // 80은 HTTPS로 보내기만 한다. 443에 TLS 리스너가 없으면 막는다.
  listener = await openPanel(user, "Listener 1");
  await user.click(within(listener).getByRole("checkbox", { name: "Read as HTTP" }));
  await user.click(within(listener).getByRole("checkbox", { name: "Send every request to HTTPS" }));
  expect(within(listener).getByText(/^Add a listener that accepts TLS/)).toBeVisible();
  await apply(user, listener);

  listener = await openPanel(user, "Add a listener");
  expect(within(listener).getByLabelText("VIP port")).toHaveValue("443");
  await apply(user, listener);
  listener = await openPanel(user, "Listener 2");
  await user.click(within(listener).getByRole("checkbox", { name: "Accept TLS (HTTPS)" }));
  expect(within(listener).getByText("Choose at least one certificate.")).toBeVisible();
  await choose(user, listener, "own");
  await user.selectOptions(within(listener).getByLabelText("Lowest TLS version"), "1.3");
  await expectNoAxeViolations(container);
  await apply(user, listener);
  await create(user);
  await waitFor(() => expect(sent).toHaveLength(1));
  const listeners = sent[0]!.spec.listeners as Record<string, unknown>[];
  expect(listeners[0]!.http).toEqual({ rules: [], redirect_https: true });
  expect(listeners[1]).toMatchObject({
    port: 443,
    tls: { certificates: [{ uploaded: OWN }], min_version: "1.3" },
  });
});

it("shows certificates and keeps the ones the user can't see when editing", async () => {
  const lb = {
    ...HTTP_LB,
    spec: {
      ...HTTP_LB.spec,
      listeners: [
        { protocol: "tcp", port: 80, http: { rules: [], redirect_https: true } },
        {
          protocol: "tcp",
          port: 443,
          members: [{ ip: "10.10.0.9", port: 8080 }],
          tls: { certificates: [{ acme: HIDDEN }, { uploaded: OWN }], min_version: "1.2" },
        },
      ],
    },
    members: [],
    certificates: [
      { listener: "tcp/443", certificate: { acme: HIDDEN }, state: "waiting" },
      {
        listener: "tcp/443",
        certificate: { uploaded: OWN },
        name: "own",
        state: "ready",
        not_after: 1_990_000_000,
      },
    ],
  };
  mockLists({ node: [TLS_NODE], network: [EXT, T1, T2], vm: [WEB, API] });
  ready([lb]);
  withOwnCertificate();
  const bodies: Record<string, unknown>[] = [];
  server.use(
    http.patch(apiUrl(`/load-balancers/${lb.id}`), async ({ request }) => {
      bodies.push((await request.json()) as Record<string, unknown>);
      return HttpResponse.json({ ...lb, revision: 10 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<LoadBalancersPage />);
  await user.click(await screen.findByRole("button", { name: "Open load balancer http-lb" }));
  const sheet = await screen.findByRole("dialog", { name: "Load balancer http-lb" });
  expect(await within(sheet).findByText("Sends every request to HTTPS.")).toBeVisible();
  const certs = within(sheet).getByRole("list", { name: "Certificates" });
  expect(within(certs).getByText("A certificate you can't see")).toBeVisible();
  expect(within(certs).getByText("Being issued")).toBeVisible();
  expect(within(certs).getByText("own")).toBeVisible();

  await user.click(within(sheet).getByRole("button", { name: "Edit" }));
  await screen.findByRole("dialog", { name: "Edit load balancer http-lb" });
  const description = await openPanel(user, "Description (optional)");
  await user.type(within(description).getByLabelText("Description (optional)"), "x");
  await apply(user, description);
  await user.click(screen.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(bodies).toHaveLength(1));
  expect(bodies[0]!.listeners).toEqual(lb.spec.listeners);
});
