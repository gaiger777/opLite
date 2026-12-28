import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { TlsCertificatesPage } from "@/lb/tls/TlsCertificatesPage";
import { expectNoAxeViolations } from "@/test/axe";
import { lbView } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const ID = "019a0f3c-0000-7000-800d-000000000001";
const CERT = {
  id: ID,
  name: "own",
  revision: 3,
  labels: {},
  spec: { chain_pem: "C" },
  status: {},
  names: ["www.a.test"],
  not_before: 0,
  not_after: Math.floor(Date.now() / 1000) + 5 * 86_400 + 60,
};
const CHAIN = "-----BEGIN CERTIFICATE-----\nAA\n-----END CERTIFICATE-----";
const KEY = "-----BEGIN PRIVATE KEY-----\nBB\n-----END PRIVATE KEY-----";

function serve(items: unknown[], lbs: unknown[] = []) {
  mockLists({});
  server.use(
    http.get(apiUrl("/tls-certificates"), () => HttpResponse.json({ revision: 9, items })),
    http.get(apiUrl("/load-balancers"), () => HttpResponse.json({ revision: 9, items: lbs })),
  );
}

it("lists certificates with their expiry and users, and replaces the pair with If-Match", async () => {
  const lb = lbView("web-lb", {
    network: "t1",
    listeners: [
      {
        protocol: "tcp",
        port: 443,
        tls: { certificates: [{ uploaded: ID }], min_version: "1.2" },
      },
    ],
  });
  serve([CERT], [lb]);
  const sent: { match: string | null; body: unknown }[] = [];
  server.use(
    http.patch(apiUrl(`/tls-certificates/${ID}`), async ({ request }) => {
      sent.push({ match: request.headers.get("If-Match"), body: await request.json() });
      return HttpResponse.json({ ...CERT, revision: 4 });
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<TlsCertificatesPage />);
  const row = await screen.findByRole("row", { name: /own/ });
  expect(within(row).getByText("www.a.test")).toBeVisible();
  expect(within(row).getByText("5 days left")).toBeVisible();
  expect(await within(row).findByRole("link", { name: "web-lb" })).toBeVisible();
  await expectNoAxeViolations(container);

  await user.click(within(row).getByRole("button", { name: /^Replace certificate/ }));
  const sheet = await screen.findByRole("dialog", { name: "Replace own" });
  await user.click(within(sheet).getByLabelText("Certificate (PEM)"));
  await user.paste(CHAIN);
  await user.click(within(sheet).getByLabelText("Private key (PEM)"));
  await user.paste("-----BEGIN ENCRYPTED PRIVATE KEY-----");
  await user.click(within(sheet).getByRole("button", { name: "Replace certificate" }));
  expect(await within(sheet).findByText(/^This key has a passphrase/)).toBeVisible();
  expect(sent).toHaveLength(0);
  await user.clear(within(sheet).getByLabelText("Private key (PEM)"));
  await user.click(within(sheet).getByLabelText("Private key (PEM)"));
  await user.paste(KEY);
  await user.click(within(sheet).getByRole("button", { name: "Replace certificate" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({ match: "3", body: { chain_pem: CHAIN, key_pem: KEY } });
});

it("uploads a certificate", async () => {
  serve([]);
  const sent: unknown[] = [];
  server.use(
    http.post(apiUrl("/tls-certificates"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(CERT, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<TlsCertificatesPage />);
  await user.click(await screen.findByRole("button", { name: "Upload a certificate" }));
  const sheet = await screen.findByRole("dialog");
  await user.type(within(sheet).getByLabelText("Name"), "own");
  await user.click(within(sheet).getByLabelText("Certificate (PEM)"));
  await user.paste(CHAIN);
  await user.click(within(sheet).getByLabelText("Private key (PEM)"));
  await user.paste(KEY);
  await user.click(within(sheet).getByRole("button", { name: "Upload a certificate" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({ name: "own", spec: { chain_pem: CHAIN, key_pem: KEY } });
});
