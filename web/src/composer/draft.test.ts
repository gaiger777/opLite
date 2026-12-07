import { DRAFT_TTL_MS, putDraft, takeDraft, withoutSecrets } from "@/composer/draft";

afterEach(() => {
  sessionStorage.clear();
  vi.restoreAllMocks();
});

it("hands values to the flow once", () => {
  const id = putDraft("network", { name: "web", subnets: [{ cidr: "10.30.0.0/24" }] })!;
  expect(id).toMatch(/^[a-z0-9]+$/);
  expect(takeDraft("network", id)).toEqual({ name: "web", subnets: [{ cidr: "10.30.0.0/24" }] });
  expect(takeDraft("network", id)).toBeNull();
});

it("gives nothing to another flow and leaves it for the right one", () => {
  const id = putDraft("network", { name: "web" })!;
  expect(takeDraft("pool", id)).toBeNull();
  expect(takeDraft("network", id)).toEqual({ name: "web" });
});

it("expires after ten minutes and sweeps old drafts", () => {
  const id = putDraft("pool", { name: "a" }, { now: 1_000 })!;
  expect(takeDraft("pool", id, 1_000 + DRAFT_TTL_MS + 1)).toBeNull();
  const old = putDraft("pool", { name: "b" }, { now: 1_000 })!;
  putDraft("pool", { name: "c" }, { now: 1_000 + DRAFT_TTL_MS + 1 });
  expect(sessionStorage.getItem(`composer:draft:${old}`)).toBeNull();
});

it("never stores secrets", () => {
  const id = putDraft(
    "realm",
    {
      name: "corp",
      bind_password: "hunter2",
      oidc: { client_id: "x", client_secret: "s" },
      s3: [{ access_key: "AK", secret_key: "SK", bucket: "b" }],
      ssh_keys: ["ssh-ed25519 AAA"],
      token: "t",
      eab: { hmac: "h", kid: "k" },
      pin: "1234",
    },
    { secrets: ["pin"] },
  )!;
  const raw = sessionStorage.getItem(`composer:draft:${id}`)!;
  for (const secret of ["hunter2", '"s"', "AK", "SK", '"t"', '"h"', "1234"]) {
    expect(raw).not.toContain(secret);
  }
  expect(takeDraft("realm", id)).toEqual({
    name: "corp",
    oidc: { client_id: "x" },
    s3: [{ bucket: "b" }],
    ssh_keys: ["ssh-ed25519 AAA"],
    eab: { kid: "k" },
  });
  expect(withoutSecrets({ password: "p", passwordless: true })).toEqual({ passwordless: true });
});

it("returns null when storage is unavailable or broken", () => {
  sessionStorage.setItem("composer:draft:bad", "{not json");
  expect(takeDraft("pool", "bad")).toBeNull();
  vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
    throw new Error("quota");
  });
  expect(putDraft("pool", { name: "a" })).toBeNull();
});
