import { expect, it } from "vitest";

import en from "@/lb/proxy/i18n/en.json";
import { proxyProblem } from "@/lb/proxy/proxy";

const t = (key: string, values: Record<string, unknown> = {}) => {
  const text = key.split(".").reduce<unknown>((o, k) => (o as Record<string, unknown>)[k], en);
  return String(text).replace(/\{\{(\w+)\}\}/g, (_, k: string) => String(values[k]));
};

it("translates the proxy problems the server writes and keeps the others", () => {
  expect(proxyProblem(t, "lb-web-1 was not ready in 180 seconds: it did not answer")).toBe(
    "lb-web-1 was not ready within 180 seconds: no answer",
  );
  expect(proxyProblem(t, "lb-web-1 was not ready in 180 seconds: worker died: 1")).toBe(
    "lb-web-1 was not ready within 180 seconds: worker died: 1",
  );
  expect(proxyProblem(t, "cannot create a proxy: no node fits")).toBe(
    "the proxy could not be created: no node fits",
  );
  expect(
    proxyProblem(
      t,
      "too many old proxies are waiting to be deleted; bring their nodes back or remove the nodes",
    ),
  ).toMatch(/^too many old proxies are waiting to be deleted\. /);
  expect(proxyProblem(t, "disk full")).toBe("disk full");
});
