import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { WireCard } from "@/sdn/WireCard";
import { expectNoAxeViolations } from "@/test/axe";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const node = (n: number, stage: string) => ({
  id: `id-${n}`,
  name: `node-${n}`,
  report: { stage, underlay_mtu: 1500 },
});
const OFF = {
  enabled: false,
  stage: "off",
  nodes: [node(1, "off"), node(2, "off")],
  blocked: [],
  warnings: [
    { kind: "small_mtu", nodes: ["id-1"], recommended: 1580 },
    { kind: "ca_key_not_locked" },
  ],
};

function show(first: object, next: object = first, admin = true) {
  let view = first;
  const posted: unknown[] = [];
  server.use(
    http.get(apiUrl("/cluster/wire-encryption"), () => HttpResponse.json(view)),
    http.post(apiUrl("/cluster/wire-encryption"), async ({ request }) => {
      posted.push(await request.json());
      view = next;
      return HttpResponse.json(view);
    }),
  );
  return { ...renderPage(<WireCard admin={admin} />), posted };
}

it("turns encryption on and shows the node that holds it up", async () => {
  const { container, posted } = show(OFF, {
    ...OFF,
    enabled: true,
    stage: "keys",
    nodes: [node(1, "keys"), node(2, "keys")],
    blocked: [{ node: "id-1", reason: { kind: "unreachable", peers: ["id-2"] } }],
  });
  expect(await screen.findByText(/MTU of node-1 is below 1580/)).toBeInTheDocument();
  expect(screen.getByText(/CA key is not locked/)).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Turn on" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(posted).toEqual([]);
  await userEvent.click(within(dialog).getByRole("button", { name: "Turn on" }));
  expect(await screen.findByText("Turning on")).toBeInTheDocument();
  expect(posted).toEqual([{ enabled: true }]);
  expect(screen.getByText(/No tunnel to node-2/)).toBeInTheDocument();
  await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  await expectNoAxeViolations(container);
});

it("asks before turning encryption off", async () => {
  const on = {
    ...OFF,
    enabled: true,
    stage: "enforced",
    nodes: [node(1, "enforced"), node(2, "enforced")],
    warnings: [],
  };
  const { posted } = show(on, { ...on, enabled: false });
  await userEvent.click(await screen.findByRole("button", { name: "Turn off" }));
  const dialog = await screen.findByRole("alertdialog");
  await userEvent.click(within(dialog).getByRole("button", { name: "Turn off" }));
  expect(await screen.findByText("Turning off")).toBeInTheDocument();
  expect(posted).toEqual([{ enabled: false, confirm: "disable" }]);
});

it("does not offer to turn on while a node cannot encrypt, or to a reader", async () => {
  const blocked = [{ node: "id-2", reason: { kind: "unsupported", cause: "no_tool" } }];
  const { unmount } = show({ ...OFF, blocked });
  expect(await screen.findByText(/wireguard-tools/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Turn on" })).toBeDisabled();
  unmount();
  show(OFF, OFF, false);
  expect(await screen.findByText("Off")).toBeInTheDocument();
  expect(screen.queryByRole("button")).not.toBeInTheDocument();
});
