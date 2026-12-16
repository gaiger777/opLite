import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { SettingsPage } from "@/settings/SettingsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const SETTINGS = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 3,
  labels: {},
  spec: { updates: { channel: "stable" } },
  status: {},
};

const VIEWER = { ...ADMIN, role: "viewer" } as const;

/** `GET /cluster`의 멤버 하나 */
function member(id: string, name: string, role: "voter" | "learner" | "observer", witness = false) {
  return {
    id,
    name,
    role,
    voter: role === "voter",
    witness,
    online: true,
    cluster_address: `${id}:7001`,
    cluster_addresses: [`${id}:7001`],
  };
}

/** 노드 6대: 투표 멤버 셋(리더 n1, 위트니스 w1), learner 둘, 관찰 노드 하나 */
const SIX = [
  member("n1", "node-a", "voter"),
  member("n2", "node-b", "voter"),
  member("w1", "witness-1", "voter", true),
  member("n3", "node-c", "learner"),
  member("n4", "node-d", "learner"),
  member("n5", "node-e", "observer"),
];

function setup({
  settings = SETTINGS as object,
  members = SIX,
  patch,
}: {
  settings?: object;
  members?: object[];
  patch?: () => Response;
} = {}) {
  const patches: unknown[] = [];
  mockLists({
    node: [
      { ...NODE, labels: { zone: "rack-a" } },
      { ...NODE, id: "n2", name: "node-b", labels: { zone: "rack-b" } },
    ],
  });
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/settings"), () => HttpResponse.json(settings)),
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "x", node: "n1", leader: "n1", members }),
    ),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      patches.push(await request.json());
      return patch?.() ?? HttpResponse.json({ ...settings, revision: 4 });
    }),
  );
  return patches;
}

const card = () => screen.findByRole("region", { name: "Cluster quorum" });
const bar = () => screen.getByRole("region", { name: "Save bar" });
const saveAll = () => userEvent.click(within(bar()).getByRole("button", { name: "Save" }));

it("shows the limit with live membership and saves a new limit", async () => {
  const patches = setup();
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const quorum = await card();
  // 저장한 적 없으면 기본 5
  expect(within(quorum).getByText("Up to 5")).toBeInTheDocument();
  expect(within(quorum).getByText("Default")).toBeInTheDocument();
  expect(within(quorum).getByRole("radio", { name: "5" })).toBeChecked();
  expect(
    within(quorum).getByText("5 voters — the cluster keeps working with up to 2 down."),
  ).toBeInTheDocument();
  // 지금 멤버십: 역할별 수와 투표 멤버(zone·리더·위트니스)
  const live = await within(quorum).findByRole("group", { name: "Current membership" });
  expect(live).toHaveTextContent("Voters 3 · standby learners 2 · observers 1");
  expect(live).toHaveTextContent("node-a· rack-a· leader");
  expect(live).toHaveTextContent("node-b· rack-b");
  expect(live).toHaveTextContent("witness-1· witness");
  expect(live).not.toHaveTextContent("node-c");
  // 노드 6대 ≥ 5 — 경고 없음
  expect(within(quorum).queryByText(/fewer than/)).not.toBeInTheDocument();
  await expectNoAxeViolations(quorum);

  await userEvent.click(within(quorum).getByRole("radio", { name: "3" }));
  expect(
    within(quorum).getByText("3 voters — the cluster keeps working with up to 1 down."),
  ).toBeInTheDocument();
  expect(bar()).toHaveTextContent("1 change — Voting members");
  await saveAll();
  expect(await screen.findByText("Settings saved.")).toBeInTheDocument();
  expect(patches).toEqual([{ voters: 3 }]);
});

it("warns when the cluster has fewer nodes than the limit", async () => {
  setup({ settings: { ...SETTINGS, spec: { ...SETTINGS.spec, voters: 7 } }, members: SIX });
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const quorum = await card();
  expect(within(quorum).getByRole("radio", { name: "7" })).toBeChecked();
  expect(within(quorum).getByText(/up to 3 down/)).toBeInTheDocument();
  expect(
    await within(quorum).findByText(
      "The cluster has only 6 nodes, so there are fewer than 7 voters. The limit is a ceiling; voters grow as nodes join.",
    ),
  ).toBeInTheDocument();
  // 5로 고르면 경고가 사라진다
  await userEvent.click(within(quorum).getByRole("radio", { name: "5" }));
  expect(within(quorum).queryByText(/fewer than/)).not.toBeInTheDocument();
});

it("is read-only for users who cannot change settings", async () => {
  setup();
  renderPage(<SettingsPage />, { path: "/settings/ha", as: VIEWER });
  const quorum = await card();
  for (const n of ["3", "5", "7"]) {
    expect(within(quorum).getByRole("radio", { name: n })).toBeDisabled();
  }
});

it("shows the server's validation error on the card", async () => {
  const patches = setup({
    patch: () =>
      HttpResponse.json(
        { code: "bad_request", message: "voters must be 3, 5 or 7 (got 4)" },
        { status: 400 },
      ),
  });
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  const quorum = await card();
  await userEvent.click(within(quorum).getByRole("radio", { name: "7" }));
  await saveAll();
  expect(await within(quorum).findByRole("alert")).toHaveTextContent(
    "voters must be 3, 5 or 7 (got 4)",
  );
  expect(patches).toEqual([{ voters: 7 }]);
  // 고른 값은 남는다(다시 저장할 수 있게)
  expect(within(quorum).getByRole("radio", { name: "7" })).toBeChecked();
});

it("finds the row from the settings search", async () => {
  setup();
  renderPage(<SettingsPage />, { path: "/settings/ha" });
  await card();
  await userEvent.type(screen.getByRole("combobox", { name: "Find a setting" }), "quorum");
  expect(screen.getByRole("option", { name: /Voting members/ })).toBeInTheDocument();
});
