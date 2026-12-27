import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { useState } from "react";

import type { Change, Rehearsal } from "@/rehearsal/api";
import { RehearseButton } from "@/rehearsal/RehearseButton";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const OBSERVES = { ...NODE, status: { ...NODE.status, features: ["flow-observe"] } };
const ROUTER: Change[] = [{ router: { name: "r1" } }];

function answer(over: Partial<Rehearsal> = {}): Rehearsal {
  return {
    revision: 1,
    window: { from: 0, to: 1 },
    verdict: "clear",
    refused: [],
    cut: [],
    changed: [],
    more: 0,
    opened: 0,
    vms: [],
    hidden_vms: 0,
    hidden_harmed: 0,
    unknown: {
      unobserved_nics: 0,
      partly_observed_nics: 0,
      unrecorded_lbs: 0,
      hidden_nics: 0,
      flows: 0,
      incomplete_nodes: [],
      truncated: false,
    },
    ...over,
  };
}

function serve(reply: () => Response) {
  const sent: unknown[] = [];
  mockLists({ node: [OBSERVES] });
  server.use(
    http.post(apiUrl("/rehearsals"), async ({ request }) => {
      sent.push(await request.json());
      return reply();
    }),
  );
  return sent;
}

it("never shows a partial answer as fine", async () => {
  const partial = answer({
    verdict: "partial",
    hidden_vms: 1,
    hidden_harmed: 1,
    unknown: {
      unobserved_nics: 3,
      partly_observed_nics: 4,
      unrecorded_lbs: 1,
      hidden_nics: 2,
      flows: 1,
      incomplete_nodes: ["node-b"],
      truncated: true,
    },
  });
  const sent = serve(() => HttpResponse.json(partial));
  const { container } = renderPage(<RehearseButton changes={ROUTER} />);
  await userEvent.click(await screen.findByRole("button", { name: "Preview" }));
  const verdict = await screen.findByText(/not everything could be checked/);
  expect(verdict.closest("[class*=success]")).toBeNull();
  for (const text of [
    "3 NICs were not observed in this period",
    "4 NICs were observed for only part of this period",
    "1 load balancer with members whose traffic is not recorded",
    "2 NICs of VMs whose flows you cannot see",
    "1 VM you cannot see stops or loses protection",
    "1 connection path we cannot trace",
    "1 VM you cannot see",
    "No answer from: node-b",
    /left out because there are too many/,
  ]) {
    expect(screen.getByText(text)).toBeVisible();
  }
  expect(sent).toEqual([{ changes: ROUTER }]);
  await expectNoAxeViolations(container);
});

it("is not green when the cluster could not lose one more node", async () => {
  serve(() =>
    HttpResponse.json(
      answer({
        vms: [{ vm: "v1", vm_name: "db", effect: "moves" }],
        readiness: {
          level: "insufficient",
          spare_mib: 0,
          nodes: [
            {
              node: "n1",
              name: "node-b",
              level: "insufficient",
              ha_vms: 1,
              spare_mib: 0,
              stranded: [{ vm: "v1", vm_name: "db", reason: "no room" }],
            },
          ],
        } as Rehearsal["readiness"],
      }),
    ),
  );
  renderPage(<RehearseButton changes={ROUTER} />);
  await userEvent.click(await screen.findByRole("button", { name: "Preview" }));
  const verdict = await screen.findByText("No traffic from the last 7 days is cut.");
  expect(verdict.closest("[class*=success]")).toBeNull();
  expect(document.querySelector('[data-level="insufficient"]')).toHaveTextContent("node-b");
  // 가는 노드를 볼 수 없으면 이름 없이
  expect(screen.getByText("db").closest("li")).toHaveTextContent("db — Moves to another node");
});

it("lists refusals first, then cut traffic with both ends, the port and the reason", async () => {
  serve(() =>
    HttpResponse.json(
      answer({
        verdict: "impact",
        refused: [{ change: 0, code: "fip_in_use", message: "f1 needs it" }],
        cut: [
          {
            from: { address: "10.0.0.5/32", name: "web" },
            to: { address: "10.0.1.9/32", peer: { kind: "vm_hidden" } },
            proto: 6,
            port: 5432,
            count: 7,
            last_ms: 1_700_000_000_000,
            reason: "no_route",
          },
        ],
        vms: [
          { vm: "v1", vm_name: "db", effect: "moves", to: "node-b" },
          { vm: "v2", vm_name: "old", effect: "left_behind" },
        ],
      }),
    ),
  );
  renderPage(<RehearseButton changes={ROUTER} />);
  await userEvent.click(await screen.findByRole("button", { name: "Preview" }));
  const refused = await screen.findByText(/Saving now would be refused: .*f1 needs it/);
  const table = screen.getByRole("table", { name: "1 connection path is cut" });
  expect(refused.compareDocumentPosition(table)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  const row = within(table).getAllByRole("row")[1]!;
  for (const text of ["web", "10.0.0.5", "A VM you cannot see", "TCP 5432", "No route"]) {
    expect(within(row).getByText(text)).toBeVisible();
  }
  expect(screen.getByText("db").closest("li")).toHaveTextContent("db — Moves to node-b");
  expect(screen.getByText("old").closest("li")).toHaveTextContent("Stays on this node");
});

it("drops the old answer when the input changes and waits for valid input", async () => {
  serve(() => HttpResponse.json(answer()));
  function Form() {
    const [changes, setChanges] = useState<Change[] | null>(ROUTER);
    return (
      <>
        <RehearseButton changes={changes} />
        <button onClick={() => setChanges(null)}>break the input</button>
      </>
    );
  }
  renderPage(<Form />);
  await userEvent.click(await screen.findByRole("button", { name: "Preview" }));
  expect(await screen.findByText("No traffic from the last 7 days is cut.")).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "break the input" }));
  expect(screen.queryByText("No traffic from the last 7 days is cut.")).toBeNull();
  expect(await screen.findByRole("button", { name: "Preview" })).toBeDisabled();
});

it("says why when the user may not ask", async () => {
  serve(() => HttpResponse.json({ code: "forbidden", message: "no" }, { status: 403 }));
  renderPage(<RehearseButton changes={ROUTER} />);
  await userEvent.click(await screen.findByRole("button", { name: "Preview" }));
  expect(await screen.findByRole("alert")).toBeVisible();
});

it("is not offered on a cluster that does not observe flows", async () => {
  mockLists({ node: [NODE] });
  renderPage(
    <>
      <RehearseButton changes={ROUTER} />
      <p>ready</p>
    </>,
  );
  await screen.findByText("ready");
  await vi.waitFor(() => expect(screen.queryByRole("button", { name: "Preview" })).toBeNull());
});
