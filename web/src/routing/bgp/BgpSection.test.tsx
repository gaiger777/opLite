import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { MASK, bgpErrors, bgpForm, peerExample, toBgp } from "@/routing/bgp/form";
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
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const N1 = sdnNode(1, readyChassis(1, "leader"));
const EXT = providerNetwork("ext", "ext", [{ cidr: "203.0.113.0/24", gateway: "203.0.113.1" }]);
const T1 = sdnNetwork("t1", [{ cidr: "10.10.0.0/24" }]);
const BGP = {
  asn: 65010,
  neighbors: [
    { address: "203.0.113.1", asn: 65000, password: MASK, description: "tor1" },
    { address: "203.0.113.2", asn: 65000, bfd: false },
  ],
  advertise: { subnets: ["10.10.0.0/24"] },
  accept: ["0.0.0.0/0"],
};
const SPEC = {
  external: { network: "ext", ips: ["203.0.113.100"], snat: false },
  interfaces: [{ network: "t1" }],
};
const ON = routerView(
  "r1",
  { ...SPEC, bgp: BGP },
  {
    advertised: ["10.10.0.0/24", "203.0.113.50/32"],
    bgp_state: {
      node: "node-a",
      sessions: [
        { neighbor: "203.0.113.1", established: true, since: 1790000000, received: 1, sent: 2 },
        { neighbor: "203.0.113.2", established: false, since: 1790000000, received: 0, sent: 0 },
      ],
    },
  },
);
const OFF = routerView("r1", SPEC);

async function open(router: Router, principal = ADMIN) {
  mockLists({ node: [N1], network: [EXT, T1] });
  const sent: unknown[] = [];
  server.use(
    http.get(apiUrl("/sdn"), () => HttpResponse.json(sdnView([N1], [N1]))),
    http.get(apiUrl("/routers"), () =>
      HttpResponse.json({ revision: 9, items: [router], routed: [] }),
    ),
    http.get(apiUrl("/routers/:key"), () => HttpResponse.json(router)),
    http.patch(apiUrl("/routers/:key"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(router);
    }),
  );
  const user = userEvent.setup();
  renderPage(<RoutersPage />, { as: principal });
  await user.click(await screen.findByRole("button", { name: "Open router r1" }));
  return { user, sent };
}

it("shows the sessions, what is advertised and an example without the password", async () => {
  const { user } = await open(ON);
  const section = await screen.findByRole("region", { name: "BGP" });
  const rows = within(section).getAllByRole("row");
  expect(rows[1]).toHaveTextContent(/203\.0\.113\.1.*65000.*Established/);
  expect(rows[2]).toHaveTextContent(/203\.0\.113\.2.*65000.*Down/);
  expect(section).toHaveTextContent("10.10.0.0/24, 203.0.113.50/32");
  expect(section).toHaveTextContent("node-a");
  await user.click(within(section).getByText("Physical router example"));
  expect(section).toHaveTextContent("neighbor 203.0.113.100 remote-as 65010");
  expect(section).not.toHaveTextContent(MASK);
  await expectNoAxeViolations(section);
});

it("sets up BGP and checks the fields first", async () => {
  const { user, sent } = await open(OFF);
  const section = await screen.findByRole("region", { name: "BGP" });
  await user.click(within(section).getByRole("button", { name: "Set up BGP" }));
  await user.click(within(section).getByRole("button", { name: "Save" }));
  expect(within(section).getByText("Enter the physical router's address.")).toBeInTheDocument();
  expect(sent).toHaveLength(0);
  const asns = within(section).getAllByLabelText("AS number");
  await user.type(asns[0]!, "65010");
  await user.type(asns[1]!, "65000");
  await user.type(within(section).getByLabelText("Address"), "203.0.113.1");
  await user.click(within(section).getByRole("checkbox", { name: "10.10.0.0/24 (t1)" }));
  await user.type(within(section).getByLabelText("Accepted prefixes"), "0.0.0.0/0");
  await expectNoAxeViolations(section);
  await user.click(within(section).getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(sent).toEqual([
      {
        bgp: {
          asn: 65010,
          neighbors: [{ address: "203.0.113.1", asn: 65000 }],
          advertise: { subnets: ["10.10.0.0/24"] },
          accept: ["0.0.0.0/0"],
        },
      },
    ]),
  );
});

it("turns BGP off after a confirmation", async () => {
  const { user, sent } = await open(ON);
  const section = await screen.findByRole("region", { name: "BGP" });
  await user.click(within(section).getByRole("button", { name: "Turn off" }));
  const dialog = await screen.findByRole("alertdialog");
  await user.click(within(dialog).getByRole("button", { name: "Turn off" }));
  await waitFor(() => expect(sent).toEqual([{ bgp: null }]));
});

it("lets only the cluster administrator change it", async () => {
  await open(ON, { ...ADMIN, name: "view", role: "viewer" });
  const section = await screen.findByRole("region", { name: "BGP" });
  expect(within(section).queryByRole("button", { name: "Edit" })).toBeNull();
  expect(within(section).queryByRole("button", { name: "Turn off" })).toBeNull();
});

it("keeps a stored password only while the neighbor stays the same", () => {
  const form = bgpForm(BGP);
  expect(bgpErrors(form)).toEqual({});
  expect(toBgp(form)).toEqual(BGP);
  form.neighbors[0]!.asn = "65001";
  expect(bgpErrors(form)).toEqual({ "0.password": "routerBgp.errors.passwordAgain" });
  form.neighbors[1]!.address = "203.0.113.1";
  expect(bgpErrors(form)["1.address"]).toBe("routerBgp.errors.duplicate");
  expect(bgpErrors({ ...form, asn: "23456", accept: "x" })).toMatchObject({
    asn: "routerBgp.errors.asn",
    accept: "routerBgp.errors.accept",
  });
  expect(peerExample(BGP, BGP.neighbors[0]!, ["203.0.113.100"])).toContain("password <password>");
  expect(peerExample(BGP, BGP.neighbors[0]!, ["2001:db8::5"])).toBe("");
});
