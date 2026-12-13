import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Node } from "@/api/types";
import {
  addressList,
  createBody,
  draftErrors,
  KeyProvidersPage,
} from "@/encryption/KeyProvidersPage";
import { LockChip } from "@/encryption/LockChip";
import { DISK_ENCRYPTION, type KeyProvider, readiness } from "@/encryption/model";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE, volume } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
});

const OPERATOR = { ...ADMIN, role: "operator" as const };

function provider(
  name: string,
  kek: string,
  extra: Partial<KeyProvider["spec"]> = {},
): KeyProvider {
  return {
    id: `019a0f3c-0000-7000-8009-${name.padStart(12, "0").slice(-12)}`,
    name,
    revision: 1,
    labels: {},
    spec: { kind: { builtin: {} }, kek_id: kek, ...extra },
    status: {},
  };
}

const LOCAL = provider("local", "kek-0123456789abcdef0123", { default: true });
const KMS = provider("kms", "kek-kms", {
  kind: { kmip: { addresses: ["kms.lab:5696"], ca_pem: "x", client_cert_pem: "y" } },
});

function node(id: string, name: string, crypto?: Node["status"]["crypto"]): Node {
  return {
    ...NODE,
    id,
    name,
    status: { ...NODE.status, features: [DISK_ENCRYPTION], ...(crypto && { crypto }) },
  };
}

const A = node("n1", "node-a", { ready_keks: ["kek-0123456789abcdef0123", "kek-kms"] });
const B = node("n2", "node-b", {
  ready_keks: ["kek-0123456789abcdef0123"],
  provider_errors: [{ provider: "kms", error: "connection refused" }],
});

function mockProviders(items: KeyProvider[] = [LOCAL, KMS], nodes: Node[] = [A, B]) {
  mockLists({ node: nodes });
  server.use(http.get(apiUrl("/key-providers"), () => HttpResponse.json({ revision: 1, items })));
}

const rowOf = (name: string) =>
  screen
    .getByText(name, { selector: "[data-setting-name]" })
    .closest<HTMLElement>("[data-setting]")!;

it("counts the nodes that hold a provider's KEK and builds create bodies", () => {
  const witness = { ...node("w", "w"), spec: { ...NODE.spec, witness: true } };
  const r = readiness(KMS, [A, B, witness]);
  expect(r.ready.map((n) => n.name)).toEqual(["node-a"]);
  expect(r.missing).toEqual([{ node: B, error: "connection refused" }]);
  expect(addressList("a:5696\n b ,c\n\n")).toEqual(["a:5696", "b", "c"]);
  const draft = {
    kind: "kmip" as const,
    name: "kms2",
    makeDefault: true,
    addresses: "kms.lab",
    ca: "-----BEGIN CERTIFICATE-----\nA",
    cert: "-----BEGIN CERTIFICATE-----\nB",
    key: "-----BEGIN PRIVATE KEY-----\nC",
    username: " ",
  };
  expect(draftErrors(draft, ["kms"])).toEqual({});
  expect(draftErrors({ ...draft, name: "kms", ca: "nope", addresses: "" }, ["kms"])).toEqual({
    name: "errors.name_taken",
    addresses: "keyProviders.errors.addresses",
    ca: "keyProviders.errors.pem",
  });
  expect(createBody(draft, false)).toEqual({
    name: "kms2",
    default: true,
    kind: {
      kmip: {
        addresses: ["kms.lab"],
        ca_pem: draft.ca,
        client_cert_pem: draft.cert,
        client_key: draft.key,
      },
    },
  });
  // 첫 공급자는 늘 기본이라 `default`를 보내지 않는다
  expect(createBody({ ...draft, kind: "builtin" }, true)).toEqual({
    name: "kms2",
    kind: { builtin: {} },
  });
});

it("shows a lock chip only on encrypted items", () => {
  const plain = volume("data", "local");
  const sealed = { ...plain, spec: { ...plain.spec, encryption: { provider: "local" } } };
  const { rerender } = render(<LockChip item={plain} />);
  expect(screen.queryByText("Encrypted")).not.toBeInTheDocument();
  rerender(<LockChip item={sealed} />);
  expect(screen.getByText("Encrypted")).toHaveAttribute(
    "title",
    "Disks and vTPM are encrypted (key provider local)",
  );
});

it("lists providers with their kind, default badge and per-node readiness, and passes axe", async () => {
  mockProviders();
  const { container } = renderPage(<KeyProvidersPage />, { path: "/settings/key-providers" });
  await screen.findByRole("region", { name: "Key providers" });
  const local = await waitFor(() => rowOf("local"));
  expect(local).toHaveTextContent("Built-in · KEK kek-0123456789ab…");
  expect(local).toHaveTextContent("Default");
  expect(local).toHaveTextContent("Ready on 2 of 2 nodes");
  const kms = rowOf("kms");
  expect(kms).toHaveTextContent("KMIP · KEK kek-kms · kms.lab:5696");
  expect(kms).toHaveTextContent("Ready on 1 of 2 nodes");
  expect(kms).toHaveTextContent("node-b: connection refused");
  await expectNoAxeViolations(container);
});

it("creates a built-in provider and shows its recovery key once until it is stored", async () => {
  const user = userEvent.setup();
  mockProviders([]);
  let body: unknown;
  server.use(
    http.post(apiUrl("/key-providers"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(
        { provider: provider("local", "kek-new"), recovery_key: "OPK1-AAAA-BBBB", rewrapped: 0 },
        { status: 201 },
      );
    }),
  );
  renderPage(<KeyProvidersPage />, { path: "/settings/key-providers" });
  await screen.findByText("No key providers.");
  await user.click(screen.getByRole("button", { name: "Add key provider" }));
  const sheet = await screen.findByRole("dialog", { name: "Add key provider" });
  // 첫 공급자는 늘 기본 — "기본으로" 칸이 없다
  expect(within(sheet).queryByLabelText("Make this the default key provider")).toBeNull();
  await user.type(within(sheet).getByLabelText("Name"), "local");
  await user.click(within(sheet).getByRole("button", { name: "Add key provider" }));
  await waitFor(() => expect(body).toEqual({ name: "local", kind: { builtin: {} } }));
  const dialog = await screen.findByRole("dialog", { name: "local" });
  expect(dialog).toHaveTextContent("OPK1-AAAA-BBBB");
  expect(within(dialog).getByRole("button", { name: "Download (.txt)" })).toBeInTheDocument();
  const done = within(dialog).getByRole("button", { name: "Done" });
  expect(done).toBeDisabled();
  // 보관했다고 하기 전에는 Esc로 닫히지 않는다
  await user.keyboard("{Escape}");
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "Confirm that you have stored the recovery key first.",
  );
  await user.click(within(dialog).getByLabelText("I have stored the recovery key"));
  await user.click(done);
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
});

it("checks the KMIP fields before sending", async () => {
  const user = userEvent.setup();
  mockProviders([LOCAL]);
  let sent = false;
  server.use(
    http.post(apiUrl("/key-providers"), () => {
      sent = true;
      return HttpResponse.json({}, { status: 500 });
    }),
  );
  renderPage(<KeyProvidersPage />, { path: "/settings/key-providers" });
  await user.click(await screen.findByRole("button", { name: "Add key provider" }));
  const sheet = await screen.findByRole("dialog", { name: "Add key provider" });
  await user.click(within(sheet).getByRole("radio", { name: /KMIP/ }));
  await user.type(within(sheet).getByLabelText("Name"), "kms");
  await user.click(within(sheet).getByRole("button", { name: "Add key provider" }));
  expect(await within(sheet).findByText("Enter at least one address.")).toBeInTheDocument();
  expect(within(sheet).getAllByText("Paste a PEM block (-----BEGIN …).")).toHaveLength(3);
  expect(sent).toBe(false);
});

it("rotates a key and shows the new recovery key, and shows who still uses a provider on delete", async () => {
  const user = userEvent.setup();
  mockProviders();
  server.use(
    http.post(apiUrl("/key-providers/:key/rotate"), () =>
      HttpResponse.json({
        provider: provider("local", "kek-rotated", { default: true }),
        recovery_key: "OPK1-NEW",
        rewrapped: 3,
      }),
    ),
    http.delete(apiUrl("/key-providers/:key"), () =>
      HttpResponse.json(
        {
          code: "key_provider_in_use",
          message: 'key provider "local" wraps the keys of volume/web-0, vm/web',
          details: { users: ["volume/web-0", "vm/web"] },
        },
        { status: 409 },
      ),
    ),
  );
  renderPage(<KeyProvidersPage />, { path: "/settings/key-providers" });
  await waitFor(() => rowOf("local"));
  await user.click(screen.getByRole("button", { name: "Actions for local" }));
  await user.click(await screen.findByRole("menuitem", { name: "Rotate key" }));
  const confirm = await screen.findByRole("alertdialog", { name: "Rotate the key of local?" });
  await user.click(within(confirm).getByRole("button", { name: "Rotate key" }));
  const dialog = await screen.findByRole("dialog", { name: "local" });
  expect(dialog).toHaveTextContent("OPK1-NEW");
  expect(dialog).toHaveTextContent("kek-rotated");
  await user.click(within(dialog).getByLabelText("I have stored the recovery key"));
  await user.click(within(dialog).getByRole("button", { name: "Done" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());

  await user.click(screen.getByRole("button", { name: "Actions for local" }));
  await user.click(await screen.findByRole("menuitem", { name: "Delete" }));
  const del = await screen.findByRole("alertdialog", { name: "Delete key provider local?" });
  await user.click(within(del).getByRole("button", { name: "Delete" }));
  expect(await within(del).findByRole("alert")).toHaveTextContent("volume/web-0, vm/web");
});

it("restores a built-in provider from a recovery key file's OPK1 line", async () => {
  const user = userEvent.setup();
  mockProviders();
  let body: unknown;
  server.use(
    http.post(apiUrl("/key-providers/restore"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(LOCAL);
    }),
  );
  renderPage(<KeyProvidersPage />, { path: "/settings/key-providers" });
  await waitFor(() => rowOf("local"));
  // KMIP 공급자에는 되살리기가 없다(KMS가 백업)
  await user.click(screen.getByRole("button", { name: "Actions for kms" }));
  expect(screen.queryByRole("menuitem", { name: "Restore from recovery key" })).toBeNull();
  await user.keyboard("{Escape}");
  await user.click(screen.getByRole("button", { name: "Actions for local" }));
  await user.click(await screen.findByRole("menuitem", { name: "Restore from recovery key" }));
  const dialog = await screen.findByRole("dialog", { name: "Restore local from its recovery key" });
  await user.type(
    within(dialog).getByLabelText("Recovery key"),
    "Orbivisor key provider local{Enter}OPK1-AAAA-BBBB{Enter}store it",
  );
  await user.click(within(dialog).getByRole("button", { name: "Restore from recovery key" }));
  await waitFor(() => expect(body).toEqual({ name: "local", recovery_key: "OPK1-AAAA-BBBB" }));
});

it("hides the write actions from users without cluster.admin and gates creating on the feature", async () => {
  mockProviders();
  renderPage(<KeyProvidersPage />, { path: "/settings/key-providers", as: OPERATOR });
  await waitFor(() => rowOf("local"));
  expect(screen.queryByRole("button", { name: /^Actions for/ })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Add key provider" })).not.toBeInTheDocument();
});

it("disables adding a provider until every node supports disk encryption", async () => {
  mockProviders([], [A, { ...B, status: { ...B.status, features: [] } }]);
  renderPage(<KeyProvidersPage />, { path: "/settings/key-providers" });
  expect(
    await screen.findByText(
      "Not every node supports disk encryption yet. Upgrade all nodes first.",
    ),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Add key provider" })).toBeDisabled();
});
