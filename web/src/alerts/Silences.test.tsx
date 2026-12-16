import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { AlertsPage } from "@/alerts/AlertsPage";
import { draftFor, matcherParts, silenceBody, silenceState, sortSilences } from "@/alerts/silences";
import type { AlertSilence } from "@/alerts/silences";
import { expectNoAxeViolations } from "@/test/axe";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const NOW = Date.now();

const ALERT = {
  rule: "r1",
  rule_name: "cpu-hot",
  severity: "critical" as const,
  condition: "node_metric",
  subject: { kind: "node" as const, id: "n1", name: "node-a", node: "node-a" },
  state: "firing" as const,
  since: NOW - 60_000,
  value: 95,
  threshold: 90,
};

function silence(name: string, starts: number, ends: number, extra = {}): AlertSilence {
  return {
    id: `id-${name}`,
    name,
    revision: 1,
    labels: {},
    spec: { starts_at: starts, ends_at: ends, comment: `why ${name}`, ...extra },
    status: { created_by: "admin" },
  };
}

function alerts(list: object[]) {
  return http.get(apiUrl("/alerts"), () =>
    HttpResponse.json({ alerts: list, unreachable: [], unsupported: [] }),
  );
}

it("orders silences and builds the request from an alert row", () => {
  const items = [
    silence("old", NOW - 7_200_000, NOW - 3_600_000),
    silence("later", NOW + 3_600_000, NOW + 7_200_000),
    silence("now", NOW - 1000, NOW + 1000),
  ];
  expect(sortSilences(items, NOW).map((s) => s.name)).toEqual(["now", "later", "old"]);
  expect(silenceState(items[1]!.spec, NOW)).toBe("pending");
  const draft = draftFor({ ...ALERT, rule_name: "CPU Hot!", subject: { ...ALERT.subject } });
  expect(draft.name).toBe("cpu-hot-node-a");
  expect(silenceBody({ ...draft, hours: 4, comment: " patch " }, 1000)).toEqual({
    name: "cpu-hot-node-a",
    spec: {
      starts_at: 1000,
      ends_at: 1000 + 4 * 3_600_000,
      comment: "patch",
      rules: ["CPU Hot!"],
      subject_kind: "node",
      subjects: ["node-a"],
    },
  });
  expect(matcherParts({ starts_at: 0, ends_at: 1, comment: "x", nodes: ["svc01"] })).toEqual([
    "node=svc01",
  ]);
});

it("silences an alert from its row and shows the silence chip", async () => {
  let posted: unknown = null;
  server.use(
    alerts([ALERT]),
    http.post(apiUrl("/alert-silences"), async ({ request }) => {
      posted = await request.json();
      return HttpResponse.json({ ...silence("x", 0, 1), ...(posted as object) }, { status: 201 });
    }),
  );
  renderPage(<AlertsPage />, { path: "/alerts" });
  const list = await screen.findByRole("list", { name: "Active" });
  await userEvent.click(within(list).getByRole("button", { name: "Silence cpu-hot" }));
  const dialog = await screen.findByRole("dialog", { name: "Silence notifications" });
  expect(dialog).toHaveTextContent("Rule cpu-hot · Subject node-a");
  const save = within(dialog).getByRole("button", { name: "Silence" });
  // 까닭은 반드시
  expect(save).toBeDisabled();
  await userEvent.click(within(dialog).getByRole("button", { name: "4 hours" }));
  await userEvent.type(within(dialog).getByLabelText("Why"), "kernel update");
  await expectNoAxeViolations(dialog);
  // 만든 뒤 경보를 다시 읽으면 무음이 붙어 있다
  server.use(alerts([{ ...ALERT, silenced_by: "cpu-hot-node-a" }]));
  await userEvent.click(save);
  await screen.findByText("Silence cpu-hot-node-a created");
  const body = posted as { name: string; spec: { starts_at: number; ends_at: number } };
  expect(body.name).toBe("cpu-hot-node-a");
  expect(body.spec.ends_at - body.spec.starts_at).toBe(4 * 3_600_000);
  expect(body.spec).toMatchObject({
    rules: ["cpu-hot"],
    subject_kind: "node",
    subjects: ["node-a"],
    comment: "kernel update",
  });

  // 무음인 경보: 칩(누르면 무음 목록의 그 줄), "무음…"은 없다
  const chip = await screen.findByRole("link", { name: "Silenced: cpu-hot-node-a" });
  expect(chip).toHaveAttribute("href", "/alerts?tab=silences#silence-cpu-hot-node-a");
  expect(within(list).queryByRole("button", { name: "Silence cpu-hot" })).not.toBeInTheDocument();
});

it("lists silences and ends one", async () => {
  let ended = "";
  server.use(
    http.get(apiUrl("/alert-silences"), () =>
      HttpResponse.json({
        revision: 1,
        items: [
          silence("maint", NOW - 1000, NOW + 3_600_000, { nodes: ["svc01"] }),
          silence("done", NOW - 7_200_000, NOW - 3_600_000),
        ],
      }),
    ),
    http.delete(apiUrl("/alert-silences/:key"), ({ params }) => {
      ended = String(params.key);
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<AlertsPage />, { path: "/alerts", url: "/alerts?tab=silences" });
  const list = await screen.findByRole("list", { name: "Silences" });
  const [first, second] = within(list).getAllByRole("listitem") as [HTMLElement, HTMLElement];
  expect(first).toHaveTextContent("Active");
  expect(first).toHaveTextContent("node=svc01");
  expect(first).toHaveTextContent("admin: why maint");
  expect(second).toHaveTextContent("Ended");
  // 끝난 무음은 끝내기가 없다
  expect(within(second).queryByRole("button")).not.toBeInTheDocument();
  await userEvent.click(within(first).getByRole("button", { name: "End silence maint" }));
  await screen.findByText("Silence maint ended");
  expect(ended).toBe("id-maint");
  await expectNoAxeViolations(list);
});
