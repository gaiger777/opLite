// 계획 127: 로그인 경고문과 동의, 비밀번호를 먼저 바꿔야 하는 세션, 유휴 세션 끊기(1분 전 묻기·자동 로그아웃),
// 자동 새로 고침의 `Orbivisor-Idle` 머리글, 비밀번호 규칙 검사.
import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { createMemoryRouter, RouterProvider } from "react-router";

import { passwordClasses, passwordErrors } from "@/accounts/password";
import { api, call } from "@/api/client";
import { createQueryClient } from "@/api/queryClient";
import { markActive } from "@/auth/activity";
import { AuthProvider } from "@/auth/AuthProvider";
import { RequireAuth } from "@/auth/RequireAuth";
import { LoginPage } from "@/pages/LoginPage";
import { apiUrl, server } from "@/test/server";

const ALICE = { user: "00000000-0000-0000-0000-0000000000a1", name: "alice", role: "operator" };

function app(url = "/login") {
  const router = createMemoryRouter(
    [
      { path: "/login", element: <LoginPage /> },
      { element: <RequireAuth />, children: [{ path: "/", element: <p>home</p> }] },
    ],
    { initialEntries: [url] },
  );
  render(
    <QueryClientProvider client={createQueryClient()}>
      <AuthProvider>
        <RouterProvider router={router} />
      </AuthProvider>
    </QueryClientProvider>,
  );
  return router;
}

/** 서버: 로그인하면 `me`로 whoami에 답한다. 로그인 본문을 모은다. */
function serverWith(me: object) {
  let signedIn = false;
  const logins: unknown[] = [];
  let logouts = 0;
  server.use(
    http.get(apiUrl("/version"), () => HttpResponse.json({ version: "1" })),
    http.get(apiUrl("/auth/realms"), () => HttpResponse.json([])),
    http.get(apiUrl("/auth/whoami"), () =>
      signedIn
        ? HttpResponse.json({ ...ALICE, ...me })
        : HttpResponse.json({ code: "unauthorized", message: "login" }, { status: 401 }),
    ),
    http.post(apiUrl("/auth/login"), async ({ request }) => {
      logins.push(await request.json());
      signedIn = true;
      return HttpResponse.json({ id: ALICE.user, name: "alice", role: "operator", revision: 1 });
    }),
    http.post(apiUrl("/auth/logout"), () => {
      signedIn = false;
      logouts += 1;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  return {
    logins,
    logouts: () => logouts,
    signIn: () => (signedIn = true),
  };
}

it("shows the login notice and asks for agreement before signing in", async () => {
  const { logins } = serverWith({});
  server.use(
    http.get(apiUrl("/auth/login-notice"), () =>
      HttpResponse.json({ text: "Authorized use only.\nActivity is logged.", require_ack: true }),
    ),
  );
  const user = userEvent.setup();
  app();
  expect(await screen.findByText(/Authorized use only\./)).toBeInTheDocument();
  await user.type(screen.getByLabelText("Username"), "alice");
  await user.type(screen.getByLabelText("Password"), "pw");
  const submit = screen.getByRole("button", { name: "Sign in" });
  expect(submit).toBeDisabled();
  await user.click(screen.getByLabelText("I have read and agree to the notice above"));
  await user.click(submit);
  expect(await screen.findByText("home")).toBeInTheDocument();
  expect(logins).toEqual([{ username: "alice", password: "pw", acknowledge_notice: true }]);
});

it("does not send the agreement when no notice asks for it", async () => {
  const { logins } = serverWith({});
  const user = userEvent.setup();
  app();
  await user.type(await screen.findByLabelText("Username"), "alice");
  await user.type(screen.getByLabelText("Password"), "pw");
  await user.click(screen.getByRole("button", { name: "Sign in" }));
  expect(await screen.findByText("home")).toBeInTheDocument();
  expect(logins).toEqual([{ username: "alice", password: "pw" }]);
});

it("shows only the password change while one is required", async () => {
  const { signIn } = serverWith({ password_change_required: true });
  signIn();
  app("/");
  expect(await screen.findByRole("dialog", { name: "Change your password" })).toBeInTheDocument();
  expect(screen.queryByText("home")).not.toBeInTheDocument();
});

it("warns a minute before the idle timeout and signs out after it", async () => {
  const { signIn, logouts } = serverWith({ session_idle_minutes: 2 });
  signIn();
  const user = userEvent.setup();
  app("/");
  expect(await screen.findByText("home")).toBeInTheDocument();
  expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  // 70초 동안 입력이 없었다: 남은 50초 — 묻는다
  markActive(Date.now() - 70_000);
  const dialog = await screen.findByRole("alertdialog", {}, { timeout: 3000 });
  expect(dialog).toHaveTextContent("You will be signed out soon");
  await user.click(screen.getByRole("button", { name: "Stay signed in" }));
  await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  // 한도가 지났다: 로그아웃하고 로그인 화면이 까닭을 알린다
  markActive(Date.now() - 121_000);
  expect(
    await screen.findByText(
      "You were signed out after a period of inactivity. Sign in again.",
      {},
      { timeout: 3000 },
    ),
  ).toBeInTheDocument();
  expect(logouts()).toBe(1);
});

it("marks automatic refreshes after a minute without input", async () => {
  const seen: (string | null)[] = [];
  server.use(
    http.get(apiUrl("/version"), ({ request }) => {
      seen.push(request.headers.get("orbivisor-idle"));
      return HttpResponse.json({ version: "1" });
    }),
  );
  markActive();
  await call(api.GET("/version"));
  markActive(Date.now() - 61_000);
  await call(api.GET("/version"));
  expect(seen).toEqual([null, "1"]);
});

it("checks new passwords against the policy", () => {
  const policy = {
    min_length: 10,
    min_classes: 2,
    history: 5,
    max_age_days: 90,
    lockout_threshold: 5,
    lockout_minutes: 30,
  };
  expect(passwordClasses("abcDEF12!")).toBe(4);
  expect(passwordClasses("한글만")).toBe(1);
  expect(passwordErrors("short-1", "short-1", policy)).toEqual({
    password: "accounts.errors.weak",
  });
  expect(passwordErrors("onlyletterslong", "onlyletterslong", policy)).toEqual({
    password: "accounts.errors.weak",
  });
  expect(passwordErrors("letters-and-1", "letters-and-2", policy)).toEqual({
    confirm: "accounts.errors.mismatch",
  });
  expect(passwordErrors("letters-and-1", "letters-and-1", policy)).toEqual({});
});
