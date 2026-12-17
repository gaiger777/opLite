import { defaultExpiry, expiryBody, expiryChoices, expiryProblem } from "@/accounts/expiry";

const NOW = Date.UTC(2026, 11, 17, 12, 0, 0);
const policy = (max_days: number, allow_no_expiry = false) => ({
  max_days,
  allow_no_expiry,
  rotation_max_days: 365,
});

it("offers what the cluster policy allows and defaults to 90 days (plan 122)", () => {
  expect(expiryChoices()).toEqual(["30", "90", "365", "date"]);
  expect(expiryChoices(policy(365, true))).toEqual(["none", "30", "90", "365", "date"]);
  expect(expiryChoices(policy(60))).toEqual(["30", "date"]);
  expect(defaultExpiry().choice).toBe("90");
  expect(defaultExpiry(policy(60)).choice).toBe("30");
  expect(defaultExpiry(policy(7)).choice).toBe("date");
});

it("builds the request body", () => {
  expect(expiryBody({ choice: "none", date: "" }, NOW)).toEqual({ no_expiry: true });
  expect(expiryBody({ choice: "90", date: "" }, NOW)).toEqual({
    expires_at: NOW / 1000 + 90 * 86_400,
  });
  const end = expiryBody({ choice: "date", date: "2027-01-31" }, NOW).expires_at!;
  expect(new Date(end * 1000).getDate()).toBe(31);
  expect(new Date(end * 1000).getHours()).toBe(23);
});

it("checks a picked date", () => {
  const at = (date: string) => expiryProblem({ choice: "date", date }, policy(365), NOW);
  expect(at("")).toBe("tokens.expiry.dateMissing");
  expect(at("2026-12-01")).toBe("tokens.expiry.past");
  expect(at("2028-06-01")).toBe("tokens.expiry.tooLong");
  expect(at("2027-06-01")).toBeNull();
  expect(expiryProblem({ choice: "90", date: "" })).toBeNull();
});
