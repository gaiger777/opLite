import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import {
  type MirrorValues,
  mirrorErrors,
  mirrorSpec,
  mirrorState,
  type PortMirror,
} from "@/sdn/mirrors/api";
import { PortMirrorsPage } from "@/sdn/mirrors/PortMirrorsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE as NODE_FIXTURE, vm as makeVm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const nics = (last: number) => [
  { network: "user", model: "virtio" as const, mac: `52:54:00:00:01:0${last}` },
  { network: "net-1", model: "virtio" as const, mac: `52:54:00:00:02:0${last}` },
];
const vm = (name: string, last: number) => {
  const v = makeVm(name, "running");
  return { ...v, spec: { ...v.spec, nics: nics(last) } };
};
const WEB = vm("web", 1);
const IDS = vm("ids", 2);
const NODE = {
  ...NODE_FIXTURE,
  name: "n1",
  status: { ...NODE_FIXTURE.status, features: ["port-mirror"] },
};
const MIRROR: PortMirror = {
  id: "019a0f3c-0000-7000-8000-0000000000aa",
  name: "watch-web",
  revision: 4,
  labels: {},
  spec: {
    source: { vms: [WEB.id], recursive: true },
    direction: "both",
    destination: { kind: "vm", vm: IDS.id, mac: "52:54:00:00:02:02" },
    limit_mbps: 500,
    vni: 77,
  },
  expired: false,
  nics: 1,
  skipped: [],
  nodes: [{ node: NODE.id, nics: 0, error: { kind: "destination_stopped" } }],
};

function serve(items: PortMirror[]) {
  mockLists({ vm: [WEB, IDS], node: [NODE] });
  const sent: { method: string; match: string | null; body: unknown }[] = [];
  const record = async ({ request }: { request: Request }) => {
    const text = await request.text();
    sent.push({
      method: request.method,
      match: request.headers.get("If-Match"),
      body: text && JSON.parse(text),
    });
    return request.method === "DELETE"
      ? new HttpResponse(null, { status: 204 })
      : HttpResponse.json(MIRROR);
  };
  server.use(
    http.get(apiUrl("/port-mirrors"), () => HttpResponse.json({ revision: 9, items })),
    http.post(apiUrl("/port-mirrors"), record),
    http.put(apiUrl(`/port-mirrors/${MIRROR.id}`), record),
    http.delete(apiUrl(`/port-mirrors/${MIRROR.id}`), record),
  );
  return sent;
}

it("shows why a mirror does not copy, and changes only the limit with If-Match", async () => {
  const sent = serve([MIRROR]);
  const user = userEvent.setup();
  const { container } = renderPage(<PortMirrorsPage />);
  const row = await screen.findByRole("row", { name: /watch-web/ });
  expect(within(row).getByText("Failed")).toBeVisible();
  expect(await within(row).findByText("n1: The destination VM is not running.")).toBeVisible();
  expect(await within(row).findByText("ids · NIC 2")).toBeVisible();
  await expectNoAxeViolations(container);

  await user.click(within(row).getByRole("button", { name: /^Edit/ }));
  const sheet = await screen.findByRole("dialog", { name: "Edit watch-web" });
  const limit = within(sheet).getByLabelText("Limit per node (Mbit/s)");
  await user.clear(limit);
  await user.type(limit, "200");
  await user.click(within(sheet).getByRole("button", { name: "Save" }));
  await screen.findByText("watch-web saved");
  expect(sent).toEqual([
    {
      method: "PUT",
      match: "4",
      body: { labels: {}, spec: { ...MIRROR.spec, limit_mbps: 200 } },
    },
  ]);
});

it("adds a mirror to a sensor VM, offering only NICs that can be copied", async () => {
  const sent = serve([]);
  const user = userEvent.setup();
  renderPage(<PortMirrorsPage />);
  await user.click(await screen.findByRole("button", { name: "Add port mirror" }));
  const sheet = await screen.findByRole("dialog", { name: "Add port mirror" });
  const submit = within(sheet).getByRole("button", { name: "Add port mirror" });
  await user.click(submit);
  expect(within(sheet).getByText("Select a source.")).toBeVisible();
  await user.type(within(sheet).getByLabelText("Name"), "m1");
  await user.selectOptions(
    await within(sheet).findByLabelText("VM", { selector: "#mirror-source-target" }),
    WEB.id,
  );
  expect(within(within(sheet).getByLabelText("Source NIC")).getAllByRole("option")).toHaveLength(2);
  await user.selectOptions(within(sheet).getByLabelText("VM", { selector: "#mirror-vm" }), IDS.id);
  await user.click(submit);
  await screen.findByText("m1 added");
  expect(sent[0]?.body).toEqual({
    name: "m1",
    spec: {
      source: { vms: [WEB.id], recursive: true },
      destination: { kind: "vm", vm: IDS.id, mac: "52:54:00:00:02:02" },
      direction: "both",
      limit_mbps: 1000,
    },
  });
});

it("checks the collector fields and keeps the end time unless a new one is given", () => {
  const v: MirrorValues = {
    scope: { kind: "network", id: "n" },
    sourceMac: "",
    to: "collector",
    vm: "",
    mac: "",
    address: "192.0.2.256",
    protocol: "erspan",
    session: "1024",
    direction: "in",
    limit: "0",
    hours: "",
  };
  expect(Object.values(mirrorErrors(v, false)).filter(Boolean)).toHaveLength(3);
  const good = { ...v, address: "192.0.2.9", protocol: "gre" as const, limit: "10" };
  expect(Object.values(mirrorErrors(good, false)).filter(Boolean)).toEqual([]);
  expect(mirrorSpec(good).destination).toEqual({
    kind: "collector",
    address: "192.0.2.9",
    protocol: "gre",
    id: 1024,
  });
  const from = { ...MIRROR.spec, until: 5000 };
  expect(mirrorSpec(good, from, 0).until).toBe(5000);
  expect(mirrorSpec({ ...good, hours: "2" }, from, 0).until).toBe(7200);
});

it("tells copying, idle and ended mirrors apart", () => {
  const nodes = [{ node: "a", nics: 1 }];
  expect(mirrorState({ ...MIRROR, nodes })).toBe("active");
  expect(mirrorState({ ...MIRROR, nodes: [] })).toBe("idle");
  expect(mirrorState({ ...MIRROR, expired: true })).toBe("expired");
});
