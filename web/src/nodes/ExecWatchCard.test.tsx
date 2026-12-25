import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { components } from "@/api/schema";
import { ExecWatchCard } from "@/nodes/ExecWatchCard";
import { NODE } from "@/test/fixtures";
import { ADMIN, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

type Watch = components["schemas"]["NodeExecWatch"];
type Approved = components["schemas"]["ApprovedFile"];

const A = "a".repeat(64);
const B = "b".repeat(64);
const WATCH: Watch = {
  state: "active",
  entries: 1000,
  unknown_total: 2,
  unknown: [
    { path: "/opt/qemu/bin/qemu", sha256: A, first_seen: 1_800_000_000_000 },
    { path: "/tmp/x", sha256: B, first_seen: 1_800_000_000_000 },
  ],
};

function open(
  watch: Watch,
  approved: Approved[] = [],
  as = ADMIN,
  extra: Partial<components["schemas"]["NodeTrustView"]> = {},
) {
  server.use(
    http.get(apiUrl("/nodes/:key/trust"), () =>
      HttpResponse.json({
        node: "node-a",
        id: "n1",
        mode: "off",
        verdict: "unknown",
        pcrs: [],
        approved_files: approved,
        ...extra,
      }),
    ),
  );
  return renderPage(<ExecWatchCard node={NODE} watch={watch} />, { as });
}

it("approves the picked files by hash, on every node when asked", async () => {
  const sent: unknown[] = [];
  const approved: Approved[] = [];
  open(WATCH, approved);
  server.use(
    http.post(apiUrl("/nodes/:key/trust/files"), async ({ request }) => {
      sent.push(await request.json());
      approved.push({ sha256: A, path: "/opt/qemu/bin/qemu", approved_at: 1, approved_by: "root" });
      return HttpResponse.json({});
    }),
  );
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Executable watch" });
  expect(within(card).getByText("2 unknown files")).toBeInTheDocument();
  expect(within(card).getByRole("button", { name: "Approve 0…" })).toBeDisabled();
  await user.click(within(card).getByRole("checkbox", { name: "Select /opt/qemu/bin/qemu" }));
  await user.click(within(card).getByRole("button", { name: "Approve 1…" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByText("/opt/qemu/bin/qemu")).toBeInTheDocument();
  await user.click(within(dialog).getByRole("checkbox", { name: "Approve on every node" }));
  await user.click(within(dialog).getByRole("button", { name: "Approve" }));
  await waitFor(() =>
    expect(sent).toEqual([{ files: [{ sha256: A, path: "/opt/qemu/bin/qemu" }], all_nodes: true }]),
  );
  // 노드가 다시 보기 전에도 승인한 것은 목록에서 빠진다.
  expect(await within(card).findByText("1 unknown file")).toBeInTheDocument();
});

it("revokes an approval", async () => {
  const gone: string[] = [];
  open({ ...WATCH, unknown_total: 0, unknown: [] }, [
    { sha256: B, path: "/opt/tool", approved_at: 1, approved_by: "root" },
  ]);
  server.use(
    http.delete(apiUrl("/nodes/:key/trust/files/:sha"), ({ params }) => {
      gone.push(String(params.sha));
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const user = userEvent.setup();
  const card = await screen.findByRole("region", { name: "Executable watch" });
  expect(within(card).getByText("Only known files")).toBeInTheDocument();
  await user.click(await within(card).findByText("1 approved file"));
  await user.click(within(card).getByRole("button", { name: "Revoke /opt/tool" }));
  await user.click(
    within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Revoke" }),
  );
  await waitFor(() => expect(gone).toEqual([B]));
});

it("shows why a node is not watching, the rest of a long list, and no actions to viewers", async () => {
  const { unmount } = open({
    state: "blocked",
    reason: "another IMA policy is loaded",
    entries: 0,
    unknown_total: 0,
  });
  const card = await screen.findByRole("region", { name: "Executable watch" });
  expect(within(card).getByText("Not watching")).toBeInTheDocument();
  expect(within(card).getByText("another IMA policy is loaded")).toBeInTheDocument();
  unmount();
  open({ ...WATCH, unknown_total: 502, entries: 120_000 }, [], { ...ADMIN, role: "viewer" });
  const long = await screen.findByRole("region", { name: "Executable watch" });
  expect(within(long).getByText("and 500 more")).toBeInTheDocument();
  expect(within(long).getByRole("note")).toHaveTextContent(/120,?000/);
  expect(within(long).queryByRole("checkbox")).not.toBeInTheDocument();
  expect(within(long).queryByRole("button")).not.toBeInTheDocument();
});

it("shows whether the log matches the TPM", async () => {
  const hidden = { path: "/tmp/hidden", sha256: B, first_seen: 1_800_000_000_000 };
  const clean: Watch = { state: "active", entries: 1000, unknown_total: 0 };
  const { unmount } = open({ ...clean, unknown_total: 1, unknown: [hidden] }, [], ADMIN, {
    exec_log: { state: "mismatch", reason: "the log was changed", entries: 3, unknown_total: 1 },
  });
  const card = await screen.findByRole("region", { name: "Executable watch" });
  expect(within(card).getByText("/tmp/hidden")).toBeInTheDocument();
  expect(await within(card).findByText("Execution log does not match the TPM")).toBeInTheDocument();
  expect(within(card).getByText("the log was changed")).toBeInTheDocument();
  unmount();
  open(clean);
  expect(await screen.findByText("Not checked with the TPM")).toBeInTheDocument();
});
