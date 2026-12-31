import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { HOST_TRUST_FEATURE } from "@/nodes/trust";
import { SettingsPage } from "@/settings/SettingsPage";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const SETTINGS = {
  id: "00000000-0000-0000-0000-000000000000",
  name: "cluster",
  revision: 3,
  labels: {},
  spec: { updates: { channel: "stable" } },
  status: {},
};

function node(name: string, features = [HOST_TRUST_FEATURE]) {
  return { ...NODE, id: name, name, status: { ...NODE.status, features } };
}

const saveAll = () =>
  userEvent.click(
    within(screen.getByRole("region", { name: "Save changes" })).getByRole("button", {
      name: "Save",
    }),
  );

beforeEach(() => {
  server.use(
    http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/settings"), () => HttpResponse.json(SETTINGS)),
  );
});

it("sends the mode and PCRs, and forces enforce after showing the untrusted nodes", async () => {
  mockLists({ node: [node("node-a"), node("node-b")] });
  const sent: unknown[] = [];
  server.use(
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { host_trust: { force?: boolean } };
      sent.push(body);
      if (!body.host_trust.force) {
        return HttpResponse.json(
          {
            code: "untrusted_nodes",
            message: "VMs run on nodes that are not trusted (node-b)",
            details: { nodes: [{ name: "node-b", reason: "unapproved" }] },
          },
          { status: 400 },
        );
      }
      return HttpResponse.json({
        ...SETTINGS,
        revision: 4,
        spec: { ...SETTINGS.spec, host_trust: { mode: "enforce", pcrs: [0, 4, 7] } },
      });
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/hardening" });
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Host trust" });
  await user.click(within(card).getByRole("radio", { name: /Enforce/ }));
  expect(within(card).getByRole("note")).toHaveTextContent(/Approve every node first/);
  await user.click(within(card).getByRole("button", { name: "Change PCRs" }));
  const input = within(card).getByLabelText("PCR numbers, separated by commas");
  await user.clear(input);
  await user.type(input, "0, 4, 4");
  expect(within(card).getByRole("alert")).toHaveTextContent("A PCR is listed twice.");
  await user.clear(input);
  await user.type(input, "0, 4, 7");
  await saveAll();
  const dialog = await screen.findByRole("alertdialog", { name: "Enforce host trust anyway?" });
  expect(within(dialog).getByText("node-b: unapproved")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Enforce anyway" }));
  await waitFor(() => expect(sent).toHaveLength(2));
  expect(sent).toEqual([
    { host_trust: { mode: "enforce", pcrs: [0, 4, 7] } },
    { host_trust: { mode: "enforce", pcrs: [0, 4, 7], force: true } },
  ]);
  await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
});

// 계획 205: 신뢰된 호스트를 요구하는 VM이 있으면 끄기 전에 묻는다
it("asks before turning host trust off while VMs require a trusted host", async () => {
  mockLists({ node: [node("node-a")] });
  const sent: { host_trust: { force?: boolean } }[] = [];
  const on = { ...SETTINGS, spec: { ...SETTINGS.spec, host_trust: { mode: "audit", pcrs: [0] } } };
  server.use(
    http.get(apiUrl("/settings"), () => HttpResponse.json(on)),
    http.patch(apiUrl("/settings"), async ({ request }) => {
      const body = (await request.json()) as { host_trust: { force?: boolean } };
      sent.push(body);
      return body.host_trust.force
        ? HttpResponse.json({ ...SETTINGS, revision: 4 })
        : HttpResponse.json(
            { code: "trust_required", message: "2 VMs require it", details: { vms: 2 } },
            { status: 409 },
          );
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/hardening" });
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Host trust" });
  await user.click(within(card).getByRole("radio", { name: /^Off/ }));
  await saveAll();
  const dialog = await screen.findByRole("alertdialog", { name: "Turn host trust off anyway?" });
  expect(dialog).toHaveTextContent("2 VMs require a trusted host.");
  await user.click(within(dialog).getByRole("button", { name: "Turn off anyway" }));
  await waitFor(() => expect(sent.map((s) => s.host_trust.force)).toEqual([undefined, true]));
});

// 계획 168: 제조사 CA와 필수. CA가 없으면 필수를 켤 수 없고, 바꾼 칸만 보낸다
it("sends the TPM maker CAs and requires a verified maker", async () => {
  mockLists({ node: [node("node-a")] });
  const sent: unknown[] = [];
  server.use(
    http.patch(apiUrl("/settings"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json({ ...SETTINGS, revision: 4 });
    }),
  );
  renderPage(<SettingsPage />, { path: "/settings/hardening" });
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Host trust" });
  const require = within(card).getByRole("switch", { name: "Require a verified maker" });
  expect(require).toBeDisabled();
  await user.click(within(card).getByRole("button", { name: "Change TPM maker CAs" }));
  await user.type(within(card).getByLabelText(/CA certificates/), "PEM text");
  await user.click(require);
  await saveAll();
  await waitFor(() =>
    expect(sent).toEqual([
      {
        host_trust: {
          mode: "off",
          pcrs: [0, 1, 2, 3, 4, 5, 6, 7],
          tpm_ca_pem: "PEM text",
          require_tpm_cert: true,
        },
      },
    ]),
  );
});

it("explains a node that does not support host trust and hides the card on old clusters", async () => {
  mockLists({ node: [node("node-a")] });
  server.use(
    http.patch(apiUrl("/settings"), () =>
      HttpResponse.json(
        { code: "feature_unavailable", message: 'node "x" does not support host-trust' },
        { status: 409 },
      ),
    ),
  );
  const { unmount } = renderPage(<SettingsPage />, { path: "/settings/hardening" });
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Host trust" });
  await user.click(within(card).getByRole("radio", { name: /Audit/ }));
  await saveAll();
  expect(await within(card).findByRole("alert")).toHaveTextContent(
    "Not every node supports this yet; upgrade the nodes first.",
  );
  unmount();
  // 위트니스는 기능을 알리지 않아도 된다. 옛 노드가 하나라도 있으면 카드가 없다.
  const witness = { ...node("w", []), spec: { ...NODE.spec, witness: true } };
  mockLists({ node: [node("node-a"), witness] });
  const { unmount: unmount2 } = renderPage(<SettingsPage />, { path: "/settings/hardening" });
  expect(await screen.findByRole("region", { name: "Host trust" })).toBeInTheDocument();
  unmount2();
  mockLists({ node: [node("node-a"), node("old", [])] });
  renderPage(<SettingsPage />, { path: "/settings/hardening" });
  // 이 장의 카드가 하나도 없으면 그렇다고 말한다(계획 110-9)
  await screen.findByText(/Nothing to set here yet/);
  expect(screen.queryByRole("region", { name: "Host trust" })).not.toBeInTheDocument();
});

// 계획 170: 노드가 알린 서명 키에서 골라 켠다. 옛 노드가 있으면 칸이 없다
it("turns the executable watch on with the keys the nodes report", async () => {
  const key = "ab".repeat(20);
  const a = node("node-a", [HOST_TRUST_FEATURE, "exec-watch"]);
  const withKeys = {
    ...a,
    status: {
      ...a.status,
      exec_watch: {
        state: "off" as const,
        entries: 0,
        unknown_total: 0,
        keys: [{ fingerprint: key, name: "Rocky" }],
      },
    },
  };
  mockLists({ node: [withKeys] });
  const sent: unknown[] = [];
  server.use(
    http.patch(apiUrl("/settings"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json({ ...SETTINGS, revision: 4 });
    }),
  );
  const { unmount } = renderPage(<SettingsPage />, { path: "/settings/hardening" });
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Host trust" });
  await user.click(within(card).getByRole("button", { name: "Change Executable watch" }));
  await user.click(within(card).getByRole("checkbox", { name: /Rocky/ }));
  expect(within(card).getByRole("note")).toHaveTextContent(/until a node restarts/);
  await saveAll();
  await waitFor(() =>
    expect(sent).toEqual([
      {
        host_trust: { mode: "off", pcrs: [0, 1, 2, 3, 4, 5, 6, 7], exec_watch_keys: [key] },
      },
    ]),
  );
  unmount();
  mockLists({ node: [withKeys, node("node-b")] });
  renderPage(<SettingsPage />, { path: "/settings/hardening" });
  const old = await screen.findByRole("region", { name: "Host trust" });
  expect(within(old).queryByText("Executable watch")).not.toBeInTheDocument();
});
