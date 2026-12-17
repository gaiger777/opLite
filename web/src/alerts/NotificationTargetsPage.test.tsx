import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import type { NotificationTargetView } from "@/alerts/alerts";
import { NotificationTargetsPage } from "@/alerts/NotificationTargetsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

const MAIL: NotificationTargetView = {
  id: "t1",
  name: "ops-mail",
  revision: 4,
  enabled: true,
  target: {
    kind: "smtp",
    host: "mail.example.com",
    port: 587,
    tls: "starttls",
    user: "alerts",
    has_password: true,
    from: "orbivisor@example.com",
    to: ["ops@example.com"],
  },
};

const SLACK: NotificationTargetView = {
  id: "t2",
  name: "chat",
  revision: 2,
  enabled: false,
  target: {
    kind: "webhook",
    url: "https://hooks.slack.com/…",
    format: "slack",
    header_names: ["X-Team"],
    has_token: false,
  },
};

const at = { path: "/settings/notifications" };

function list(items: NotificationTargetView[] = [MAIL, SLACK]) {
  return http.get(apiUrl("/notification-targets"), () => HttpResponse.json({ revision: 1, items }));
}

it("lists targets without their secrets", async () => {
  server.use(list());
  renderPage(<NotificationTargetsPage />, at);
  // 설정 틀: 카드 안 줄(이름 · 종류와 보내는 곳 · 상태 — 계획 85-7)
  const card = await screen.findByRole("region", { name: "Notification targets" });
  const row = (name: string) =>
    within(card).getByText(name, { selector: "[data-setting-name]" }).closest("[data-setting]");
  const mail = await waitFor(() => row("ops-mail")!);
  expect(mail).toHaveTextContent("ops-mailEmail (SMTP) · mail.example.com:587 → ops@example.comOn");
  expect(row("chat")).toHaveTextContent("chatSlack · https://hooks.slack.com/…Off");
});

it("sends a test notification and says how it went", async () => {
  let fail = false;
  server.use(
    list(),
    http.post(apiUrl("/notification-targets/:key/test"), ({ params }) => {
      expect(params.key).toBe("t1");
      return HttpResponse.json(
        fail ? { ok: false, error: "mail.example.com:587: connection refused" } : { ok: true },
      );
    }),
  );
  const user = userEvent.setup();
  renderPage(<NotificationTargetsPage />, at);
  const test = () => screen.findByRole("button", { name: "Test ops-mail" });
  await user.click(await test());
  expect(await screen.findByText("Test notification sent to ops-mail.")).toBeInTheDocument();
  fail = true;
  await waitFor(async () => expect(await test()).not.toHaveAttribute("aria-disabled"));
  await user.click(await test());
  expect(
    await screen.findByText(
      "Test notification to ops-mail failed: mail.example.com:587: connection refused",
    ),
  ).toBeInTheDocument();
});

// 만들기 개편 CX-7: 만들기·고치기는 작성기 서랍(패널을 눌러 고르기 창에서 고침). 요청 본문은 옛 서랍과 바이트까지 같다.
it("keeps saved secrets when editing", async () => {
  const sent: { ifMatch: string | null; body: unknown }[] = [];
  server.use(
    list(),
    http.put(apiUrl("/notification-targets/:key"), async ({ request }) => {
      sent.push({ ifMatch: request.headers.get("If-Match"), body: await request.json() });
      return HttpResponse.json(SLACK);
    }),
  );
  const user = userEvent.setup();
  renderPage(<NotificationTargetsPage />, at);
  await user.click((await rowMenuItem("chat", "Edit"))!);
  const sheet = await screen.findByRole("dialog", { name: "Edit notification target chat" });
  // 고칠 때는 종류를 고르지 않는다
  expect(within(sheet).queryByRole("button", { name: /^Kind:/ })).toBeNull();
  // 줄인 URL과 저장된 헤더 이름으로 시작한다. 값은 비어 있고 저장된 값을 지킨다.
  let pop = await openPanel(user, "Send to");
  expect(within(pop).getByLabelText("URL")).toHaveValue("https://hooks.slack.com/…");
  await user.keyboard("{Escape}");
  pop = await openPanel(user, "Extra headers");
  expect(within(pop).getByLabelText("Header 1 name")).toHaveValue("X-Team");
  expect(within(pop).getByLabelText("Header 1 value")).toHaveValue("");
  await user.keyboard("{Escape}");
  pop = await openPanel(user, "Name");
  await user.click(within(pop).getByRole("checkbox", { name: "Send notifications" }));
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  await user.click(within(sheet).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Notification target chat saved.")).toBeInTheDocument();
  expect(sent).toEqual([
    {
      ifMatch: "2",
      body: {
        enabled: true,
        target: {
          kind: "webhook",
          url: "https://hooks.slack.com/…",
          format: "slack",
          headers: { "X-Team": "" },
        },
      },
    },
  ]);
}, 30_000);

it("asks for the password again when the mail server changes", async () => {
  const sent: unknown[] = [];
  server.use(
    list(),
    http.put(apiUrl("/notification-targets/:key"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(MAIL);
    }),
  );
  const user = userEvent.setup();
  renderPage(<NotificationTargetsPage />, at);
  await user.click((await rowMenuItem("ops-mail", "Edit"))!);
  const sheet = await screen.findByRole("dialog", { name: "Edit notification target ops-mail" });
  expect(
    within(sheet).getByRole("button", { name: /^Sign-in: alerts · with password/ }),
  ).toBeVisible();
  let pop = await openPanel(user, "Mail server");
  await fillIn(user, "SMTP server", "smtp.other.example", pop);
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  await user.click(within(sheet).getByRole("button", { name: "Save" }));
  // 저장을 누르면 첫 문제의 패널(로그인)이 열리고 비밀번호 칸에 초점
  pop = await screen.findByRole("dialog", { name: "Sign-in" });
  expect(
    within(pop).getByText(
      "The server, port, user or TLS changed. Enter the password again or remove it.",
    ),
  ).toBeInTheDocument();
  expect(within(pop).getByLabelText("Password")).toHaveAccessibleDescription(
    /A value is saved\. Leave empty to keep it\./,
  );
  expect(sent).toEqual([]);
  await user.type(within(pop).getByLabelText("Password"), "n3w");
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  await user.click(within(sheet).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Notification target ops-mail saved.")).toBeInTheDocument();
  expect(sent).toEqual([
    {
      enabled: true,
      target: {
        kind: "smtp",
        host: "smtp.other.example",
        port: 587,
        tls: "starttls",
        user: "alerts",
        password: "n3w",
        from: "orbivisor@example.com",
        to: ["ops@example.com"],
      },
    },
  ]);
}, 30_000);

it("creates an ntfy target with a token", async () => {
  const sent: unknown[] = [];
  server.use(
    list([]),
    http.post(apiUrl("/notification-targets"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(SLACK, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<NotificationTargetsPage />, at);
  // 빈 목록은 빈 상태(설명·만들기)로 보인다. "자세히"는 화면 머리의 도움말과 겹쳐 두지 않는다.
  const empty = (await screen.findByText(/No notification targets/)).closest<HTMLElement>(
    "[data-slot=empty-state]",
  )!;
  expect(empty).toHaveTextContent("Create one place to receive them.");
  expect(within(empty).queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 만들기 단추는 비었어도 화면 머리에 하나만 있다(빈 상태 판에는 없다)
  expect(
    within(empty).queryByRole("button", { name: "Create notification target" }),
  ).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Create notification target" }));
  const sheet = await screen.findByRole("dialog", { name: "Create notification target" });
  // 똑똑한 기본값: 웹훅, 겹치지 않는 이름(자동)
  expect(within(sheet).getByRole("button", { name: /^Kind: Webhook/ })).toBeVisible();
  expect(within(sheet).getByRole("button", { name: /^Name: webhook/ })).toBeVisible();
  let pop = await openPanel(user, "Name");
  await fillIn(user, "Name", "phone", pop);
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  pop = await openPanel(user, "Send to");
  await user.type(within(pop).getByLabelText("URL"), "https://ntfy.sh/orbivisor");
  await user.selectOptions(within(pop).getByLabelText("Format"), "ntfy");
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  // 토큰을 쓰는 형식이면 토큰 패널이 생긴다
  pop = await openPanel(user, "Token");
  await user.type(within(pop).getByLabelText("Token"), "tk_1");
  await user.click(within(pop).getByRole("button", { name: "Apply" }));
  // 요청 보기는 토큰을 가린다
  await user.click(within(sheet).getByRole("button", { name: "View the request" }));
  const code = await screen.findByRole("dialog", { name: "View the request" });
  expect(code).toHaveTextContent('"token": "••••••"');
  expect(code).not.toHaveTextContent("tk_1");
  await user.keyboard("{Escape}");
  await expectNoAxeViolations(sheet);
  await create(user);
  expect(await screen.findByText("Notification target phone created.")).toBeInTheDocument();
  expect(sent).toEqual([
    {
      name: "phone",
      enabled: true,
      target: { kind: "webhook", url: "https://ntfy.sh/orbivisor", format: "ntfy", token: "tk_1" },
    },
  ]);
}, 30_000);

it("creates a mail target from the kind card and goes to the first empty panel", async () => {
  const sent: unknown[] = [];
  server.use(
    list(),
    http.post(apiUrl("/notification-targets"), async ({ request }) => {
      sent.push(await request.json());
      return HttpResponse.json(MAIL, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<NotificationTargetsPage />, at);
  await user.click(await screen.findByRole("button", { name: "Create notification target" }));
  const sheet = await screen.findByRole("dialog", { name: "Create notification target" });
  const pop = await openPanel(user, "Kind");
  await choose(user, pop, "Email (SMTP)");
  // 이름도 종류를 따라(사람이 고치기 전)
  expect(within(sheet).getByRole("button", { name: /^Name: mail/ })).toBeVisible();
  await create(user);
  // 빈 필수 패널(메일 서버)이 열리고 호스트 칸에 초점
  const server1 = await screen.findByRole("dialog", { name: "Mail server" });
  await waitFor(() => expect(within(server1).getByLabelText("SMTP server")).toHaveFocus());
  await user.type(within(server1).getByLabelText("SMTP server"), "mail.example.com");
  await user.click(within(server1).getByRole("button", { name: "Apply" }));
  const addresses = await openPanel(user, "From and to");
  await user.type(within(addresses).getByLabelText("From"), "orbivisor@example.com");
  await user.type(within(addresses).getByLabelText("To"), "a@example.com, b@example.com");
  await user.click(within(addresses).getByRole("button", { name: "Apply" }));
  await create(user);
  expect(await screen.findByText("Notification target mail created.")).toBeInTheDocument();
  expect(sent).toEqual([
    {
      name: "mail",
      enabled: true,
      target: {
        kind: "smtp",
        host: "mail.example.com",
        port: 587,
        tls: "starttls",
        from: "orbivisor@example.com",
        to: ["a@example.com", "b@example.com"],
      },
    },
  ]);
}, 30_000);

it("creates a similar target with a new name and the secrets left empty", async () => {
  server.use(list());
  const user = userEvent.setup();
  renderPage(<NotificationTargetsPage />, at);
  await user.click((await rowMenuItem("chat", "Create similar…"))!);
  const sheet = await screen.findByRole("dialog", { name: "Create notification target" });
  expect(within(sheet).getByRole("button", { name: /^Name: chat-2/ })).toBeVisible();
  // 서버가 줄여 돌려준 URL과 헤더 값은 다시 입력
  expect(within(sheet).getByRole("button", { name: /^Send to: Choose/ })).toBeVisible();
  const pop = await openPanel(user, "Extra headers");
  expect(within(pop).getByLabelText("Header 1 name")).toHaveValue("X-Team");
  expect(within(pop).getByLabelText("Header 1 name")).not.toHaveAttribute("readonly");
  expect(within(pop).getByLabelText("Header 1 value")).toHaveValue("");
}, 30_000);

it("shows why a target in use cannot be deleted", async () => {
  server.use(
    list(),
    http.delete(apiUrl("/notification-targets/:key"), () =>
      HttpResponse.json({ code: "in_use", message: "rules use it: cpu-hot" }, { status: 409 }),
    ),
  );
  const user = userEvent.setup();
  renderPage(<NotificationTargetsPage />, at);
  await user.click((await rowMenuItem("ops-mail", "Delete"))!);
  const confirm = await screen.findByRole("alertdialog");
  await user.click(within(confirm).getByRole("button", { name: "Delete" }));
  expect(
    await within(confirm).findByText("It is still in use: rules use it: cpu-hot"),
  ).toBeInTheDocument();
});

it("is for administrators only", async () => {
  renderPage(<NotificationTargetsPage />, {
    ...at,
    as: { user: "00000000-0000-0000-0000-000000000003", name: "op", role: "operator" },
  });
  expect(
    await screen.findByText("Only administrators can manage notification targets."),
  ).toBeInTheDocument();
});
