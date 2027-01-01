import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { RemotesManagePage } from "@/remotes/RemotesManagePage";
import { expectNoAxeViolations } from "@/test/axe";
import { remote } from "@/test/fixtures";
import { renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

const TOKEN = "opl_0192f0c15d2e70008000000000000000_secret";
const NEW_FP = `sha256:${"cd".repeat(32)}`;

function mockRemotes(...items: ReturnType<typeof remote>[]) {
  server.use(http.get(apiUrl("/remotes"), () => HttpResponse.json({ revision: 1, items })));
}

it("shows no text between the title and the tabs", async () => {
  mockRemotes(remote("dr"));
  renderPage(<RemotesManagePage />);
  await screen.findByText("dr");
  expect(screen.queryByText(/^Add, change or remove/)).not.toBeInTheDocument();
});

it("adds a remote from the quick card: the CA is fetched as you stop typing, then confirmed", async () => {
  const user = userEvent.setup();
  mockRemotes(remote("dr"));
  const probed: unknown[] = [];
  let body: unknown;
  server.use(
    http.post(apiUrl("/remotes/probe"), async ({ request }) => {
      probed.push(await request.json());
      return HttpResponse.json({ url: "https://dr2.example:8006", ca_fingerprint: NEW_FP });
    }),
    http.post(apiUrl("/remotes"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(remote("dr2"), { status: 201 });
    }),
  );
  const { container } = renderPage(<RemotesManagePage />);
  await screen.findByText("dr");
  await user.click(screen.getByRole("button", { name: "Add a remote cluster" }));
  const card = await screen.findByRole("form", { name: "Add a remote cluster" });
  await waitFor(() => expect(within(card).getByLabelText("URL")).toHaveFocus());
  // 토큰은 다른 클러스터에서 만든다(안내)
  expect(card).toHaveTextContent("open My API tokens in the user menu, create a token");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent(
    "Enter the URL of a node of the remote cluster.",
  );
  await user.type(within(card).getByLabelText("URL"), "https://dr2.example:8006/");
  // 이름은 URL의 호스트에서(자동), CA는 치기를 멈춘 뒤 한 번만
  expect(
    within(card).getByRole("button", { name: "Name: dr2 (auto: From the URL)" }),
  ).toBeInTheDocument();
  expect(await within(card).findByText(NEW_FP)).toBeVisible();
  expect(probed).toEqual([{ url: "https://dr2.example:8006/" }]);
  expect(within(card).getByRole("term")).toHaveTextContent("CA fingerprint");
  expect(within(card).getByText("Saved as https://dr2.example:8006")).toBeVisible();
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent(
    "Check the fingerprint against the remote cluster and confirm it.",
  );
  await user.click(within(card).getByRole("checkbox", { name: /matches the CA fingerprint/ }));
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent(
    "Enter an API token of the remote cluster.",
  );
  expect(body).toBeUndefined();
  await user.type(within(card).getByLabelText("API token"), `${TOKEN}{Enter}`);
  expect((await screen.findAllByText("Added remote cluster dr2."))[0]).toBeInTheDocument();
  expect(body).toEqual({
    name: "dr2",
    url: "https://dr2.example:8006",
    ca_fingerprint: NEW_FP,
    token: TOKEN,
  });
  // 하나 더: 카드는 비워진다(토큰도)
  await waitFor(() => expect(within(card).getByLabelText("API token")).toHaveValue(""));
  await expectNoAxeViolations(container);
});

it("shows why the CA could not be fetched and gets it again", async () => {
  const user = userEvent.setup();
  mockRemotes();
  let calls = 0;
  server.use(
    http.post(apiUrl("/remotes/probe"), () => {
      calls += 1;
      return calls === 1
        ? HttpResponse.json(
            { code: "remote_unreachable", message: "connection refused" },
            { status: 502 },
          )
        : HttpResponse.json({ url: "https://gone.example", ca_fingerprint: NEW_FP });
    }),
  );
  renderPage(<RemotesManagePage />);
  await user.click(await screen.findByRole("button", { name: "Add a remote cluster" }));
  const card = await screen.findByRole("form", { name: "Add a remote cluster" });
  await user.type(within(card).getByLabelText("URL"), "https://gone.example");
  expect(
    await within(card).findByText(
      "Could not get the CA: Cannot reach the remote cluster (connection refused).",
    ),
  ).toBeVisible();
  await user.click(within(card).getByRole("button", { name: "Get the CA again" }));
  expect(await within(card).findByText(NEW_FP)).toBeVisible();
  // URL을 바꾸면 받은 지문은 낡은 것이다
  await user.type(within(card).getByLabelText("URL"), "x");
  expect(within(card).queryByText(NEW_FP)).not.toBeInTheDocument();
});

it("links to the token page on the remote cluster once the CA is in", async () => {
  const user = userEvent.setup();
  mockRemotes();
  server.use(
    http.post(apiUrl("/remotes/probe"), () =>
      HttpResponse.json({ url: "https://dr.example:8006/", ca_fingerprint: NEW_FP }),
    ),
  );
  renderPage(<RemotesManagePage />, { path: "/remotes/-manage", url: "/remotes/-manage?create=1" });
  const card = await screen.findByRole("form", { name: "Add a remote cluster" });
  const name = "Create an API token on the remote cluster";
  expect(within(card).queryByRole("link", { name })).not.toBeInTheDocument();
  await user.type(within(card).getByLabelText("URL"), "https://dr.example:8006");
  const link = await within(card).findByRole("link", { name });
  expect(link).toHaveAttribute("href", "https://dr.example:8006/settings/tokens?create=1");
  expect(link).toHaveAttribute("target", "_blank");
});

it("shows why the server refused the remote, from ?create=1", async () => {
  const user = userEvent.setup();
  mockRemotes();
  server.use(
    http.post(apiUrl("/remotes/probe"), () =>
      HttpResponse.json({ url: "https://dr.example", ca_fingerprint: NEW_FP }),
    ),
    http.post(apiUrl("/remotes"), () =>
      HttpResponse.json(
        { code: "remote_unauthorized", message: "the remote cluster rejected the token" },
        { status: 400 },
      ),
    ),
  );
  renderPage(<RemotesManagePage />, { path: "/remotes/-manage", url: "/remotes/-manage?create=1" });
  const card = await screen.findByRole("form", { name: "Add a remote cluster" });
  await user.type(within(card).getByLabelText("URL"), "https://dr.example");
  await user.click(await within(card).findByRole("checkbox"));
  await user.type(within(card).getByLabelText("API token"), TOKEN);
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(await within(card).findByRole("alert")).toHaveTextContent(
    "The remote cluster rejected the API token (expired, deleted or revoked).",
  );
});

it("edits a remote, keeping the token unless the URL or CA changes", async () => {
  const dr = remote("dr");
  mockRemotes(dr);
  const bodies: unknown[] = [];
  server.use(
    http.put(apiUrl("/remotes/dr"), async ({ request }) => {
      bodies.push(await request.json());
      expect(request.headers.get("If-Match")).toBeNull();
      return HttpResponse.json(dr);
    }),
    http.post(apiUrl("/remotes/probe"), () =>
      HttpResponse.json({ url: "https://dr2.example", ca_fingerprint: dr.ca_fingerprint }),
    ),
  );
  renderPage(<RemotesManagePage />);
  await userEvent.click((await rowMenuItem("dr", "Edit"))!);
  let dialog = await screen.findByRole("dialog", { name: "Edit remote cluster dr" });
  expect(within(dialog).queryByLabelText("Name")).not.toBeInTheDocument();
  expect(within(dialog).getByLabelText("URL")).toHaveValue(dr.url);
  expect(within(dialog).getByText(dr.ca_fingerprint)).toBeVisible();
  // 저장된 지문은 이미 확인했다.
  expect(within(dialog).queryByRole("checkbox")).not.toBeInTheDocument();
  expect(within(dialog).getByText("A token is saved. Leave this empty to keep it.")).toBeVisible();
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Saved remote cluster dr.")).toBeInTheDocument();
  expect(bodies).toEqual([{ url: dr.url, ca_fingerprint: dr.ca_fingerprint }]);

  await userEvent.click((await rowMenuItem("dr", "Edit"))!);
  dialog = await screen.findByRole("dialog", { name: "Edit remote cluster dr" });
  await userEvent.clear(within(dialog).getByLabelText("URL"));
  await userEvent.type(within(dialog).getByLabelText("URL"), "https://dr2.example");
  expect(within(dialog).queryByText(dr.ca_fingerprint)).not.toBeInTheDocument();
  await userEvent.click(within(dialog).getByRole("button", { name: "Get the CA" }));
  await userEvent.click(await within(dialog).findByRole("checkbox"));
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(
    within(dialog).getByText("Enter the API token again: the URL or CA changed."),
  ).toBeVisible();
  await userEvent.type(within(dialog).getByLabelText("API token"), TOKEN);
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  await vi.waitFor(() => expect(bodies).toHaveLength(2));
  expect(bodies[1]).toEqual({
    url: "https://dr2.example",
    ca_fingerprint: dr.ca_fingerprint,
    token: TOKEN,
  });
});

it("deletes a remote", async () => {
  let deleted = false;
  server.use(
    http.get(apiUrl("/remotes"), () =>
      HttpResponse.json({ revision: 1, items: deleted ? [] : [remote("dr")] }),
    ),
    http.delete(apiUrl("/remotes/dr"), () => {
      deleted = true;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<RemotesManagePage />);
  await userEvent.click((await rowMenuItem("dr", "Delete"))!);
  const dialog = await screen.findByRole("alertdialog", { name: "Delete remote cluster dr?" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
  expect(await screen.findByText("Deleted remote cluster dr.")).toBeInTheDocument();
  expect(await screen.findByText("No remote clusters.")).toBeInTheDocument();
});

it("gets the token by signing in to the remote, then adds the remote with it (plan 122)", async () => {
  const user = userEvent.setup();
  mockRemotes();
  let signIn: Record<string, unknown> | undefined;
  let body: unknown;
  server.use(
    http.post(apiUrl("/remotes/probe"), () =>
      HttpResponse.json({ url: "https://dr.example", ca_fingerprint: NEW_FP }),
    ),
    http.post(apiUrl("/remotes/token"), async ({ request }) => {
      signIn = (await request.json()) as Record<string, unknown>;
      return HttpResponse.json({ token: TOKEN, name: "remote-prod", rotatable: true });
    }),
    http.post(apiUrl("/remotes"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(remote("dr"), { status: 201 });
    }),
  );
  renderPage(<RemotesManagePage />, { path: "/remotes/-manage", url: "/remotes/-manage?create=1" });
  const card = await screen.findByRole("form", { name: "Add a remote cluster" });
  await user.type(within(card).getByLabelText("URL"), "https://dr.example");
  await user.click(await within(card).findByRole("checkbox"));
  await user.click(within(card).getByRole("radio", { name: "Sign in to get a token" }));
  expect(within(card).queryByLabelText("API token")).not.toBeInTheDocument();
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent("Enter the remote username.");
  await user.type(within(card).getByLabelText("Remote username"), "ops");
  await user.type(within(card).getByLabelText("Remote password"), "pw-1");
  await user.type(within(card).getByLabelText("Two-factor code (if any)"), "123456");
  expect(within(card).getByLabelText("Expires")).toHaveValue("90");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  await waitFor(() => expect(body).toBeDefined());
  expect(signIn).toMatchObject({
    url: "https://dr.example",
    ca_fingerprint: NEW_FP,
    username: "ops",
    password: "pw-1",
    otp: "123456",
    expires_at: expect.any(Number),
  });
  // 원격 등록에는 받은 토큰만 — 암호는 없다.
  expect(body).toEqual({
    name: "dr",
    url: "https://dr.example",
    ca_fingerprint: NEW_FP,
    token: TOKEN,
  });
});

it("warns on the list when a remote token will expire without rotating (plan 122)", async () => {
  const soon = Math.floor(Date.now() / 1000) + 5 * 86_400;
  mockRemotes(
    remote("dr", {
      token: {
        expires_at: soon,
        rotatable: false,
        rotation_ends_at: null,
        rotated_at: null,
        error: null,
      },
    }),
    remote("ok", {
      token: {
        expires_at: soon,
        rotatable: true,
        rotation_ends_at: null,
        rotated_at: null,
        error: null,
      },
    }),
  );
  renderPage(<RemotesManagePage />);
  const row = (await screen.findByText("dr")).closest("tr")!;
  expect(row).toHaveTextContent("Token: 5 days left");
  expect(screen.getByText("ok").closest("tr")).not.toHaveTextContent("days left");
});
