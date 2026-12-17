import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import { CertificatesPage } from "@/certs/CertificatesPage";
import { daysLeft, expiryTone, http01Missing, splitNames } from "@/certs/api";
import { resetTasks } from "@/tasks/tasks";
import { expectNoAxeViolations } from "@/test/axe";
import { account, certificate, dnsProvider } from "@/test/declarative";
import { NODE, task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

afterEach(() => {
  toast.dismiss();
  resetTasks();
});

const OPERATOR = { ...ADMIN, role: "operator" as const };
const LISTENING = {
  ...NODE,
  id: "n2",
  name: "node-b",
  status: { ...NODE.status, features: ["http01"] },
};
const LE = account("le");
const CF = dnsProvider("cf");
const API = certificate("api", 45);
const SOON = certificate("old", 3, { failures: 2, error: "rate limited" });

function mockCerts({ accounts = [LE], dns = [CF], certs = [API, SOON] } = {}) {
  mockLists({ node: [NODE, LISTENING] });
  server.use(
    http.get(apiUrl("/acme-accounts"), () => HttpResponse.json({ revision: 1, items: accounts })),
    http.get(apiUrl("/acme-dns"), () => HttpResponse.json({ revision: 1, items: dns })),
    http.get(apiUrl("/certificates"), () => HttpResponse.json({ revision: 1, items: certs })),
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json({ name: "lab", ca_fingerprint: "sha256:00ff", node: "n1", members: [] }),
    ),
  );
}

it("computes expiry, HTTP-01 coverage and name lists", () => {
  expect(daysLeft(86_400 * 10, 0)).toBe(10);
  expect(expiryTone(3)).toBe("danger");
  expect(expiryTone(15)).toBe("warning");
  expect(expiryTone(60)).toBe("success");
  const witness = { ...NODE, id: "w", name: "w", spec: { ...NODE.spec, witness: true } };
  expect(http01Missing([NODE, LISTENING, witness], false, [])).toEqual(["node-a"]);
  expect(http01Missing([NODE, LISTENING], true, ["n2"])).toEqual([]);
  expect(splitNames("a.example.com, {node}.example.com\n*.x.org")).toEqual([
    "a.example.com",
    "{node}.example.com",
    "*.x.org",
  ]);
});

it("lists certificates with expiry and failure chips, accounts and DNS providers, and passes axe", async () => {
  mockCerts();
  const { container } = renderPage(<CertificatesPage />, { path: "/settings/certificates" });
  // 설정 틀: 카드 안 줄(계획 85-7)
  const table = await screen.findByRole("region", { name: "Certificates" });
  const row = (card: HTMLElement, name: string) =>
    within(card)
      .getByText(name, { selector: "[data-setting-name]" })
      .closest<HTMLElement>("[data-setting]")!;
  const api = await waitFor(() => row(table, "api"));
  expect(api).toHaveTextContent("45 days left");
  expect(api).toHaveTextContent("Shared");
  expect(api).toHaveTextContent("DNS-01 (cf)");
  const old = row(table, "old");
  expect(old).toHaveTextContent("3 days left");
  expect(old).toHaveTextContent("2 failures");
  expect(old).toHaveTextContent("rate limited");
  const accounts = screen.getByRole("region", { name: "ACME accounts" });
  expect(row(accounts, "le")).toHaveTextContent("Registered");
  expect(screen.getByRole("region", { name: "DNS providers" })).toHaveTextContent("Cloudflare");
  // 노드 HTTPS 인증서를 서명하는 클러스터 CA(계획 85-4 — 옛 클러스터 화면에서 옮김): 지문·복사·내려받기
  const ca = screen.getByRole("region", { name: "Certificate authority" });
  expect(await within(ca).findByText("sha256:00ff")).toBeInTheDocument();
  expect(within(ca).getByRole("button", { name: "Copy the CA fingerprint" })).toBeInTheDocument();
  expect(within(ca).getByRole("link", { name: "Download the CA" })).toHaveAttribute(
    "href",
    "/api/v1/cluster/ca",
  );
  // DNS 비밀은 보기에 없다
  expect(container).not.toHaveTextContent("api_token");
  await expectNoAxeViolations(container);
});

it("renews a certificate now", async () => {
  const user = userEvent.setup();
  mockCerts();
  let renewed = "";
  server.use(
    http.post(apiUrl("/certificates/:key/actions/renew"), ({ params }) => {
      renewed = String(params.key);
      return HttpResponse.json({ tasks: [task("t1", "acme-order", API.id)] }, { status: 202 });
    }),
  );
  renderPage(<CertificatesPage />, { path: "/settings/certificates" });
  await user.click(await screen.findByRole("button", { name: "Renew now api" }));
  await waitFor(() => expect(renewed).toBe(API.id));
});

it("shows no write buttons to users without cluster.admin", async () => {
  mockCerts();
  renderPage(<CertificatesPage />, { path: "/settings/certificates", as: OPERATOR });
  await screen.findByText("api");
  expect(screen.queryByRole("button", { name: /^Renew/ })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /^Actions for/ })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: /^Delete/ })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Add certificate" })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Add account" })).not.toBeInTheDocument();
});

it("registers an ACME account from the quick card only after agreeing to the terms, with EAB", async () => {
  const user = userEvent.setup();
  mockCerts({ accounts: [], certs: [] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/acme-accounts"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(account("zero"), { status: 201 });
    }),
  );
  const { container } = renderPage(<CertificatesPage />, { path: "/settings/certificates" });
  expect(
    await screen.findByText(
      "To get a certificate, first add an ACME account (your account at the certificate authority) below.",
    ),
  ).toBeInTheDocument();
  await user.click(screen.getAllByRole("button", { name: "Add account" })[0]!);
  const card = await screen.findByRole("form", { name: "New ACME account" });
  // 기본값: 이름 le(이름 칸에 초점), Let's Encrypt(자동 칩), 약관 동의
  await waitFor(() => expect(within(card).getByLabelText("Name")).toHaveFocus());
  expect(within(card).getByLabelText("Name")).toHaveValue("le");
  expect(
    within(card).getByRole("button", {
      name: "Directory: Let's Encrypt (auto: Free, and every browser trusts it)",
    }),
  ).toBeInTheDocument();
  expect(within(card).queryByLabelText("EAB key id")).not.toBeInTheDocument();
  await expectNoAxeViolations(container);
  await user.click(within(card).getByRole("button", { name: /^Directory/ }));
  await user.selectOptions(within(card).getByLabelText("Directory"), "zerossl");
  // 디렉터리를 따라 이름이 바뀌고(자동), EAB 칸이 펼쳐진다
  expect(within(card).getByLabelText("Name")).toHaveValue("zerossl");
  await fillIn(user, "Name", "zero", card);
  await user.type(within(card).getByLabelText("EAB key id"), "kid-1");
  const hmac = within(card).getByLabelText("EAB HMAC key");
  expect(hmac).toHaveAttribute("type", "password");
  await user.type(hmac, "c2VjcmV0");
  await user.click(within(card).getByRole("checkbox", { name: /terms of service/ }));
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent(
    "You must agree to the CA's terms of service.",
  );
  expect(body).toBeUndefined();
  await user.click(within(card).getByRole("checkbox", { name: /terms of service/ }));
  await user.click(within(card).getByLabelText("Name"));
  await user.keyboard("{Enter}");
  await waitFor(() =>
    expect(body).toEqual({
      name: "zero",
      directory: "zerossl",
      agree_tos: true,
      eab: { kid: "kid-1", hmac_key: "c2VjcmV0" },
    }),
  );
  // 하나 더: 카드는 비워지고 비밀은 남지 않는다
  await waitFor(() => expect(within(card).getByLabelText("Name")).toHaveValue("le"));
  expect(within(card).queryByLabelText("EAB HMAC key")).not.toBeInTheDocument();
  // Esc는 접기 — 초점은 연 단추로
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("form", { name: "New ACME account" })).not.toBeInTheDocument();
});

it("adds a DNS provider from the quick card with its secret in a password field", async () => {
  const user = userEvent.setup();
  mockCerts({ dns: [] });
  let body: unknown;
  server.use(
    http.post(apiUrl("/acme-dns"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(dnsProvider("ns1"), { status: 201 });
    }),
  );
  renderPage(<CertificatesPage />, { path: "/settings/certificates" });
  await user.click(await screen.findByRole("button", { name: "Add DNS provider" }));
  const card = await screen.findByRole("form", { name: "New DNS provider" });
  await user.selectOptions(within(card).getByLabelText("Provider"), "rfc2136");
  // 이름은 종류에서(자동 칩), 꼭 필요한 칸만 보인다
  expect(
    within(card).getByRole("button", { name: "Name: rfc2136 (auto: From the provider kind)" }),
  ).toBeInTheDocument();
  expect(within(card).queryByLabelText("Zone")).not.toBeInTheDocument();
  await user.type(within(card).getByLabelText("Server (ip:53)"), "192.0.2.53:53");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent("Enter TSIG key name.");
  expect(body).toBeUndefined();
  await user.type(within(card).getByLabelText("TSIG key name"), "acme.");
  const secret = within(card).getByLabelText("TSIG secret (base64)");
  expect(secret).toHaveAttribute("type", "password");
  expect(within(card).getAllByText(/not shown again after saving/)).toHaveLength(1);
  await user.type(secret, "a2V5");
  await user.click(within(card).getByRole("button", { name: /^Name/ }));
  await fillIn(user, /^Name$/, "ns1", card);
  // 자세히: 고를 수 있는 칸과 맡는 영역
  await user.click(within(card).getByRole("button", { name: "More options…" }));
  expect(within(card).getByLabelText("Zone")).toBeInTheDocument();
  await user.type(within(card).getByLabelText("Zones"), "example.com");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  await waitFor(() =>
    expect(body).toEqual({
      name: "ns1",
      provider: { kind: "rfc2136", server: "192.0.2.53:53", key_name: "acme.", secret: "a2V5" },
      zones: ["example.com"],
    }),
  );
});

it("composes a certificate: names as chips, HTTP-01 warning, first problem, body as before", async () => {
  const user = userEvent.setup();
  mockCerts();
  let body: unknown;
  server.use(
    http.post(apiUrl("/certificates"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(certificate("vip", 90), { status: 201 });
    }),
  );
  renderPage(<CertificatesPage />, { path: "/settings/certificates" });
  await user.click(await screen.findByRole("button", { name: "Add certificate" }));
  await screen.findByRole("dialog", { name: "Add a certificate" });
  // 계정이 하나면 그것, DNS 공급자가 있으면 DNS-01과 그 공급자(자동)
  expect(screen.getByRole("button", { name: "ACME account: le" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "DNS provider: cf" })).toBeInTheDocument();
  const names = await openPanel(user, "Domain names");
  await user.type(within(names).getByLabelText("Domain names"), "*.example.com{Enter}");
  expect(within(names).getByRole("button", { name: "Remove *.example.com" })).toBeInTheDocument();
  await user.keyboard("{Enter}");
  // 이름은 첫 이름에서(자동)
  expect(screen.getByRole("button", { name: /^Name: wildcard/ })).toBeInTheDocument();
  const name = await openPanel(user, "Name");
  await fillIn(user, "Name", "vip", name);
  await user.keyboard("{Enter}");
  const challenge = await openPanel(user, "Ownership check");
  await choose(user, challenge, "HTTP-01");
  // 포트 80 리스너가 없는 노드는 알림(막지 않음), 와일드카드 + HTTP-01은 막음 → 만들기가 그 패널로
  expect(screen.getAllByText(/Missing on: node-a\./).length).toBeGreaterThan(0);
  await create(user);
  const back = await screen.findByRole("dialog", { name: /^Domain names/ });
  expect(within(back).getByText("Wildcard names need DNS-01.")).toBeInTheDocument();
  expect(body).toBeUndefined();
  await user.keyboard("{Escape}");
  await choose(user, await openPanel(user, "Ownership check"), "DNS-01");
  await choose(user, await openPanel(user, "Profile"), "shortlived");
  await create(user);
  await waitFor(() =>
    expect(body).toEqual({
      name: "vip",
      account: "le",
      names: ["*.example.com"],
      scope: { kind: "shared" },
      challenge: { kind: "dns01", dns: "cf" },
      key: "ecdsa-p256",
      precheck: true,
      profile: "shortlived",
    }),
  );
});

it("registers the first ACME account inside the certificate composer", async () => {
  const user = userEvent.setup();
  let accounts: ReturnType<typeof account>[] = [];
  mockCerts({ accounts: [], dns: [], certs: [] });
  server.use(
    http.get(apiUrl("/acme-accounts"), () => HttpResponse.json({ revision: 1, items: accounts })),
    http.post(apiUrl("/acme-accounts"), async ({ request }) => {
      const sent = (await request.json()) as { name: string };
      accounts = [account(sent.name)];
      return HttpResponse.json(accounts[0], { status: 201 });
    }),
  );
  renderPage(<CertificatesPage />, { path: "/settings/certificates" });
  // 계정이 없어도 막다른 길이 아니다 — 계정 패널 안 빠른 카드
  const empty = (await screen.findByText("No certificates.")).closest<HTMLElement>(
    "[data-slot=empty-state]",
  )!;
  // 만들기 단추는 비었어도 머리에 하나만 있다(빈 상태 판에는 없다)
  expect(within(empty).queryByRole("button", { name: "Add certificate" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Add certificate" }));
  await screen.findByRole("dialog", { name: "Add a certificate" });
  const picker = await openPanel(user, "ACME account");
  expect(within(picker).getByText(/No ACME account yet/)).toBeInTheDocument();
  await user.click(within(picker).getByRole("button", { name: "Add account" }));
  const card = within(picker).getByRole("form", { name: "New ACME account" });
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(await screen.findByRole("button", { name: "ACME account: le" })).toBeInTheDocument();
});

it("opens the composer from ?create=1 and makes a similar certificate with a new name", async () => {
  const user = userEvent.setup();
  mockCerts();
  renderPage(<CertificatesPage />, {
    path: "/settings/certificates",
    url: "/settings/certificates?create=1&from=api",
  });
  await screen.findByRole("dialog", { name: "Add a certificate" });
  expect(screen.getByRole("button", { name: "Domain names: api.example.com" })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /^Name: api-2/ })).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await waitFor(() =>
    expect(screen.queryByRole("dialog", { name: "Add a certificate" })).not.toBeInTheDocument(),
  );
  await user.click((await rowMenuItem("old", "Create similar…"))!);
  await screen.findByRole("dialog", { name: "Add a certificate" });
  expect(screen.getByRole("button", { name: /^Name: old-2/ })).toBeInTheDocument();
});

it("explains empty lists and starts from the ACME account", async () => {
  const user = userEvent.setup();
  mockCerts({ accounts: [], dns: [], certs: [] });
  renderPage(<CertificatesPage />, { path: "/settings/certificates" });
  const accounts = (await screen.findByText("No ACME accounts.")).closest<HTMLElement>(
    "[data-slot=empty-state]",
  )!;
  expect(accounts).toHaveTextContent("All it needs is an email and accepting the terms.");
  expect(within(accounts).getByRole("button", { name: "Learn more" })).toBeInTheDocument();
  const dns = screen
    .getByText("No DNS providers.")
    .closest<HTMLElement>("[data-slot=empty-state]")!;
  expect(dns).toHaveTextContent("wildcard names");
  // 만들기 단추는 비었어도 머리에 하나만 있다(빈 상태 판에는 없다)
  expect(within(accounts).queryByRole("button", { name: "Add account" })).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Add account" }));
  expect(await screen.findByRole("form", { name: "New ACME account" })).toBeInTheDocument();
});
