import { renderHook } from "@testing-library/react";
import { http, HttpResponse } from "msw";

import { api, call, useApi, useApiScope, wsUrl } from "@/api/client";
import { ApiScopeProvider } from "@/api/scope";
import { apiUrl, server } from "@/test/server";

it("gives the global client outside a scope, so requests stay the same", () => {
  const { result } = renderHook(() => ({ client: useApi(), remote: useApiScope() }));
  expect(result.current.client).toBe(api);
  expect(result.current.remote).toBeNull();
  expect(wsUrl("/watch?kinds=vm&since=1")).toBe(
    `ws://${window.location.host}/api/v1/watch?kinds=vm&since=1`,
  );
});

it("sends requests in a remote scope through the relay", async () => {
  const seen: string[] = [];
  server.use(
    http.get(apiUrl("/remotes/dr%20site/api/vms"), ({ request }) => {
      seen.push(new URL(request.url).pathname);
      return HttpResponse.json({ revision: 3, items: [] });
    }),
  );
  const { result } = renderHook(() => ({ client: useApi(), remote: useApiScope() }), {
    wrapper: ({ children }) => <ApiScopeProvider remote="dr site">{children}</ApiScopeProvider>,
  });
  expect(result.current.client).not.toBe(api);
  expect(result.current.remote).toBe("dr site");
  expect(await call(result.current.client.GET("/vms"))).toEqual({ revision: 3, items: [] });
  expect(seen).toEqual(["/api/v1/remotes/dr%20site/api/vms"]);
  expect(wsUrl("/watch?kinds=vm&since=3", "dr site")).toBe(
    `ws://${window.location.host}/api/v1/remotes/dr%20site/api/watch?kinds=vm&since=3`,
  );
});
