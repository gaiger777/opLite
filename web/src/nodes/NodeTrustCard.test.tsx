import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Node } from "@/api/types";
import { NodeTrustCard } from "@/nodes/NodeTrustCard";
import { parsePcrs, pcrsError, shortHex, type TrustView } from "@/nodes/trust";
import { NODE } from "@/test/fixtures";
import { ADMIN, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const A = "a".repeat(64);
const B = "b".repeat(64);
const FP = "0123456789abcdef".repeat(4);

const TRUSTED_NODE: Node = {
  ...NODE,
  status: {
    ...NODE.status,
    features: ["host-trust"],
    security: {
      tpm: { present: true, version: "2.0" },
      measured_boot: true,
      ima: "measure",
      kernel_lockdown: "integrity",
      module_sig_enforce: false,
    } as Node["status"]["security"],
  },
};

const UNTRUSTED: TrustView = {
  node: "node-a",
  id: "n1",
  mode: "audit",
  verdict: "untrusted",
  reason: "PCR changed: 4",
  checked_at: 1_800_000_000_000,
  last_quote_at: 1_800_000_000_000,
  changed_pcrs: [4],
  ak_fingerprint: FP,
  approved: { ak_fingerprint: FP, approved_at: 1_799_000_000_000, approved_by: "root" },
  pcrs: [
    { index: 0, approved: A, current: A, changed: false },
    { index: 4, approved: A, current: B, changed: true },
  ],
};

function open(view: TrustView, as = ADMIN) {
  server.use(http.get(apiUrl("/nodes/:key/trust"), () => HttpResponse.json(view)));
  return renderPage(<NodeTrustCard node={TRUSTED_NODE} />, { as });
}

it("parses and checks PCR lists like the server", () => {
  expect(parsePcrs("0, 1 2,,7")).toEqual([0, 1, 2, 7]);
  expect(parsePcrs("0, x")).toBeNull();
  expect(pcrsError([0, 4, 7])).toBeNull();
  expect(pcrsError(null)).toBe("settingsUi.hostTrust.errors.number");
  expect(pcrsError([])).toBe("settingsUi.hostTrust.errors.empty");
  expect(pcrsError([24])).toBe("settingsUi.hostTrust.errors.range");
  expect(pcrsError([1, 1])).toBe("settingsUi.hostTrust.errors.duplicate");
  expect(shortHex(FP)).toBe("01234567…89abcdef");
});

it("shows the verdict, reason, approval and the node's integrity facts", async () => {
  open(UNTRUSTED);
  const card = await screen.findByRole("region", { name: "Host trust" });
  const chip = (await within(card).findByText("Untrusted")).closest("[data-slot=status-chip]");
  await waitFor(() => expect(chip).toHaveAccessibleDescription(/approve/i));
  expect(within(card).getByText("PCR changed: 4")).toBeInTheDocument();
  expect(within(card).getByText("01234567…89abcdef")).toHaveAttribute("title", FP);
  expect(within(card).getByText("by root")).toBeInTheDocument();
  expect(card).toHaveTextContent("TPM2.0");
  expect(card).toHaveTextContent("Measured bootyes");
  expect(card).toHaveTextContent("IMAmeasure");
  expect(card).toHaveTextContent("Kernel lockdownintegrity");
  expect(card).toHaveTextContent("Module signatures enforcedno");
  expect(within(card).getByRole("button", { name: "Approve again…" })).toBeInTheDocument();
  expect(within(card).getByRole("button", { name: "Revoke approval…" })).toBeInTheDocument();
});

it("compares the approved and current PCRs in a drawer, changed rows marked", async () => {
  open(UNTRUSTED);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Compare PCRs" }));
  const drawer = await screen.findByRole("dialog", { name: "PCRs of node-a" });
  const table = within(drawer).getByRole("table");
  const rows = within(table).getAllByRole("row").slice(1);
  expect(rows.map((r) => r.getAttribute("data-pcr"))).toEqual(["0", "4"]);
  expect(rows[0]).not.toHaveAttribute("data-changed");
  expect(rows[1]).toHaveAttribute("data-changed", "true");
  expect(within(rows[1]!).getByText("Changed")).toBeInTheDocument();
  expect(within(rows[1]!).getByText(B)).toBeInTheDocument();
});

it("approves only after the node name is typed and explains a missing quote", async () => {
  const sent: unknown[] = [];
  let fresh = false;
  open({ ...UNTRUSTED, verdict: "unapproved", reason: undefined, approved: undefined });
  server.use(
    http.post(apiUrl("/nodes/:key/trust/approve"), async ({ request, params }) => {
      expect(params.key).toBe("n1");
      sent.push(await request.json());
      if (!fresh) {
        return HttpResponse.json(
          { code: "no_fresh_quote", message: 'node "node-a" has no verified quote to approve' },
          { status: 409 },
        );
      }
      return HttpResponse.json({ ...UNTRUSTED, verdict: "trusted", reason: undefined });
    }),
  );
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Host trust" });
  expect(await within(card).findByText("Not approved")).toBeInTheDocument();
  expect(within(card).getByText("Not approved yet")).toBeInTheDocument();
  expect(within(card).queryByRole("button", { name: "Revoke approval…" })).not.toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: "Approve…" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Approve node node-a?" });
  expect(within(dialog).getByText(FP)).toBeInTheDocument();
  const confirm = within(dialog).getByRole("button", { name: "Approve" });
  expect(confirm).toBeDisabled();
  await user.type(within(dialog).getByRole("textbox"), "node-a");
  await user.click(confirm);
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    /has not answered the latest TPM challenge yet/,
  );
  fresh = true;
  await user.click(confirm);
  await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  expect(sent).toEqual([{ confirm: "node-a" }, { confirm: "node-a" }]);
  expect(await within(card).findByText("Trusted")).toBeInTheDocument();
});

// 계획 168: 키는 증명됐지만 제조사를 모르는 TPM은 알고 받아들여야 승인된다
it("asks to accept a TPM whose maker is not verified", async () => {
  const sent: unknown[] = [];
  const view: TrustView = {
    ...UNTRUSTED,
    verdict: "unapproved",
    approved: undefined,
    key_proven: true,
    tpm_verified: false,
    tpm_unverified_reason: "no TPM manufacturer CA is configured",
  };
  open(view);
  server.use(
    http.post(apiUrl("/nodes/:key/trust/approve"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json({ ...view, verdict: "trusted" });
    }),
  );
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Host trust" });
  expect(await within(card).findByText("Key is inside the TPM")).toBeInTheDocument();
  expect(within(card).getByText("Not verified")).toHaveAttribute(
    "title",
    "no TPM manufacturer CA is configured",
  );
  await user.click(within(card).getByRole("button", { name: "Approve…" }));
  const dialog = await screen.findByRole("alertdialog");
  await user.type(within(dialog).getByRole("textbox"), "node-a");
  const confirm = within(dialog).getByRole("button", { name: "Approve" });
  expect(confirm).toBeDisabled();
  await user.click(within(dialog).getByRole("checkbox", { name: /maker is not verified/ }));
  await user.click(confirm);
  await waitFor(() => expect(sent).toEqual([{ confirm: "node-a", accept_unverified_tpm: true }]));
});

it("approves a verified TPM without the extra question", async () => {
  open({ ...UNTRUSTED, key_proven: true, tpm_verified: true });
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Host trust" });
  expect(await within(card).findByText("Verified")).toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: "Approve again…" }));
  expect(within(await screen.findByRole("alertdialog")).queryByRole("checkbox")).toBeNull();
});

it("revokes the approval", async () => {
  let revoked = false;
  open({ ...UNTRUSTED, required_vms: 2 });
  server.use(
    http.delete(apiUrl("/nodes/:key/trust/approve"), () => {
      revoked = true;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "Revoke approval…" }));
  const dialog = await screen.findByRole("alertdialog", { name: "Revoke the approval of node-a?" });
  expect(dialog).toHaveTextContent("2 VMs here require a trusted host");
  await user.click(within(dialog).getByRole("button", { name: "Revoke" }));
  await waitFor(() => expect(revoked).toBe(true));
});

it("hides approve and revoke from users without cluster.admin and says when trust is off", async () => {
  const { unmount } = open(UNTRUSTED, {
    user: "00000000-0000-0000-0000-000000000009",
    name: "v",
    role: "viewer",
  });
  const card = await screen.findByRole("region", { name: "Host trust" });
  expect(await within(card).findByText("Untrusted")).toBeInTheDocument();
  expect(within(card).queryByRole("button", { name: /Approve/ })).not.toBeInTheDocument();
  expect(within(card).queryByRole("button", { name: /Revoke/ })).not.toBeInTheDocument();
  unmount();
  open({ ...UNTRUSTED, mode: "off" });
  expect(await screen.findByText(/Host trust is off/)).toBeInTheDocument();
  expect(screen.getByRole("link", { name: "Open settings" })).toHaveAttribute(
    "href",
    "/settings#card-host-trust",
  );
});

it("says that programs in containers are not measured", async () => {
  open(UNTRUSTED);
  expect(await screen.findByText(/Programs inside containers are not checked/)).toBeInTheDocument();
  expect(screen.queryByText(/cannot run containers/)).toBeNull();
  expect(screen.queryByText(/SELinux is off/)).toBeNull();
});

it("says why a node takes no containers and which layer is missing", async () => {
  const containers = { ready: false, reason: "crun is not installed", no_selinux: true };
  const node = { ...TRUSTED_NODE, status: { ...TRUSTED_NODE.status, containers } };
  server.use(http.get(apiUrl("/nodes/:key/trust"), () => HttpResponse.json(UNTRUSTED)));
  renderPage(<NodeTrustCard node={node} />, { as: ADMIN });
  expect(
    await screen.findByText("This node cannot run containers: crun 1.8 or newer is needed."),
  ).toBeInTheDocument();
  expect(screen.getByText(/SELinux is off/)).toBeInTheDocument();
});
