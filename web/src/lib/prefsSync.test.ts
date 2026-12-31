import { http, HttpResponse } from "msw";

import {
  PREFS_LOADED,
  readPref,
  readUserPref,
  removePref,
  storePref,
  writePref,
  writeUserPref,
} from "@/lib/prefs";
import { applyPrefs, fetchPrefs, flushPrefs, stopPrefs } from "@/lib/prefsSync";
import { apiUrl, server } from "@/test/server";

const ANN = "019a0f3c-0000-7000-8000-00000000000a";
const BOB = "019a0f3c-0000-7000-8000-00000000000b";

/** 서버로 간 변경들 */
let sent: Record<string, string | null>[];

const apply = (id: string, values: Record<string, string>) => applyPrefs(id, { user: id, values });

function answer(status = 200) {
  server.use(
    http.patch(apiUrl("/auth/preferences"), async ({ request }) => {
      const body = (await request.json()) as {
        user: string;
        values: Record<string, string | null>;
      };
      sent.push(body.values);
      return status === 200
        ? HttpResponse.json({ user: body.user, values: {} })
        : HttpResponse.json({ code: "cluster_upgrading", message: "old node" }, { status });
    }),
  );
}

beforeEach(() => {
  stopPrefs();
  window.localStorage.clear();
  sent = [];
  answer();
});
afterEach(() => {
  stopPrefs();
  window.localStorage.clear();
});

it("puts the server's settings in before the app draws and sends only what changes", async () => {
  const loaded = vi.fn();
  window.addEventListener(PREFS_LOADED, loaded);
  apply(ANN, { theme: "dark", "home.layout": "A" });
  window.removeEventListener(PREFS_LOADED, loaded);
  expect(loaded).toHaveBeenCalledTimes(1);
  expect(readPref("theme")).toBe("dark");
  expect(readUserPref(ANN, "home.layout")).toBe("A");

  writePref("theme", "dark");
  await flushPrefs();
  expect(sent).toEqual([]);

  writeUserPref(ANN, "home.layout", "B");
  removePref("theme");
  await flushPrefs();
  expect(sent).toEqual([{ "home.layout": "B", theme: null }]);
  await flushPrefs();
  expect(sent).toHaveLength(1);
});

it("uploads what only this browser had, once, and the server wins where both have a value", async () => {
  storePref("theme", "light");
  storePref(`${ANN}.cols.vms`, "mine");
  storePref(`${BOB}.cols.vms`, "not mine");
  apply(ANN, { theme: "dark" });
  expect(readPref("theme")).toBe("dark");
  await flushPrefs();
  expect(sent).toEqual([{ "cols.vms": "mine" }]);

  // 한 번 맞춘 뒤에 서버에 없는 것은 다른 곳에서 지운 것이다.
  apply(ANN, { theme: "dark" });
  expect(readUserPref(ANN, "cols.vms")).toBeNull();
  await flushPrefs();
  expect(sent).toHaveLength(1);
});

it("does not hand one user's theme to the next", async () => {
  apply(ANN, { theme: "dark" });
  stopPrefs();
  apply(BOB, {});
  expect(readPref("theme")).toBeNull();
  await flushPrefs();
  expect(sent).toEqual([]);
});

it("keeps a language picked on the sign-in screen over the stored one", async () => {
  apply(ANN, { language: "ko" });
  stopPrefs();
  writePref("language", "en");
  apply(ANN, { language: "ko" });
  expect(readPref("language")).toBe("en");
  await flushPrefs();
  expect(sent).toEqual([{ language: "en" }]);
});

it("keeps unsent changes for the next sign-in when the server refuses them", async () => {
  answer(409);
  apply(ANN, { theme: "light" });
  writePref("theme", "dark");
  await flushPrefs();
  expect(sent).toHaveLength(1);
  stopPrefs();

  answer();
  apply(ANN, { theme: "light" });
  expect(readPref("theme")).toBe("dark");
  await flushPrefs();
  expect(sent[1]).toEqual({ theme: "dark" });
});

it("runs on this browser's copy when the server does not answer", async () => {
  server.use(http.get(apiUrl("/auth/preferences"), () => new HttpResponse(null, { status: 503 })));
  storePref("theme", "dark");
  const values = await fetchPrefs();
  expect(values).toBeNull();
  applyPrefs(ANN, values);
  expect(readPref("theme")).toBe("dark");
  await flushPrefs();
  expect(sent).toEqual([]);
});

it("keeps a value that is too long for the server in this browser only", async () => {
  apply(ANN, {});
  writeUserPref(ANN, "views.vms", "x".repeat(16 * 1024 + 1));
  await flushPrefs();
  expect(sent).toEqual([]);
  apply(ANN, {});
  expect(readUserPref(ANN, "views.vms")).toHaveLength(16 * 1024 + 1);
});

it("does not let a value that is too long stop the others or fall back to the server's older one", async () => {
  apply(ANN, { "views.vms": "short", theme: "dark" });
  writeUserPref(ANN, "views.vms", "x".repeat(16 * 1024 + 1));
  writePref("theme", "light");
  await flushPrefs();
  expect(sent).toEqual([{ theme: "light" }]);
  apply(ANN, { "views.vms": "short", theme: "light" });
  expect(readUserPref(ANN, "views.vms")).toHaveLength(16 * 1024 + 1);
});

it("sends one by one when all of them together are too large", async () => {
  server.use(
    http.patch(apiUrl("/auth/preferences"), async ({ request }) => {
      const { values } = (await request.json()) as { values: Record<string, string | null> };
      sent.push(values);
      return "big" in values
        ? HttpResponse.json({ code: "preferences_too_large", message: "big" }, { status: 400 })
        : HttpResponse.json({ user: ANN, values: {} });
    }),
  );
  apply(ANN, {});
  writeUserPref(ANN, "big", "x");
  writePref("theme", "dark");
  await flushPrefs();
  expect(sent).toEqual([{ big: "x", theme: "dark" }, { big: "x" }, { theme: "dark" }]);
  sent = [];
  await flushPrefs();
  expect(sent).toEqual([{ big: "x" }]);
});

it("ignores settings of another user and sends none to them", async () => {
  apply(ANN, { theme: "dark" });
  writeUserPref(ANN, "cols.vms", "ann");
  // 다른 탭이 BOB으로 로그인해 쿠키가 바뀐 사이에 읽었다.
  applyPrefs(ANN, { user: BOB, values: { theme: "light" } });
  expect(readPref("theme")).toBe("dark");
  expect(readUserPref(ANN, "cols.vms")).toBe("ann");
  // 다른 탭이 BOB의 사본을 넣은 뒤로 이 탭은 보내지도, 공용 이름을 바꾸지도 않는다.
  storePref("sync", BOB);
  writePref("theme", "light");
  expect(readPref("theme")).toBe("dark");
  await flushPrefs();
  expect(sent).toEqual([]);
});

it("follows a newer change from another browser over an old unsent one", async () => {
  answer(409);
  apply(ANN, { theme: "light", "topology.mode": "a" });
  writePref("theme", "dark");
  writePref("topology.mode", "b");
  await flushPrefs();
  stopPrefs();

  answer();
  sent = [];
  apply(ANN, { theme: "system", "topology.mode": "a" });
  expect(readPref("theme")).toBe("system");
  await flushPrefs();
  expect(sent).toEqual([{ "topology.mode": "b" }]);
});

it("remembers each user's unsent changes and deletions on a shared browser", async () => {
  apply(ANN, { "cols.vms": "1", "cols.nodes": "1" });
  answer(409);
  writeUserPref(ANN, "cols.vms", "2");
  await flushPrefs();
  stopPrefs();
  apply(BOB, {});
  stopPrefs();

  answer();
  sent = [];
  // 그새 다른 브라우저에서 `cols.nodes`를 지웠다.
  apply(ANN, { "cols.vms": "1" });
  expect(readUserPref(ANN, "cols.vms")).toBe("2");
  expect(readUserPref(ANN, "cols.nodes")).toBeNull();
  await flushPrefs();
  expect(sent).toEqual([{ "cols.vms": "2" }]);
});
