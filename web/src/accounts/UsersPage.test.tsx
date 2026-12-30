import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { passwordErrors } from "@/accounts/password";
import { UsersPage } from "@/accounts/UsersPage";
import { expectNoAxeViolations } from "@/test/axe";
import { folder, folderId } from "@/test/fixtures";
import { ADMIN, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const ME = { id: ADMIN.user, name: "admin", role: "admin", revision: 1 };
const KIM = {
  id: "00000000-0000-0000-0000-0000000000k1",
  name: "kim",
  role: "viewer",
  revision: 2,
};

function users(list: unknown[]) {
  let items = list;
  server.use(http.get(apiUrl("/users"), () => HttpResponse.json({ revision: 1, items })));
  return (next: unknown[]) => {
    items = next;
  };
}

it("checks new passwords like the server", () => {
  expect(passwordErrors("short", "short")).toEqual({ password: "accounts.errors.password" });
  expect(passwordErrors("long enough", "long enougH")).toEqual({
    confirm: "accounts.errors.mismatch",
  });
  // 서버는 바이트가 아니라 글자를 센다.
  expect(passwordErrors("비밀번호여덟글자", "비밀번호여덟글자")).toEqual({});
  // UTF-16 길이(8)나 바이트(12)가 아니라 글자(4)로 거부한다.
  expect(passwordErrors("😀😀😀😀", "😀😀😀😀")).toEqual({ password: "accounts.errors.password" });
  expect(passwordErrors("비밀번호", "비밀번호")).toEqual({ password: "accounts.errors.password" });
  expect(passwordErrors("😀".repeat(8), "😀".repeat(8))).toEqual({});
});

it("lists users and keeps admins from changing themselves", async () => {
  users([ME, KIM]);
  renderPage(<UsersPage />);
  const table = await screen.findByRole("table", { name: "Users" });
  const me = (await within(table).findByText("admin")).closest("tr")!;
  expect(me).toHaveTextContent("(you)");
  await userEvent.click(within(me).getByRole("button", { name: "Actions for admin" }));
  const remove = await screen.findByRole("menuitem", { name: "Delete" });
  expect(remove).toHaveAttribute("aria-disabled", "true");
  expect(remove).toHaveAccessibleDescription("Only another administrator can delete your account.");
  expect(screen.getByRole("menuitem", { name: "Reset password" })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  expect(screen.getByRole("menuitem", { name: "Change role" })).toHaveAttribute(
    "aria-disabled",
    "true",
  );
  expect(within(table).getByText("kim").closest("tr")).toHaveTextContent("Viewer");
  // 막은 까닭은 표 아래에 적는다.
  expect(
    screen.getByText(
      "Change your own password from the account menu. Only another administrator can change your role or delete your account.",
    ),
  ).toBeInTheDocument();
});

it("marks the users their identity provider turned off", async () => {
  users([
    ME,
    KIM,
    { ...KIM, id: "00000000-0000-0000-0000-0000000000k2", name: "lee@okta", disabled: true },
  ]);
  renderPage(<UsersPage />);
  const table = await screen.findByRole("table", { name: "Users" });
  expect((await within(table).findByText("lee@okta")).closest("tr")).toHaveTextContent(
    "Turned off (IdP)",
  );
  expect(within(table).getByText("kim").closest("tr")).not.toHaveTextContent("Turned off");
});

it("creates a user from the quick card and reads the list again", async () => {
  const change = users([ME]);
  let body: unknown;
  server.use(
    http.post(apiUrl("/users"), async ({ request }) => {
      body = await request.json();
      change([ME, KIM]);
      return HttpResponse.json(KIM, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<UsersPage />);
  await user.click(await screen.findByRole("button", { name: "Create a user" }));
  // 목록 위에 빠른 카드가 펼쳐지고 이름 칸에 초점
  const card = await screen.findByRole("form", { name: "New user" });
  await waitFor(() => expect(within(card).getByLabelText("Name")).toHaveFocus());
  // 클러스터 역할은 "자동" 칩(기본 공간 권한만 — 계획 102) — 누르면 고르는 칸
  const role = within(card).getByRole("button", {
    name: /^Cluster role: Workspace access only \(auto/,
  });
  await user.click(role);
  await user.selectOptions(within(card).getByLabelText("Cluster role"), "operator");
  expect(within(card).getByRole("button", { name: "Cluster role: Operator" })).toBeInTheDocument();
  await user.type(within(card).getByLabelText("Name"), "kim");
  await user.type(within(card).getByLabelText("New password"), "secret-123");
  await user.type(within(card).getByLabelText("Confirm the new password"), "secret-12");
  await user.click(within(card).getByRole("button", { name: /^Create/ }));
  expect(within(card).getByRole("alert")).toHaveTextContent("The passwords do not match.");

  await user.type(within(card).getByLabelText("Confirm the new password"), "3{Enter}");
  // 토스트와 카드의 알림 줄
  expect(await screen.findAllByText("Created user kim.")).toHaveLength(2);
  expect(body).toEqual({
    name: "kim",
    role: "operator",
    password: "secret-123",
    must_change_password: true,
  });
  expect(await screen.findByRole("cell", { name: "kim" })).toBeInTheDocument();
  // 하나 더: 카드는 비워져 다음을 기다린다(비밀번호도 비움)
  expect(within(card).getByLabelText("Name")).toHaveValue("");
  expect(within(card).getByLabelText("New password")).toHaveValue("");
  await expectNoAxeViolations(container);
  // Esc는 접기 — 초점은 만들기 단추로
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("form", { name: "New user" })).toBeNull();
  await waitFor(() =>
    expect(screen.getAllByRole("button", { name: "Create a user" })[0]).toHaveFocus(),
  );
});

it("generates a password, shows it and keeps the request the same", async () => {
  users([ME]);
  let body: { password?: string } = {};
  server.use(
    http.post(apiUrl("/users"), async ({ request }) => {
      body = (await request.json()) as typeof body;
      return HttpResponse.json(KIM, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const { router } = renderPage(<UsersPage />, {
    path: "/settings/users",
    url: "/settings/users?create=1",
  });
  const card = await screen.findByRole("form", { name: "New user" });
  const password = within(card).getByLabelText("New password");
  expect(password).toHaveAttribute("type", "password");
  await user.click(within(card).getByRole("button", { name: "Generate a password" }));
  // 만든 비밀번호는 보이고 확인 칸도 같다
  expect(password).toHaveAttribute("type", "text");
  const value = (password as HTMLInputElement).value;
  expect(value).toMatch(/^[a-zA-Z2-9]{16}$/);
  expect(within(card).getByLabelText("Confirm the new password")).toHaveValue(value);
  await user.click(within(card).getByRole("button", { name: "Hide the password" }));
  expect(password).toHaveAttribute("type", "password");
  await user.type(within(card).getByLabelText("Name"), "kim{Enter}");
  await waitFor(() => expect(body.password).toBe(value));
  expect(body).toEqual({ name: "kim", role: "none", password: value, must_change_password: true });
  // 이어 가기: 그 사용자를 구성원으로 담은 새 그룹 카드로(초안에 비밀번호는 없다)
  // (토스트는 앞 시험의 것이 남아 있을 수 있다 — 새것이 맨 앞)
  // (sonner가 누름을 잡는 포인터 캡처는 jsdom에 없다 — 바로 누름)
  fireEvent.click((await screen.findAllByRole("button", { name: "Add to a group" }))[0]!);
  await waitFor(() => expect(router.state.location.pathname).toBe("/settings/groups"));
  const draft = new URLSearchParams(router.state.location.search).get("draft")!;
  expect(router.state.location.search).toMatch(/^\?create=1&draft=/);
  expect(JSON.parse(sessionStorage.getItem(`composer:draft:${draft}`)!).values).toEqual({
    members: [KIM.id],
  });
});

// 계획 102-4: 만들면서 공간에 넣기(공간 + 역할 셋)
it("adds a new user to a workspace with a role", async () => {
  users([ME]);
  let grant: unknown = null;
  server.use(
    http.get(apiUrl("/folders"), () =>
      HttpResponse.json({ revision: 1, items: [folder("team-a", "workspace"), folder("infra")] }),
    ),
    http.post(apiUrl("/users"), () => HttpResponse.json(KIM, { status: 201 })),
    http.post(apiUrl("/grants"), async ({ request }) => {
      grant = await request.json();
      return HttpResponse.json({}, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<UsersPage />, { path: "/settings/users", url: "/settings/users?create=1" });
  const card = await screen.findByRole("form", { name: "New user" });
  await user.click(
    await within(card).findByRole("button", { name: /^Add to a workspace: Not now \(auto/ }),
  );
  // 공간만 고를 수 있다(종류 폴더 infra는 없다)
  const space = within(card).getByLabelText("Add to a workspace");
  expect(
    within(space)
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["Not now", "/team-a"]);
  await user.selectOptions(space, folderId("team-a"));
  await user.selectOptions(within(card).getByLabelText("Workspace role"), "viewer");
  expect(
    within(card).getByRole("button", { name: "Add to a workspace: /team-a · Viewer" }),
  ).toBeInTheDocument();
  await user.type(within(card).getByLabelText("Name"), "kim");
  await user.type(within(card).getByLabelText("New password"), "secret-123");
  await user.type(within(card).getByLabelText("Confirm the new password"), "secret-123{Enter}");
  expect(
    await screen.findAllByText("Created user kim and added them to /team-a."),
  ).not.toHaveLength(0);
  expect(grant).toEqual({
    principal: { type: "user", id: KIM.id },
    role: { type: "builtin", role: "viewer" },
    target: { type: "folder", id: folderId("team-a") },
    propagate: true,
  });
});

it("tells other roles that only admins manage users", async () => {
  let reads = 0;
  server.use(
    http.get(apiUrl("/users"), () => {
      reads += 1;
      return HttpResponse.json({ revision: 1, items: [ME, KIM] });
    }),
  );
  renderPage(<UsersPage />, { as: { ...ADMIN, role: "operator" } });
  expect(await screen.findByText("Only administrators can manage users.")).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Create a user" })).not.toBeInTheDocument();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
  expect(reads).toBe(0);
});

it("changes a role and reads the list again", async () => {
  const change = users([ME, KIM]);
  let body: unknown;
  server.use(
    http.put(apiUrl(`/users/${KIM.id}`), async ({ request }) => {
      body = await request.json();
      change([ME, { ...KIM, role: "operator" }]);
      return HttpResponse.json({ ...KIM, role: "operator" });
    }),
  );
  renderPage(<UsersPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for kim" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Change role" }));
  const dialog = await screen.findByRole("dialog", { name: "Change the role of kim" });
  // 같은 역할로는 저장하지 않는다.
  expect(within(dialog).getByRole("button", { name: "Save" })).toBeDisabled();
  await userEvent.selectOptions(within(dialog).getByLabelText("Cluster role"), "operator");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("kim is now Operator.")).toBeInTheDocument();
  expect(body).toEqual({ role: "operator" });
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
  const table = screen.getByRole("table", { name: "Users" });
  await waitFor(() =>
    expect(within(table).getByText("kim").closest("tr")).toHaveTextContent("Operator"),
  );
});

it("shows why the server refused a role change", async () => {
  users([ME, KIM]);
  server.use(
    http.put(apiUrl(`/users/${KIM.id}`), () =>
      HttpResponse.json({ code: "not_found", message: "user not found" }, { status: 404 }),
    ),
  );
  renderPage(<UsersPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for kim" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Change role" }));
  const dialog = await screen.findByRole("dialog", { name: "Change the role of kim" });
  await userEvent.selectOptions(within(dialog).getByLabelText("Cluster role"), "admin");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent("It no longer exists.");
});

it("returns focus to the row menu after cancelling a dialog", async () => {
  users([ME, KIM, { ...KIM, id: "00000000-0000-0000-0000-0000000000l1", name: "lee" }]);
  renderPage(<UsersPage />);
  const trigger = await screen.findByRole("button", { name: "Actions for kim" });
  await userEvent.click(trigger);
  await userEvent.click(await screen.findByRole("menuitem", { name: "Change role" }));
  const dialog = await screen.findByRole("dialog", { name: "Change the role of kim" });
  await userEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(trigger).toHaveFocus());

  await userEvent.click(trigger);
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
  await userEvent.click(
    within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Cancel" }),
  );
  await waitFor(() => expect(trigger).toHaveFocus());

  // 다른 행의 메뉴를 키보드로 열면 그 행의 버튼으로 돌아간다.
  const lee = screen.getByRole("button", { name: "Actions for lee" });
  act(() => lee.focus());
  await userEvent.keyboard("{Enter}");
  await userEvent.click(await screen.findByRole("menuitem", { name: "Change role" }));
  const leeDialog = await screen.findByRole("dialog", { name: "Change the role of lee" });
  await userEvent.click(within(leeDialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(lee).toHaveFocus());
});

it("resets another user's password", async () => {
  users([ME, KIM]);
  let body: unknown;
  server.use(
    http.put(apiUrl(`/users/${KIM.id}`), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(KIM);
    }),
  );
  renderPage(<UsersPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for kim" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Reset password" }));
  const dialog = await screen.findByRole("dialog", { name: "Reset the password of kim" });
  await userEvent.type(within(dialog).getByLabelText("New password"), "new-secret");
  await userEvent.type(within(dialog).getByLabelText("Confirm the new password"), "new-secret");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await screen.findByText("Reset the password of kim.")).toBeInTheDocument();
  expect(body).toEqual({ password: "new-secret" });
});

it("deletes a user after confirming", async () => {
  const change = users([ME, KIM]);
  server.use(
    http.delete(apiUrl(`/users/${KIM.id}`), () => {
      change([ME]);
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<UsersPage />);
  await userEvent.click(await screen.findByRole("button", { name: "Actions for kim" }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Delete" }));
  await userEvent.click(
    within(await screen.findByRole("alertdialog")).getByRole("button", { name: "Delete" }),
  );
  expect(await screen.findByText("Deleted user kim.")).toBeInTheDocument();
  await vi.waitFor(() =>
    expect(screen.queryByRole("cell", { name: "kim" })).not.toBeInTheDocument(),
  );
});

it("shows the realm of each user and no password reset for external users", async () => {
  const ALICE = {
    id: "00000000-0000-0000-0000-0000000000a1",
    name: "alice@corp",
    realm: "corp",
    role: "operator",
    revision: 3,
  };
  users([ME, KIM, ALICE]);
  renderPage(<UsersPage />);
  const table = await screen.findByRole("table", { name: "Users" });
  expect(within(table).getByRole("columnheader", { name: "Realm" })).toBeInTheDocument();
  // 로컬 사용자는 `local`이다.
  const kim = (await within(table).findByText("kim")).closest("tr")!;
  expect(within(kim).getByRole("cell", { name: "local" })).toBeInTheDocument();
  const alice = within(table).getByText("alice@corp").closest("tr")!;
  expect(within(alice).getByRole("cell", { name: "corp" })).toBeInTheDocument();

  // 외부 사용자의 비밀번호는 디렉터리가 맡는다. 역할 바꾸기와 지우기는 그대로다.
  await userEvent.click(within(alice).getByRole("button", { name: "Actions for alice@corp" }));
  expect(await screen.findByRole("menuitem", { name: "Change role" })).toBeInTheDocument();
  expect(screen.getByRole("menuitem", { name: "Delete" })).toBeInTheDocument();
  expect(screen.queryByRole("menuitem", { name: "Reset password" })).not.toBeInTheDocument();
  await userEvent.keyboard("{Escape}");

  await userEvent.click(within(kim).getByRole("button", { name: "Actions for kim" }));
  expect(await screen.findByRole("menuitem", { name: "Reset password" })).toBeInTheDocument();
});

it("shows two-step verification and resets it for others but not for yourself", async () => {
  users([
    { ...ME, two_factor: true },
    { ...KIM, two_factor: true },
  ]);
  const resets: string[] = [];
  server.use(
    http.delete(apiUrl("/users/:key/two-factor"), ({ params }) => {
      resets.push(String(params.key));
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<UsersPage />);
  const kim = (await screen.findByRole("cell", { name: "kim" })).closest("tr")!;
  expect(within(kim).getByRole("cell", { name: "On" })).toBeInTheDocument();
  await user.click(within(kim).getByRole("button", { name: "Actions for kim" }));
  await user.click(screen.getByRole("menuitem", { name: "Reset two-step verification" }));
  const confirm = screen.getByRole("alertdialog");
  await user.click(within(confirm).getByRole("button", { name: "Reset two-step verification" }));
  await waitFor(() => expect(resets).toEqual([KIM.id]));

  const me = screen.getByRole("cell", { name: /^admin/ }).closest("tr")!;
  await user.click(within(me).getByRole("button", { name: "Actions for admin" }));
  expect(
    screen.queryByRole("menuitem", { name: "Reset two-step verification" }),
  ).not.toBeInTheDocument();
});

it("explains an empty user list and offers to create a user", async () => {
  users([]);
  renderPage(<UsersPage />);
  const empty = (await screen.findByText("No users.")).closest<HTMLElement>(
    "[data-slot=empty-state]",
  )!;
  expect(empty).toHaveTextContent("sign in as operators or viewers");
  expect(within(empty).queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 만들기 단추는 비었어도 화면 머리에 하나만 있다(빈 상태 판에는 없다)
  expect(within(empty).queryByRole("button", { name: "Create a user" })).not.toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Create a user" }));
  expect(await screen.findByRole("form", { name: "New user" })).toBeInTheDocument();
});

it("opens the permissions given to a user from the row's main action", async () => {
  users([ME, { ...KIM, two_factor: true }]);
  const user = userEvent.setup();
  const { router } = renderPage(<UsersPage />, { path: "/settings/users" });
  const row = (await screen.findByText("kim")).closest("tr")!;
  // 2단계 인증은 칩으로
  expect(row).toHaveTextContent("On");
  await user.click(within(row).getByRole("button", { name: "View permissions kim" }));
  await waitFor(() =>
    expect(`${router.state.location.pathname}${router.state.location.search}`).toBe(
      "/settings/permissions?q=kim",
    ),
  );
});
