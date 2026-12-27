// 화면마다 미리 보기 단추가 저장할 것과 같은 바뀜을 보내는지(계획 180)
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { LoadBalancersPage } from "@/lb/LoadBalancersPage";
import { NodesPage } from "@/nodes/NodesPage";
import { FloatingIpsPage } from "@/routing/FloatingIpsPage";
import { RoutersPage } from "@/routing/RoutersPage";
import {
  floatingIpView,
  lbView,
  providerNetwork,
  readyChassis,
  routerView,
  sdnNetwork,
  sdnNode,
  sdnView,
  vm,
} from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

const BASE = sdnNode(1, readyChassis(1, "leader"));
const N1 = { ...BASE, status: { ...BASE.status, features: ["flow-observe"] } };
const EXT = providerNetwork("ext", "ext", [{ cidr: "203.0.113.0/24", gateway: "203.0.113.1" }]);
const T1 = sdnNetwork("t1", [{ cidr: "10.10.0.0/24" }]);
const T2 = sdnNetwork("t2", [{ cidr: "10.20.0.0/24" }]);
const R1 = routerView("r1", {
  external: { network: "ext", ips: ["203.0.113.100"] },
  interfaces: [{ network: "t1" }, { network: "t2" }],
});
const MAC = "52:54:00:00:00:01";
const PLAIN = vm("web", "running");
const WEB = {
  ...PLAIN,
  spec: { ...PLAIN.spec, nics: [{ network: "t1", model: "virtio" as const, mac: MAC }] },
};
const FIP = floatingIpView(
  "203.0.113.120",
  "ext",
  { kind: "distributed", node: "node-a" },
  { target: { vm: WEB.id, mac: MAC }, vm_name: "web" },
);
const LB = lbView("web-lb", { network: "t1", vip: "10.10.0.50", listeners: [] }, {});

let sent: { changes: unknown[] }[];

beforeEach(() => {
  sent = [];
  mockLists({ node: [N1], network: [EXT, T1, T2], vm: [WEB] });
  server.use(
    http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([N1], [N1]))),
    http.get(apiUrl("/cluster"), () => HttpResponse.json({ name: "c", nodes: 1 })),
    http.get(apiUrl("/routers"), () =>
      HttpResponse.json({ revision: 9, items: [R1], routed: [{ network: "t1", external: "ext" }] }),
    ),
    http.get(apiUrl("/routers/:key"), () => HttpResponse.json(R1)),
    http.get(apiUrl("/floating-ips"), () => HttpResponse.json({ revision: 9, items: [FIP] })),
    http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 9, items: [LB] })),
    http.post(apiUrl("/rehearsals"), async ({ request }) => {
      sent.push((await request.json()) as { changes: unknown[] });
      return HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 });
    }),
  );
});

/** 열린 확인 창에서 미리 보기를 누르고 보낸 바뀜 */
async function preview(button = "Preview"): Promise<unknown> {
  const ask = await screen.findByRole("alertdialog");
  await userEvent.click(await within(ask).findByRole("button", { name: button }));
  await waitFor(() => expect(sent).toHaveLength(1));
  return sent[0]!.changes;
}

it("previews taking an interface off a router", async () => {
  renderPage(<RoutersPage />);
  await screen.findByRole("button", { name: "Open router r1" });
  const sheet = async () => {
    await userEvent.click(screen.getByRole("button", { name: "Open router r1" }));
    return screen.findByRole("dialog", { name: "Router r1" });
  };
  await userEvent.click(within(await sheet()).getByRole("button", { name: "Remove interface t1" }));
  expect(await preview()).toEqual([
    { router: { name: "r1", spec: { ...R1.spec, interfaces: [{ network: "t2" }] } } },
  ]);
});

it("previews detaching and deleting a floating IP", async () => {
  renderPage(<FloatingIpsPage />);
  await userEvent.click(await screen.findByRole("button", { name: `Detach ${FIP.name}` }));
  expect(await preview()).toEqual([
    { floating_ip: { name: FIP.name, spec: { ...FIP.spec, target: undefined } } },
  ]);
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  sent.length = 0;
  await userEvent.click((await rowMenuItem(FIP.name, "Delete"))!);
  expect(await preview()).toEqual([{ floating_ip: { name: FIP.name } }]);
});

it("previews deleting a load balancer", async () => {
  renderPage(<LoadBalancersPage />);
  await screen.findByText("web-lb");
  await userEvent.click((await rowMenuItem("web-lb", "Delete"))!);
  expect(await preview()).toEqual([{ load_balancer: { name: "web-lb" } }]);
});

it("previews turning a node off", async () => {
  renderPage(<NodesPage />);
  await screen.findAllByText(N1.name);
  await userEvent.click(screen.getByRole("button", { name: `Actions for ${N1.name}` }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Drain node…" }));
  expect(await preview("Preview turning this node off")).toEqual([
    { node_off: { node: N1.id, remove: false } },
  ]);
});
