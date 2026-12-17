import { tokenProblem } from "@/remotes/tokenState";
import { signInProblem, signInRequest, EMPTY_SIGN_IN } from "@/remotes/SignIn";

const NOW = 1_800_000_000_000;
const secs = NOW / 1000;
const DAY = 86_400;
const remote = (token?: object) =>
  ({ status: { reachable: true, ...(token && { token }) } }) as Parameters<typeof tokenProblem>[0];

it("warns only when the remote token will run out without rotating (plan 122)", () => {
  expect(tokenProblem(remote(), NOW)).toBeNull();
  // 자동 교체가 잘 되면 조용하다.
  expect(tokenProblem(remote({ expires_at: secs + 5 * DAY, rotatable: true }), NOW)).toBeNull();
  expect(tokenProblem(remote({ expires_at: secs + 5 * DAY, rotatable: false }), NOW)).toEqual({
    kind: "expiring",
    days: 5,
    error: undefined,
  });
  expect(
    tokenProblem(remote({ expires_at: secs + 3 * DAY, rotatable: true, error: "HTTP 500" }), NOW),
  ).toMatchObject({ kind: "expiring", days: 3, error: "HTTP 500" });
  expect(tokenProblem(remote({ expires_at: secs + 40 * DAY, rotatable: false }), NOW)).toBeNull();
  expect(tokenProblem(remote({ expires_at: secs - 1, rotatable: true }), NOW)).toEqual({
    kind: "expired",
  });
  expect(
    tokenProblem(
      remote({ expires_at: secs + 60 * DAY, rotatable: true, rotation_ends_at: secs + 20 * DAY }),
      NOW,
    ),
  ).toEqual({ kind: "rotationEnding", days: 20 });
});

it("checks the sign-in fields and never sends an empty code", () => {
  const s = { ...EMPTY_SIGN_IN, mode: "password" as const };
  expect(signInProblem(EMPTY_SIGN_IN)).toBeNull();
  expect(signInProblem(s)).toBe("remotes.signIn.errors.username");
  expect(signInProblem({ ...s, username: "ops" })).toBe("remotes.signIn.errors.password");
  expect(signInProblem({ ...s, username: "ops", password: "pw", otp: "12" })).toBe(
    "remotes.signIn.errors.otp",
  );
  const ok = { ...s, username: " ops ", password: "pw" };
  expect(signInProblem(ok)).toBeNull();
  const body = signInRequest(ok, { url: "https://dr:8006", ca_fingerprint: "sha256:aa" });
  expect(body).toMatchObject({ username: "ops", password: "pw" });
  expect(body).not.toHaveProperty("otp");
  expect(body.expires_at).toBeGreaterThan(Date.now() / 1000 + 89 * DAY);
});
