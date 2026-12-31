import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { Principal } from "@/api/types";
import { BucketPage } from "@/buckets/BucketPage";
import {
  type Bucket,
  bucketErrors,
  type BucketKey,
  bucketSettings,
  bucketState,
  type Connection,
  expiresAt,
  keyErrors,
  keyState,
  NEW_BUCKET,
  snippet,
  validBucketName,
  valuesOf,
} from "@/buckets/buckets";
import { BucketsPage } from "@/buckets/BucketsPage";
import { s3Errors, type S3View } from "@/buckets/s3";
import { S3Section } from "@/buckets/S3Section";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE as NODE_FIXTURE, task } from "@/test/fixtures";
import { ADMIN, mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const GIB = 1024 ** 3;
const DAY = 24 * 3_600_000;
const NODE = {
  ...NODE_FIXTURE,
  status: { ...NODE_FIXTURE.status, features: ["s3-buckets", "ceph-s3"] },
};
const CONNECTION: Connection = {
  endpoint: "https://s3.example.com",
  region: "default",
  ca_pem: "-----BEGIN CERTIFICATE-----\nCA\n",
};
const S3: S3View = {
  settings: { host: "s3.example.com", addresses: ["10.0.0.50/24", "10.0.0.51/24"], port: 443 },
  gateways: [
    { node: NODE.id, name: "node1", state: "ok" },
    { node: "019a0f3c-0000-7000-8000-000000000999", name: "node2", state: "silent" },
  ],
  addresses: [{ address: "10.0.0.50/24", node: "node1" }, { address: "10.0.0.51/24" }],
  certificate: { names: ["s3.example.com"] },
};
const SECRET = "s3cr3t-value-shown-once";
/** 옛 키가 먼저 만료되면 서버가 겹치는 시간보다 이른 때를 준다. */
const OLD_UNTIL = Date.UTC(2027, 0, 2, 3, 4);

function key(name: string, more: Partial<BucketKey> = {}): BucketKey {
  return { uid: `uid-${name}`, name, access_key: `AK-${name}`, ...more } as BucketKey;
}

function bucket(
  name: string,
  spec: Partial<Bucket["spec"]> = {},
  status: Partial<Bucket["status"]> = {},
): Bucket {
  return {
    id: `019a0f3c-0000-7000-8003-${name.padStart(12, "0").slice(-12)}`,
    name,
    revision: 7,
    labels: {},
    spec,
    status: { ready: true, deleting: false, ...status },
  } as Bucket;
}

/** 목록을 주고, 보낸 요청(경로·If-Match·본문)을 모은다 */
function serve(items: Bucket[], s3: S3View | null = S3) {
  mockLists({ node: [NODE], folder: [] });
  const sent: { call: string; match: string | null; body: unknown }[] = [];
  const note = async (request: Request) => {
    const url = new URL(request.url);
    const text = await request.text();
    sent.push({
      call: `${request.method} ${url.pathname.replace(/^.*\/api\/v\d+/, "")}${url.search}`,
      match: request.headers.get("If-Match"),
      body: text === "" ? null : JSON.parse(text),
    });
  };
  const record = async ({ request }: { request: Request }) => {
    await note(request);
    return HttpResponse.json(task("t1", "bucket-apply", items[0]?.id ?? "x"), { status: 202 });
  };
  const made = async ({ request }: { request: Request }) => {
    await note(request);
    const rotated = request.url.endsWith("/rotate") && { old_expires_at: OLD_UNTIL };
    return HttpResponse.json(
      { name: "app", access_key: "AK-new", secret_key: SECRET, applied: true, ...rotated },
      { status: 201 },
    );
  };
  server.use(
    http.get(apiUrl("/ceph/s3"), () =>
      s3
        ? HttpResponse.json(s3)
        : HttpResponse.json({ code: "not_found", message: "S3 is not enabled" }, { status: 404 }),
    ),
    http.get(apiUrl("/buckets"), () => HttpResponse.json({ revision: 9, items })),
    http.get(apiUrl("/buckets/:key/connection"), () => HttpResponse.json(CONNECTION)),
    http.post(apiUrl("/buckets"), record),
    http.patch(apiUrl("/buckets/:key"), record),
    http.delete(apiUrl("/buckets/:key"), record),
    http.post(apiUrl("/buckets/:key/keys"), made),
    http.post(apiUrl("/buckets/:key/keys/:name/rotate"), made),
    http.patch(apiUrl("/buckets/:key/keys/:name"), record),
    http.delete(apiUrl("/buckets/:key/keys/:name"), record),
  );
  return sent;
}

const show = (b: Bucket, principal: Principal = ADMIN) =>
  renderPage(<BucketPage />, {
    path: "/buckets/:name",
    url: `/buckets/${b.name}`,
    as: principal,
  });

it("checks names, limits and days before sending, like the server", () => {
  expect(["abc", "a-1", "a".repeat(63)].every(validBucketName)).toBe(true);
  expect(["ab", "-ab", "ab-", "Ab1", "a.b", "a".repeat(64)].some(validBucketName)).toBe(false);
  expect(Object.values(bucketErrors(NEW_BUCKET)).filter(Boolean)).toEqual([]);
  const wrong = { ...NEW_BUCKET, limit: "x", objects: "0", locked: true, lockDays: "4000" };
  expect(bucketErrors({ ...wrong, expire: "1.5", oldVersions: "0" })).toEqual({
    limit: "buckets.errors.limit",
    objects: "buckets.errors.objects",
    lockDays: "buckets.errors.days",
    expire: "buckets.errors.days",
    oldVersions: "buckets.errors.days",
  });
  // 비운 칸은 제한을 푼다. 잠금은 버전 관리를 함께 켠다.
  expect(bucketSettings(NEW_BUCKET)).toEqual({
    quota_bytes: null,
    quota_objects: null,
    versioning: false,
    lock_days: null,
    lifecycle: {},
  });
  const full = { limit: "1.5", objects: "10", versioning: false, locked: true, lockDays: "7" };
  const body = bucketSettings({ ...full, expire: "30", oldVersions: "5" });
  expect(body).toEqual({
    quota_bytes: 1.5 * GIB,
    quota_objects: 10,
    versioning: true,
    lock_days: 7,
    lifecycle: { expire_days: 30, old_versions_days: 5 },
  });
  const back = valuesOf(bucket("b", body as Bucket["spec"]));
  expect(bucketSettings(back)).toEqual(body);
});

it("tells the states of buckets and keys apart", () => {
  expect(bucketState(bucket("b"))).toBe("ready");
  expect(bucketState(bucket("b", {}, { ready: false }))).toBe("creating");
  expect(bucketState(bucket("b", {}, { deleting: true }))).toBe("deleting");
  // 실패는 할 일이 서로 다르다: 다시 저장, 다시 삭제, 기다리기
  expect(bucketState(bucket("b", {}, { ready: false, error: "no" }))).toBe("createFailed");
  expect(bucketState(bucket("b", {}, { error: "no", deleting: true }))).toBe("deleteFailed");
  expect(bucketState(bucket("b", {}, { error: "no" }))).toBe("applyFailed");
  const now = 1_000 * DAY;
  const states = [
    key("k", { access_key: undefined }),
    key("k"),
    key("k", { expires_at: now + 8 * DAY }),
    key("k", { expires_at: now + DAY }),
    key("k", { expires_at: now }),
    key("k", { expires_at: now + DAY, replaced: true }),
    key("k", { expires_at: now, disabled: true }),
  ].map((k) => keyState(k, now));
  expect(states).toEqual([
    "creating",
    "active",
    "active",
    "expiring",
    "expired",
    "replaced",
    "disabled",
  ]);
  const v = { name: "app", access: "read_only", expiry: "never", sources: "" } as const;
  expect(Object.values(keyErrors(v)).filter(Boolean)).toEqual([]);
  expect(keyErrors({ ...v, sources: "10.0.0.0/24, 10.0.0.9 fd00::/8" }).sources).toBeUndefined();
  expect(keyErrors({ ...v, sources: "web-1" }).sources).toBeDefined();
  expect(keyErrors({ ...v, sources: Array(9).fill("10.0.0.1").join(",") }).sources).toBeDefined();
  expect(keyErrors({ ...v, name: "a".repeat(60) }).name).toBeDefined();
  expect(expiresAt("30", now)).toBe(now + 30 * DAY);
  expect(expiresAt("never", now)).toBeNull();
});

it("writes settings a client can use as they are", () => {
  const made = { access_key: "AK", secret_key: "SK" };
  const aws = snippet("aws", "logs", CONNECTION, made);
  expect(aws).toContain("export AWS_SECRET_ACCESS_KEY=SK");
  expect(aws).toContain("aws --endpoint-url https://s3.example.com s3 ls s3://logs");
  expect(aws).toContain("AWS_CA_BUNDLE");
  // 쓰기 전용 키는 목록을 볼 수 없다.
  expect(snippet("aws", "logs", CONNECTION, made, "write_only")).not.toContain("s3 ls");
  // 읽기 전용 키는 올릴 수 없다.
  const read = snippet("aws", "logs", CONNECTION, made, "read_only");
  expect(read).toContain("s3 cp s3://logs/file.txt .");
  expect(read).toContain("s3 ls s3://logs");
  expect(read).not.toContain("file.txt s3://logs");
  expect(snippet("rclone", "logs", CONNECTION, made, "read_only")).toContain(
    "copy orbivisor:logs ./data",
  );
  const rclone = snippet("rclone", "logs", { ...CONNECTION, ca_pem: undefined }, made);
  expect(rclone).toContain("secret_access_key = SK");
  expect(rclone).toContain("no_check_bucket = true");
  expect(rclone).not.toContain("--ca-cert");
  // 키가 없으면 자리만 적는다.
  expect(snippet("env", "logs", CONNECTION)).toContain("S3_SECRET_KEY=<SECRET_KEY>");
});

it("checks the gateway settings", () => {
  const ok = { host: "s3.example.com", addresses: "10.0.0.5/24, 10.0.0.6/24", port: "443" };
  const v = { ...ok, certificate: "", nodes: [] };
  expect(Object.values(s3Errors(v)).filter(Boolean)).toEqual([]);
  expect(s3Errors({ ...v, host: "s3" }).host).toBeDefined();
  expect(s3Errors({ ...v, host: "S3.example.com" }).host).toBeDefined();
  expect(s3Errors({ ...v, addresses: "10.0.0.5" }).addresses).toBeDefined();
  expect(s3Errors({ ...v, port: "70000" }).port).toBeDefined();
  // 관리 API의 포트, IP 주소, 인증서에 넣지 못할 긴 이름
  expect(s3Errors({ ...v, port: "8006" }).port).toBeDefined();
  expect(s3Errors({ ...v, host: "10.0.0.5" }).host).toBeDefined();
  const long = (n: number) => `${"a".repeat(60)}.${"b".repeat(60)}.${"c".repeat(n - 122)}`;
  expect(s3Errors({ ...v, host: `${long(180)}.example` }).host).toBeUndefined();
  expect(s3Errors({ ...v, host: `${long(182)}.example` }).host).toBeDefined();
});

it("lists buckets with their usage, why one failed, and creates one", async () => {
  const user = userEvent.setup();
  const sent = serve([
    bucket(
      "logs",
      { quota_bytes: 10 * GIB, keys: [key("app")] },
      { used_bytes: GIB, objects: 1234 },
    ),
    bucket("broken", { lock_days: 30, versioning: true }, { ready: false, error: "no gateway" }),
  ]);
  const { container } = renderPage(<BucketsPage />, { path: "/buckets" });
  const logs = (await screen.findByRole("link", { name: "logs" })).closest("tr")!;
  expect(within(logs).getByText("1 GiB / 10 GiB")).toBeVisible();
  expect(within(logs).getByText("1,234")).toBeVisible();
  const broken = screen.getByRole("link", { name: "broken" }).closest("tr")!;
  expect(within(broken).getByText("no gateway")).toBeVisible();
  expect(within(broken).getByText("Locked for 30 days")).toBeVisible();
  await expectNoAxeViolations(container);

  await user.click(screen.getByRole("button", { name: "Create bucket" }));
  const form = await screen.findByRole("dialog");
  await user.type(within(form).getByLabelText("Name"), "Bad");
  await user.click(within(form).getByRole("button", { name: "Create bucket" }));
  expect(within(form).getByLabelText("Name")).toBeInvalid();
  expect(sent).toEqual([]);
  await user.clear(within(form).getByLabelText("Name"));
  await user.type(within(form).getByLabelText("Name"), "photos");
  await user.type(within(form).getByLabelText("Size limit (GiB)"), "5");
  await user.click(within(form).getByRole("checkbox", { name: /Object lock/ }));
  expect(within(form).getByRole("checkbox", { name: /Versioning/ })).toBeChecked();
  await user.click(within(form).getByRole("button", { name: "Create bucket" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({
    call: "POST /buckets",
    body: {
      name: "photos",
      spec: { quota_bytes: 5 * GIB, versioning: true, lock_days: 30, lifecycle: {} },
    },
  });
});

it("says how to enable S3 when it is off", async () => {
  serve([], null);
  renderPage(<BucketsPage />, { path: "/buckets" });
  expect(await screen.findByText("S3 is disabled")).toBeVisible();
  expect(screen.getByRole("link", { name: "Open the Ceph page" })).toHaveAttribute("href", "/ceph");
  expect(screen.queryByRole("button", { name: "Create bucket" })).toBeNull();
});

it("shows a new secret once and keeps the old key for the chosen time", async () => {
  const user = userEvent.setup();
  const logs = bucket("logs", { keys: [key("app")] }, { used_bytes: GIB, objects: 3 });
  const sent = serve([logs]);
  const { container } = show(logs);
  await user.click(await screen.findByRole("button", { name: "Add access key" }));
  const form = await screen.findByRole("dialog");
  // 이미 있는 이름은 보내기 앞서 막는다.
  await user.type(within(form).getByLabelText("Name"), "app");
  await user.click(within(form).getByRole("button", { name: "Add access key" }));
  expect(within(form).getByLabelText("Name")).toBeInvalid();
  await user.type(within(form).getByLabelText("Name"), "2");
  await user.click(within(form).getByRole("radio", { name: /Read only/ }));
  await user.type(within(form).getByLabelText("Allowed addresses"), "10.0.0.0/24");
  await user.click(within(form).getByRole("button", { name: "Add access key" }));
  const once = await screen.findByRole("dialog", { name: "Access key app" });
  expect(within(once).getByText(/cannot see the secret key again/)).toBeVisible();
  expect(within(once).getByLabelText("Secret key")).toHaveValue(SECRET);
  expect(await within(once).findByLabelText("AWS CLI settings")).toHaveTextContent(SECRET);
  expect(sent[0]).toMatchObject({
    body: { name: "app2", access: "read_only", sources: ["10.0.0.0/24"] },
  });
  // Esc로는 닫히지 않는다. 닫으면 화면 어디에도 비밀이 남지 않는다.
  await user.keyboard("{Escape}");
  expect(within(once).getByLabelText("Secret key")).toBeVisible();
  await user.click(within(once).getByRole("button", { name: "I saved it" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(document.body.innerHTML).not.toContain(SECRET);
  await expectNoAxeViolations(container);

  await user.click(screen.getByRole("button", { name: /Rotate/ }));
  const ask = await screen.findByRole("alertdialog");
  await user.selectOptions(within(ask).getByRole("combobox"), "72");
  await user.click(within(ask).getByRole("button", { name: "Rotate" }));
  const rotated = await screen.findByRole("dialog", { name: "Access key app" });
  const until = new Date(OLD_UNTIL).toLocaleString();
  expect(
    within(rotated).getByText(`The old key is renamed to app-old and works until ${until}.`),
  ).toBeVisible();
  expect(sent[1]).toMatchObject({
    call: `POST /buckets/${logs.id}/keys/app/rotate`,
    body: { overlap_hours: 72 },
  });
});

it("deletes the objects only when asked", async () => {
  const user = userEvent.setup();
  const logs = bucket("logs", { keys: [key("app")] }, { used_bytes: GIB, objects: 3 });
  const sent = serve([logs]);
  show(logs);
  await user.click(await screen.findByRole("button", { name: "Delete" }));
  const ask = await screen.findByRole("alertdialog");
  expect(within(ask).getByText("3 objects (1 GiB)")).toBeVisible();
  expect(within(ask).getByText("1 access key")).toBeVisible();
  await user.click(within(ask).getByRole("checkbox", { name: /Also delete all objects/ }));
  await user.type(within(ask).getByRole("textbox"), "logs");
  await user.click(within(ask).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  // 사용량을 다시 읽을 때마다 버전이 오르므로 버전을 묻지 않는다.
  expect(sent[0]).toMatchObject({ call: `DELETE /buckets/${logs.id}?purge=true`, match: null });
});

it("sends only the settings that were changed", async () => {
  const user = userEvent.setup();
  const logs = bucket("logs", { quota_bytes: 5 * GIB, lock_days: 30, versioning: true });
  const sent = serve([logs]);
  show(logs);
  await user.click(await screen.findByRole("button", { name: "Edit" }));
  const form = await screen.findByRole("dialog");
  await user.type(within(form).getByLabelText("Delete objects (days)"), "90");
  await user.click(within(form).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toEqual({
    call: `PATCH /buckets/${logs.id}`,
    match: null,
    body: { lifecycle: { expire_days: 90 } },
  });
});

it("offers what helps after a failed creation and a failed deletion", async () => {
  const user = userEvent.setup();
  const broken = bucket("broken", {}, { ready: false, error: "no gateway" });
  const sent = serve([broken]);
  const { unmount } = show(broken);
  expect(await screen.findByText("Creation failed")).toBeVisible();
  expect(screen.getByRole("button", { name: "Add access key" })).toBeDisabled();
  await user.click(screen.getByRole("button", { name: "Delete" }));
  const ask = await screen.findByRole("alertdialog");
  // 만들지 못한 버킷은 게이트웨이의 객체를 지우지 않으므로 묻지 않는다.
  expect(within(ask).getByText(/already exist on the gateway are not deleted/)).toBeVisible();
  expect(within(ask).queryByRole("checkbox")).toBeNull();
  await user.click(within(ask).getByRole("button", { name: "Cancel" }));
  await user.click(screen.getByRole("button", { name: "Edit" }));
  await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  expect(sent[0]).toMatchObject({ call: `PATCH /buckets/${broken.id}`, body: {} });
  unmount();
  const half = bucket("half", {}, { deleting: true, error: "gateway stopped" });
  serve([half]);
  show(half);
  expect(await screen.findByText("Deletion failed")).toBeVisible();
  expect(screen.getByRole("button", { name: "Delete" })).toBeEnabled();
  expect(screen.queryByRole("button", { name: "Edit" })).toBeNull();
});

it("does not say the old key stopped before the new one is applied", async () => {
  const user = userEvent.setup();
  const logs = bucket("logs", { keys: [key("app", { access: "write_only" })] });
  serve([logs]);
  server.use(
    http.post(apiUrl("/buckets/:key/keys/:name/rotate"), () =>
      HttpResponse.json(
        { name: "app", access_key: "AK-new", secret_key: SECRET, applied: false },
        { status: 201 },
      ),
    ),
  );
  show(logs);
  await user.click(await screen.findByRole("button", { name: /Rotate/ }));
  const ask = await screen.findByRole("alertdialog");
  await user.selectOptions(within(ask).getByRole("combobox"), "0");
  await user.click(within(ask).getByRole("button", { name: "Rotate" }));
  const made = await screen.findByRole("dialog", { name: "Access key app" });
  expect(within(made).getByText(/old key keeps working until/)).toBeVisible();
  expect(await within(made).findByLabelText("AWS CLI settings")).not.toHaveTextContent("s3 ls");
});

it("lets a viewer look without keys or changes", async () => {
  const logs = bucket("logs", { keys: [key("app")] }, { used_bytes: GIB, objects: 3 });
  serve([logs]);
  show(logs, { ...ADMIN, role: "viewer" } as Principal);
  expect(await screen.findByText("AK-app")).toBeVisible();
  for (const name of ["Add access key", "Edit", "Delete"]) {
    expect(screen.queryByRole("button", { name })).toBeNull();
  }
});

it("shows the gateways, what to do about a silent one, and changes the settings", async () => {
  const user = userEvent.setup();
  const sent: unknown[] = [];
  serve([]);
  server.use(
    http.get(apiUrl("/tls-certificates"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.get(apiUrl("/certificates"), () => HttpResponse.json({ revision: 1, items: [] })),
    http.patch(apiUrl("/ceph/s3"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(task("t1", "ceph-s3-set", "x"), { status: 202 });
    }),
  );
  const { container } = renderPage(<S3Section admin />, { path: "/ceph" });
  expect(await screen.findByText("https://s3.example.com")).toBeVisible();
  expect(screen.getByText(/No gateway answers on these addresses: 10.0.0.51\/24/)).toBeVisible();
  expect(screen.getByText("Not responding")).toBeVisible();
  await expectNoAxeViolations(container);
  await user.click(screen.getByRole("button", { name: "Edit" }));
  const form = await screen.findByRole("dialog");
  await user.clear(within(form).getByLabelText("Port"));
  await user.type(within(form).getByLabelText("Port"), "8443");
  await user.click(within(form).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  // 바꾼 것만 보낸다.
  expect(sent[0]).toEqual({ port: 8443 });
});

it("goes on with enabling S3 when no gateway was made", async () => {
  const user = userEvent.setup();
  const sent: unknown[] = [];
  serve([], { ...S3, gateways: [] });
  server.use(
    http.post(apiUrl("/ceph/s3"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(task("t1", "ceph-s3-enable", "x"), { status: 202 });
    }),
  );
  renderPage(<S3Section admin />, { path: "/ceph" });
  await user.click(await screen.findByRole("button", { name: "Add gateway" }));
  const form = await screen.findByRole("dialog");
  await user.click(within(form).getByRole("button", { name: "Add gateway" }));
  await waitFor(() => expect(sent).toEqual([{ s3: S3.settings, nodes: [NODE.name] }]));
});

it("shows the object limit of a bucket without a size limit", async () => {
  const logs = bucket("logs", { quota_objects: 90 }, { used_bytes: GIB, objects: 40 });
  serve([logs]);
  show(logs);
  expect(await screen.findByText("40 / 90")).toBeVisible();
});
