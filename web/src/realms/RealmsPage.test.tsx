import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { RealmsPage } from "@/realms/RealmsPage";
import { expectNoAxeViolations } from "@/test/axe";
import { choose, create, fillIn, openPanel } from "@/test/composer";
import { ADMIN, renderPage } from "@/test/render";
import { rowMenuItem } from "@/test/rowMenu";
import { apiUrl, server } from "@/test/server";

const CORP = {
  id: "00000000-0000-0000-0000-0000000000c1",
  name: "corp",
  revision: 7,
  display: "Corp directory",
  backend: {
    kind: "ldap",
    url: "ldaps://ldap.corp.example",
    base_dn: "dc=corp,dc=example",
    bind_dn: "cn=svc,dc=corp,dc=example",
    has_bind_password: true,
    user_filter: "(&(objectClass=person)(uid={username}))",
    group_attr: "memberOf",
    timeout_secs: 10,
  },
  roles: {
    groups: [{ group: "cn=ops,ou=groups,dc=corp,dc=example", role: "operator" }],
    default: "viewer",
  },
};

const LAB = {
  ...CORP,
  id: "00000000-0000-0000-0000-0000000000c2",
  name: "lab",
  revision: 3,
  display: undefined,
  backend: { ...CORP.backend, url: "ldap://10.0.0.5:389", has_bind_password: false },
  roles: { groups: [] },
};

type User = ReturnType<typeof userEvent.setup>;

// 작성기 패널(만들기 개편 CX-5): 칸 이름표 → 그 칸이 든 패널
const PANEL: Record<string, string> = {
  Name: "Name",
  "Display name": "Name",
  URL: "Connection",
  "Base DN": "Connection",
  Issuer: "Connection",
  "Client ID": "Connection",
  "Bind DN": "Sign-in to the directory",
  "Bind password": "Sign-in to the directory",
  "Client secret": "Sign-in to the directory",
  "User filter": "Finding users",
  "Group attribute": "Finding users",
  Scopes: "Finding users",
  "Username claim": "Finding users",
  "Groups claim": "Finding users",
  "CA certificate (PEM)": "TLS and timeout",
  "Timeout (seconds)": "TLS and timeout",
};

/** 칸이 든 패널의 고르기 창을 연다(열린 창이 있으면 닫고) */
async function panelOf(user: User, label: string) {
  if (screen.queryByRole("dialog", { name: new RegExp(`^${PANEL[label]}`) })) {
    return screen.getByRole("dialog", { name: new RegExp(`^${PANEL[label]}`) });
  }
  return openPanel(user, PANEL[label]!);
}

/** 칸들을 채우고(빈 글이면 비움) 그 패널마다 적용한다 */
async function fill(user: User, fields: [label: string, value: string][]) {
  for (const [label, value] of fields) {
    const pick = await panelOf(user, label);
    await fillIn(user, label, value, pick);
    await user.click(within(pick).getByRole("button", { name: "Apply" }));
    await waitFor(() => expect(pick).not.toBeInTheDocument());
  }
}

/** 작성기에 이 문제가 보인다(패널·요약 줄) */
function shows(sheet: HTMLElement, text: string) {
  expect(within(sheet).getAllByText(text)[0]).toBeVisible();
}

/** 열린 고르기 창과 작성기 서랍을 닫는다 */
async function closeAll(user: User, sheet: HTMLElement) {
  while (sheet.isConnected) {
    await user.keyboard("{Escape}");
  }
}

// 패널을 여러 번 여닫는 긴 시험은 30초까지 기다린다(부하가 큰 머신에서 5초를 넘음).

/** 영역 목록. 돌려받은 함수로 다음 읽기의 목록을 바꾼다. */
function realms(list: unknown[]) {
  let items = list;
  server.use(http.get(apiUrl("/realms"), () => HttpResponse.json({ revision: 1, items })));
  return (next: unknown[]) => {
    items = next;
  };
}

it("lists realms by name", async () => {
  realms([LAB, CORP]);
  renderPage(<RealmsPage />);
  const table = await screen.findByRole("table", { name: "Sign-in methods (realms)" });
  await within(table).findByText("corp");
  const rows = within(table).getAllByRole("row");
  expect(
    rows.map((r) =>
      within(r)
        .queryAllByRole("cell")
        .map((c) => c.textContent),
    ),
  ).toEqual([
    [],
    // 끝의 둘: 행 동작(주 "Test" + ⋯), 좁은 폭에서 접은 열 펼침
    ["corp", "Corp directory", "LDAP", "ldaps://ldap.corp.example", "Test", ""],
    ["lab", "—", "LDAP", "ldap://10.0.0.5:389", "Test", ""],
  ]);
});

it("tells other roles that only admins manage realms", async () => {
  let reads = 0;
  server.use(
    http.get(apiUrl("/realms"), () => {
      reads += 1;
      return HttpResponse.json({ revision: 1, items: [CORP] });
    }),
  );
  renderPage(<RealmsPage />, { as: { ...ADMIN, role: "operator" } });
  expect(await screen.findByText("Only administrators can manage realms.")).toBeInTheDocument();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
  expect(reads).toBe(0);
});

it("creates an LDAP realm with a group mapping", async () => {
  const change = realms([CORP]);
  let body: unknown;
  server.use(
    http.post(apiUrl("/realms"), async ({ request }) => {
      body = await request.json();
      change([CORP, LAB]);
      return HttpResponse.json(LAB, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<RealmsPage />);
  await screen.findByText("corp");
  await user.click(screen.getByRole("button", { name: "Create a sign-in realm" }));
  // 작성기 서랍: 종류 카드·이름·연결·바인드·사용자 찾기(고급)·TLS·그룹 → 역할·기본 역할
  const sheet = await screen.findByRole("dialog", { name: "Create an LDAP realm" });
  // 서버의 기본값으로 시작한다(고급 패널은 "자동").
  expect(
    within(sheet).getByRole("button", {
      name: /^Finding users \(advanced\): \(&\(objectClass=person\)\(uid=\{username\}\)\) · memberOf/,
    }),
  ).toBeInTheDocument();
  expect(
    within(sheet).getByRole("button", { name: /^TLS and timeout \(advanced\): System CAs · 10 s/ }),
  ).toBeInTheDocument();
  let pick = await openPanel(user, "Finding users");
  expect(within(pick).getByLabelText("User filter")).toHaveValue(
    "(&(objectClass=person)(uid={username}))",
  );
  expect(within(pick).getByLabelText("Group attribute")).toHaveValue("memberOf");
  await user.keyboard("{Escape}");
  await expectNoAxeViolations(container);

  // `local`은 예약된 이름이고, 주소와 base DN이 있어야 하며, 시간 제한은 30초까지다.
  await fill(user, [
    ["Name", "local"],
    ["Timeout (seconds)", "31"],
  ]);
  await create(user);
  shows(sheet, "local is reserved for local users.");
  shows(sheet, "Use a whole number of seconds from 1 to 30.");
  shows(sheet, "Use ldap://host[:port] (with StartTLS) or ldaps://host[:port].");
  expect(body).toBeUndefined();
  // 만들기는 첫 문제의 창을 그 칸에 초점을 두고 연다
  pick = await screen.findByRole("dialog", { name: /^Name/ });
  await waitFor(() => expect(within(pick).getByLabelText("Name")).toHaveFocus());

  await fill(user, [
    ["Name", "lab"],
    ["Display name", "Lab LDAP"],
    ["URL", "ldap://10.0.0.5:389"],
    ["Base DN", "dc=lab,dc=example"],
    ["Bind DN", "cn=svc,dc=lab,dc=example"],
    ["Bind password", "svc-secret"],
    ["CA certificate (PEM)", "-----BEGIN CERT"],
    ["Timeout (seconds)", "5"],
  ]);
  // 그룹 셋을 더하고 가운데 것을 뺀다. 빈 그룹 행의 오류는 입력의 설명이다.
  pick = await openPanel(user, "Group to role mapping");
  for (let i = 0; i < 3; i++) {
    await user.click(within(pick).getByRole("button", { name: "Add group" }));
  }
  await user.click(within(pick).getByRole("button", { name: "Apply" }));
  await create(user);
  pick = await screen.findByRole("dialog", { name: /^Group to role mapping/ });
  expect(within(pick).getByLabelText("Group 1")).toHaveAccessibleDescription(
    "Enter a group DN or remove the row.",
  );
  expect(within(pick).getByLabelText("Group 1")).toBeInvalid();
  expect(body).toBeUndefined();
  await user.type(within(pick).getByLabelText("Group 1"), "cn=admins,dc=lab,dc=example");
  await user.selectOptions(within(pick).getByLabelText("Role of group 1"), "admin");
  await user.type(within(pick).getByLabelText("Group 2"), "cn=gone,dc=lab,dc=example");
  await user.type(within(pick).getByLabelText("Group 3"), "cn=ops,dc=lab,dc=example");
  await user.selectOptions(within(pick).getByLabelText("Role of group 3"), "operator");
  await user.click(within(pick).getByRole("button", { name: "Remove group 2" }));
  await user.click(within(pick).getByRole("button", { name: "Apply" }));
  pick = await openPanel(user, "Default role");
  await choose(user, pick, "Viewer");
  // 요청 보기는 비밀을 가린다
  await user.click(within(sheet).getByRole("button", { name: "View the request" }));
  const code = await screen.findByRole("dialog", { name: "View the request" });
  expect(code).toHaveTextContent('"bind_password": "••••••"');
  expect(code).not.toHaveTextContent("svc-secret");
  await user.keyboard("{Escape}");
  await create(user);

  expect((await screen.findAllByText("Created realm lab."))[0]).toBeInTheDocument();
  expect(body).toEqual({
    name: "lab",
    display: "Lab LDAP",
    backend: {
      kind: "ldap",
      url: "ldap://10.0.0.5:389",
      base_dn: "dc=lab,dc=example",
      bind_dn: "cn=svc,dc=lab,dc=example",
      bind_password: "svc-secret",
      user_filter: "(&(objectClass=person)(uid={username}))",
      group_attr: "memberOf",
      ca_pem: "-----BEGIN CERT",
      timeout_secs: 5,
    },
    roles: {
      groups: [
        { group: "cn=admins,dc=lab,dc=example", role: "admin" },
        { group: "cn=ops,dc=lab,dc=example", role: "operator" },
      ],
      default: "viewer",
    },
  });
  expect(await screen.findByRole("cell", { name: "lab" })).toBeInTheDocument();
}, 30_000);

it("keeps, replaces or clears the bind password when editing", async () => {
  realms([CORP]);
  const sent: { ifMatch: string | null; body: { backend: Record<string, unknown> } }[] = [];
  server.use(
    http.put(apiUrl("/realms/corp"), async ({ request }) => {
      sent.push({
        ifMatch: request.headers.get("If-Match"),
        body: (await request.json()) as { backend: Record<string, unknown> },
      });
      return HttpResponse.json(CORP);
    }),
  );
  const user = userEvent.setup();
  renderPage(<RealmsPage />);

  async function edit() {
    await user.click((await rowMenuItem("corp", "Edit"))!);
    return screen.findByRole("dialog", { name: "Edit realm corp" });
  }
  async function save(sheet: HTMLElement) {
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(sheet).not.toBeInTheDocument());
  }

  // 비워 두면 보내지 않아 저장된 비밀번호가 남는다. 고치기도 같은 작성기다(종류 카드 없음).
  let sheet = await edit();
  expect(within(sheet).queryByRole("button", { name: /^Kind/ })).toBeNull();
  let pick = await openPanel(user, "Name");
  expect(within(pick).getByLabelText("Name")).toHaveValue("corp");
  expect(within(pick).getByLabelText("Name")).toHaveAttribute("readonly");
  await user.keyboard("{Escape}");
  pick = await openPanel(user, "Sign-in to the directory");
  expect(within(pick).getByLabelText("Bind password")).toHaveValue("");
  expect(within(pick).getByText("A password is saved. Leave this empty to keep it.")).toBeVisible();
  await user.keyboard("{Escape}");
  pick = await openPanel(user, "Group to role mapping");
  expect(within(pick).getByLabelText("Group 1")).toHaveValue("cn=ops,ou=groups,dc=corp,dc=example");
  await user.keyboard("{Escape}");
  expect(within(sheet).getByRole("button", { name: "Default role: Viewer" })).toBeInTheDocument();
  await fill(user, [["Display name", ""]]);
  await save(sheet);
  expect((await screen.findAllByText("Saved realm corp."))[0]).toBeInTheDocument();
  expect(sent[0]!.ifMatch).toBe("7");
  expect(sent[0]!.body).toEqual({
    backend: {
      kind: "ldap",
      url: "ldaps://ldap.corp.example",
      base_dn: "dc=corp,dc=example",
      bind_dn: "cn=svc,dc=corp,dc=example",
      user_filter: "(&(objectClass=person)(uid={username}))",
      group_attr: "memberOf",
      timeout_secs: 10,
    },
    roles: {
      groups: [{ group: "cn=ops,ou=groups,dc=corp,dc=example", role: "operator" }],
      default: "viewer",
    },
  });

  // 새 비밀번호를 넣으면 바꾼다.
  sheet = await edit();
  await fill(user, [["Bind password", "new-secret"]]);
  await save(sheet);
  expect(sent[1]!.body.backend.bind_password).toBe("new-secret");

  // 지우기를 고르면 빈 글을 보낸다(입력은 막힌다). 바인드 DN도 비워야 한다(익명 검색).
  sheet = await edit();
  pick = await openPanel(user, "Sign-in to the directory");
  await user.click(within(pick).getByLabelText("Clear the saved password"));
  expect(within(pick).getByLabelText("Bind password")).toBeDisabled();
  await user.click(within(pick).getByRole("button", { name: "Apply" }));
  await user.click(within(sheet).getByRole("button", { name: "Save" }));
  shows(sheet, "To clear the saved password, also clear the bind DN.");
  expect(sent).toHaveLength(2);
  await fill(user, [["Bind DN", ""]]);
  await save(sheet);
  expect(sent[2]!.body.backend.bind_password).toBe("");
  expect(sent[2]!.body.backend).not.toHaveProperty("bind_dn");
  expect(sent).toHaveLength(3);
}, 30_000);

it("asks for the bind password again when the server changes", async () => {
  realms([CORP, LAB]);
  const sent: { backend: Record<string, unknown> }[] = [];
  server.use(
    http.put(apiUrl("/realms/corp"), async ({ request }) => {
      sent.push((await request.json()) as { backend: Record<string, unknown> });
      return HttpResponse.json(CORP);
    }),
  );
  const user = userEvent.setup();
  renderPage(<RealmsPage />);
  const again = "Enter the bind password again: the URL, bind DN or CA certificate changed.";

  // URL·바인드 DN·CA 가운데 하나라도 바꾸면 비밀번호를 다시 넣어야 한다(서버의 400과 같은 규칙).
  for (const [label, value] of [
    ["URL", "ldaps://other.example"],
    ["Bind DN", "cn=other,dc=corp,dc=example"],
    ["CA certificate (PEM)", "-----BEGIN CERT"],
  ] as const) {
    await user.click((await rowMenuItem("corp", "Edit"))!);
    const sheet = await screen.findByRole("dialog", { name: "Edit realm corp" });
    await fill(user, [[label, value]]);
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    shows(sheet, again);
    expect(sent).toHaveLength(0);
    await closeAll(user, sheet);
  }

  // 바인드 DN만 비우면 비밀번호를 다시 넣을 것이 아니라 저장된 비밀번호 지우기를 골라야 한다.
  await user.click((await rowMenuItem("corp", "Edit"))!);
  const cleared = await screen.findByRole("dialog", { name: "Edit realm corp" });
  await fill(user, [["Bind DN", ""]]);
  await user.click(within(cleared).getByRole("button", { name: "Save" }));
  shows(cleared, 'The bind DN is empty: choose "Clear the saved password" to search anonymously.');
  expect(within(cleared).queryByText(again)).not.toBeInTheDocument();
  expect(sent).toHaveLength(0);
  const pick = await screen.findByRole("dialog", { name: /^Sign-in to the directory/ });
  await user.click(within(pick).getByLabelText("Clear the saved password"));
  await user.click(within(pick).getByRole("button", { name: "Apply" }));
  await user.click(within(cleared).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(cleared).not.toBeInTheDocument());
  expect(sent[0]!.backend.bind_password).toBe("");
  expect(sent[0]!.backend).not.toHaveProperty("bind_dn");

  // 새 비밀번호와 함께면 보낸다.
  await user.click((await rowMenuItem("corp", "Edit"))!);
  const sheet = await screen.findByRole("dialog", { name: "Edit realm corp" });
  await fill(user, [
    ["URL", "ldaps://other.example"],
    ["Bind password", "svc-secret"],
  ]);
  await user.click(within(sheet).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sheet).not.toBeInTheDocument());
  expect(sent[1]!.backend).toMatchObject({
    url: "ldaps://other.example",
    bind_password: "svc-secret",
  });

  // 바인드 DN이 있는데 저장된 비밀번호가 없으면 넣어야 한다.
  await user.click((await rowMenuItem("lab", "Edit"))!);
  const lab = await screen.findByRole("dialog", { name: "Edit realm lab" });
  await user.click(within(lab).getByRole("button", { name: "Save" }));
  shows(lab, "Enter a bind password for the bind DN, or clear the bind DN to search anonymously.");
  // 저장은 첫 문제의 창을 그 칸에 열어 둔다
  const bind = await screen.findByRole("dialog", { name: /^Sign-in to the directory/ });
  expect(within(bind).getByLabelText("Bind password")).toBeInvalid();
}, 30_000);

it("creates a similar realm with the same settings and the secrets left empty", async () => {
  realms([CORP]);
  let body: unknown;
  server.use(
    http.post(apiUrl("/realms"), async ({ request }) => {
      body = await request.json();
      return HttpResponse.json(LAB, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<RealmsPage />);
  await user.click((await rowMenuItem("corp", "Create similar…"))!);
  const sheet = await screen.findByRole("dialog", { name: "Create an LDAP realm" });
  expect(
    within(sheet).getByRole("button", { name: /^Name: corp-2 — Corp directory/ }),
  ).toBeInTheDocument();
  expect(
    within(sheet).getByRole("button", { name: /^Connection: ldaps:\/\/ldap\.corp\.example/ }),
  ).toBeInTheDocument();
  // 비밀번호는 베끼지 않는다 — 바인드 DN이 있으니 다시 넣으라고 한다
  await create(user);
  shows(
    sheet,
    "Enter a bind password for the bind DN, or clear the bind DN to search anonymously.",
  );
  expect(body).toBeUndefined();
  const pick = await screen.findByRole("dialog", { name: /^Sign-in to the directory/ });
  expect(within(pick).getByLabelText("Bind password")).toHaveValue("");
  await fillIn(user, "Bind password", "svc-secret", pick);
  await user.keyboard("{Enter}");
  await create(user);
  await waitFor(() => expect(body).toBeDefined());
  expect(body).toEqual({
    name: "corp-2",
    display: "Corp directory",
    backend: { ...CORP.backend, has_bind_password: undefined, bind_password: "svc-secret" },
    roles: CORP.roles,
  });
}, 30_000);

it("deletes a realm after confirming", async () => {
  const change = realms([CORP, LAB]);
  let deleted = false;
  server.use(
    http.delete(apiUrl("/realms/lab"), () => {
      deleted = true;
      change([CORP]);
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<RealmsPage />);
  await user.click((await rowMenuItem("lab", "Delete"))!);
  const confirm = await screen.findByRole("alertdialog");
  expect(confirm).toHaveTextContent("Delete realm lab?");
  await user.click(within(confirm).getByRole("button", { name: "Delete" }));
  expect(await screen.findByText("Deleted realm lab.")).toBeInTheDocument();
  expect(deleted).toBe(true);
  await waitFor(() => expect(screen.queryByRole("cell", { name: "lab" })).not.toBeInTheDocument());
});

it("tests a realm and shows each step", async () => {
  realms([CORP]);
  const bodies: unknown[] = [];
  const results = [
    {
      steps: [
        { name: "connect", ok: true, message: "connected" },
        { name: "service_bind", ok: true, message: "bound as cn=svc" },
        { name: "search", ok: true, message: "found 1 entry" },
        { name: "user_bind", ok: true, message: "password accepted" },
        { name: "groups", ok: true, message: "2 groups" },
      ],
      dn: "uid=alice,ou=people,dc=corp,dc=example",
      groups: ["cn=ops,ou=groups,dc=corp,dc=example", "cn=all,ou=groups,dc=corp,dc=example"],
      role: "operator",
    },
    {
      steps: [
        { name: "connect", ok: true, message: "connected" },
        { name: "service_bind", ok: false, message: "invalid credentials" },
      ],
      dn: null,
      groups: [],
      role: null,
    },
  ];
  server.use(
    http.post(apiUrl("/realms/corp/actions/test"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(results.shift());
    }),
  );
  const user = userEvent.setup();
  renderPage(<RealmsPage />);
  await user.click(await screen.findByRole("button", { name: "Test corp" }));
  const dialog = await screen.findByRole("dialog", { name: "Test realm corp" });
  await user.type(within(dialog).getByLabelText("Username"), "alice");
  await user.type(within(dialog).getByLabelText("Password"), "alice-secret");
  await user.click(within(dialog).getByRole("button", { name: "Test" }));

  const steps = await within(dialog).findByRole("table", { name: "Steps" });
  expect(
    within(steps)
      .getAllByRole("row")
      .slice(1)
      .map((r) =>
        within(r)
          .getAllByRole("cell")
          .map((c) => c.textContent),
      ),
  ).toEqual([
    ["Connect", "OK", "connected"],
    ["Service account bind", "OK", "bound as cn=svc"],
    ["Find the user", "OK", "found 1 entry"],
    ["User bind", "OK", "password accepted"],
    ["Groups", "OK", "2 groups"],
  ]);
  expect(within(dialog).getByText("uid=alice,ou=people,dc=corp,dc=example")).toBeVisible();
  expect(within(dialog).getByText("cn=all,ou=groups,dc=corp,dc=example")).toBeVisible();
  expect(within(dialog).getByText("Operator")).toBeVisible();
  expect(bodies).toEqual([{ username: "alice", password: "alice-secret" }]);

  // 실패한 단계에서 멈추고, 역할이 없으면 로그인이 거절된다고 알린다.
  await user.click(within(dialog).getByRole("button", { name: "Test" }));
  await waitFor(() =>
    expect(within(dialog).getByRole("table", { name: "Steps" })).toHaveTextContent(
      "invalid credentials",
    ),
  );
  expect(within(dialog).getByRole("table", { name: "Steps" })).toHaveTextContent("Failed");
  expect(within(dialog).getByText("No role: sign-in would be refused.")).toBeVisible();
  // 빈 DN과 그룹은 같은 "—"(고정폭 글꼴이 아님)
  const blanks = within(dialog).getAllByText("—");
  expect(blanks).toHaveLength(2);
  for (const blank of blanks) {
    expect(blank).not.toHaveClass("font-mono");
  }
  // 영역 시험은 사용자를 만들지 않는다. 대화상자는 닫을 때까지 남는다.
  await user.click(within(dialog).getByRole("button", { name: "Done" }));
  await waitFor(() => expect(dialog).not.toBeInTheDocument());
});

const OKTA = {
  id: "00000000-0000-0000-0000-0000000000c3",
  name: "okta",
  revision: 9,
  display: "Okta",
  backend: {
    kind: "oidc",
    issuer: "https://corp.okta.example/oauth2/default",
    client_id: "oplite",
    has_client_secret: true,
    scopes: ["openid", "profile", "email", "groups"],
    username_claim: "preferred_username",
    groups_claim: "groups",
    timeout_secs: 10,
  },
  roles: { groups: [{ group: "opl-admins", role: "admin" }] },
};

it("lists an OIDC realm with its issuer", async () => {
  realms([OKTA, CORP]);
  renderPage(<RealmsPage />);
  const table = await screen.findByRole("table", { name: "Sign-in methods (realms)" });
  const row = (await within(table).findByText("okta")).closest("tr")!;
  expect(
    within(row)
      .getAllByRole("cell")
      .slice(0, 4)
      .map((c) => c.textContent),
  ).toEqual(["okta", "Okta", "OIDC", "https://corp.okta.example/oauth2/default"]);
});

it("creates an OIDC realm and shows the redirect URI to register", async () => {
  const change = realms([CORP]);
  let body: unknown;
  server.use(
    http.post(apiUrl("/realms"), async ({ request }) => {
      body = await request.json();
      change([CORP, OKTA]);
      return HttpResponse.json(OKTA, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  const { container } = renderPage(<RealmsPage />);
  await screen.findByText("corp");
  await user.click(screen.getByRole("button", { name: "Create a sign-in realm" }));
  await screen.findByRole("dialog", { name: "Create an LDAP realm" });
  // 종류 카드
  let pick = await openPanel(user, "Kind");
  await choose(user, pick, "OIDC");
  const sheet = await screen.findByRole("dialog", { name: "Create an OIDC realm" });
  // 서버의 기본값으로 시작한다.
  pick = await openPanel(user, "Finding users");
  expect(within(pick).queryByLabelText("User filter")).not.toBeInTheDocument();
  expect(within(pick).getByLabelText("Scopes")).toHaveValue("openid profile email");
  expect(within(pick).getByLabelText("Username claim")).toHaveValue("preferred_username");
  expect(within(pick).getByLabelText("Groups claim")).toHaveValue("groups");
  await user.keyboard("{Escape}");
  pick = await openPanel(user, "Connection");
  expect(within(pick).queryByLabelText("Base DN")).not.toBeInTheDocument();
  // 이 노드의 콜백 주소를 IdP에 등록하도록 보이고 복사할 수 있다.
  const uri = `${window.location.origin}/api/v1/auth/oidc/callback`;
  expect(within(pick).getByLabelText("Redirect URI")).toHaveValue(uri);
  expect(within(pick).getByLabelText("Redirect URI")).toHaveAttribute("readonly");
  await user.click(within(pick).getByRole("button", { name: "Copy the redirect URI" }));
  expect(await navigator.clipboard.readText()).toBe(uri);
  await expectNoAxeViolations(container);
  await user.keyboard("{Escape}");

  // 서버 검증과 같은 검사: https issuer(쿼리 없음), client ID, openid scope, 클레임 이름.
  await fill(user, [
    ["Name", "okta"],
    ["Issuer", "http://corp.okta.example"],
    ["Scopes", "profile email"],
    ["Groups claim", ""],
  ]);
  await create(user);
  shows(sheet, "Use https://host[:port][/path] without a query or fragment.");
  shows(sheet, "Include openid.");
  pick = await screen.findByRole("dialog", { name: /^Connection/ });
  expect(within(pick).getByLabelText("Client ID")).toHaveAccessibleDescription(
    expect.stringContaining("Enter a value."),
  );
  await user.keyboard("{Escape}");
  pick = await openPanel(user, "Finding users");
  expect(within(pick).getByLabelText("Groups claim")).toBeInvalid();
  await user.keyboard("{Escape}");
  await fill(user, [["Issuer", "https://corp.okta.example/?x=1"]]);
  await create(user);
  pick = await screen.findByRole("dialog", { name: /^Connection/ });
  expect(within(pick).getByLabelText("Issuer")).toBeInvalid();
  expect(body).toBeUndefined();
  await user.keyboard("{Escape}");

  await fill(user, [
    ["Display name", "Okta"],
    ["Issuer", "https://corp.okta.example/oauth2/default"],
    ["Client ID", "oplite"],
    ["Client secret", "client-secret"],
    ["Scopes", " openid  profile email groups "],
    ["Groups claim", "groups"],
  ]);
  pick = await openPanel(user, "Group to role mapping");
  await user.click(within(pick).getByRole("button", { name: "Add group" }));
  await user.type(within(pick).getByLabelText("Group 1"), "opl-admins");
  await user.selectOptions(within(pick).getByLabelText("Role of group 1"), "admin");
  await user.click(within(pick).getByRole("button", { name: "Apply" }));
  await create(user);

  expect((await screen.findAllByText("Created realm okta."))[0]).toBeInTheDocument();
  expect(body).toEqual({
    name: "okta",
    display: "Okta",
    backend: {
      kind: "oidc",
      issuer: "https://corp.okta.example/oauth2/default",
      client_id: "oplite",
      client_secret: "client-secret",
      scopes: ["openid", "profile", "email", "groups"],
      username_claim: "preferred_username",
      groups_claim: "groups",
      timeout_secs: 10,
    },
    roles: { groups: [{ group: "opl-admins", role: "admin" }] },
  });
}, 30_000);

it("keeps, replaces or clears the client secret when editing", async () => {
  realms([OKTA]);
  const sent: { ifMatch: string | null; body: { backend: Record<string, unknown> } }[] = [];
  server.use(
    http.put(apiUrl("/realms/okta"), async ({ request }) => {
      sent.push({
        ifMatch: request.headers.get("If-Match"),
        body: (await request.json()) as { backend: Record<string, unknown> },
      });
      return HttpResponse.json(OKTA);
    }),
  );
  const user = userEvent.setup();
  renderPage(<RealmsPage />);
  async function edit() {
    await user.click((await rowMenuItem("okta", "Edit"))!);
    return screen.findByRole("dialog", { name: "Edit realm okta" });
  }
  async function save(sheet: HTMLElement) {
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(sheet).not.toBeInTheDocument());
  }
  const again = "Enter the client secret again: the issuer, client ID or CA certificate changed.";

  // 비워 두면 보내지 않아 저장된 비밀이 남는다. 종류는 고칠 수 없다.
  let sheet = await edit();
  expect(within(sheet).queryByRole("button", { name: /^Kind/ })).not.toBeInTheDocument();
  expect(
    within(sheet).getByRole("button", {
      name: /^Connection: https:\/\/corp\.okta\.example\/oauth2\/default/,
    }),
  ).toBeInTheDocument();
  let pick = await openPanel(user, "Finding users");
  expect(within(pick).getByLabelText("Scopes")).toHaveValue("openid profile email groups");
  await user.keyboard("{Escape}");
  pick = await openPanel(user, "Sign-in to the directory");
  expect(within(pick).getByLabelText("Client secret")).toHaveValue("");
  expect(within(pick).getByText("A secret is saved. Leave this empty to keep it.")).toBeVisible();
  await user.keyboard("{Escape}");
  await save(sheet);
  expect(sent[0]!.ifMatch).toBe("9");
  expect(sent[0]!.body.backend).toEqual({
    kind: "oidc",
    issuer: "https://corp.okta.example/oauth2/default",
    client_id: "oplite",
    scopes: ["openid", "profile", "email", "groups"],
    username_claim: "preferred_username",
    groups_claim: "groups",
    timeout_secs: 10,
  });

  // issuer·client ID·CA 가운데 하나라도 바꾸면 비밀을 다시 넣어야 한다(서버의 400과 같은 규칙).
  for (const [label, value] of [
    ["Issuer", "https://other.example"],
    ["Client ID", "other"],
    ["CA certificate (PEM)", "-----BEGIN CERT"],
  ] as const) {
    sheet = await edit();
    await fill(user, [[label, value]]);
    await user.click(within(sheet).getByRole("button", { name: "Save" }));
    shows(sheet, again);
    expect(sent).toHaveLength(1);
    await closeAll(user, sheet);
  }

  // 새 비밀과 함께면 보낸다.
  sheet = await edit();
  await fill(user, [
    ["Client ID", "other"],
    ["Client secret", "new-secret"],
  ]);
  await save(sheet);
  expect(sent[1]!.body.backend).toMatchObject({ client_id: "other", client_secret: "new-secret" });

  // 지우기를 고르면 빈 글을 보낸다(공개 클라이언트). 입력은 막히고 바뀐 issuer도 괜찮다.
  sheet = await edit();
  pick = await openPanel(user, "Sign-in to the directory");
  await user.click(within(pick).getByLabelText("Clear the saved secret (public client)"));
  expect(within(pick).getByLabelText("Client secret")).toBeDisabled();
  await user.click(within(pick).getByRole("button", { name: "Apply" }));
  await fill(user, [["Issuer", "https://other.example"]]);
  await save(sheet);
  expect(sent[2]!.body.backend).toMatchObject({
    issuer: "https://other.example",
    client_secret: "",
  });
}, 30_000);

it("edits a public client without asking for a secret", async () => {
  const pub = { ...OKTA, backend: { ...OKTA.backend, has_client_secret: false } };
  realms([pub]);
  let body: { backend: Record<string, unknown> } | undefined;
  server.use(
    http.put(apiUrl("/realms/okta"), async ({ request }) => {
      body = (await request.json()) as { backend: Record<string, unknown> };
      return HttpResponse.json(pub);
    }),
  );
  const user = userEvent.setup();
  renderPage(<RealmsPage />);
  await user.click((await rowMenuItem("okta", "Edit"))!);
  const sheet = await screen.findByRole("dialog", { name: "Edit realm okta" });
  expect(
    within(sheet).getByRole("button", { name: /^Sign-in to the directory: Public client/ }),
  ).toBeInTheDocument();
  const pick = await openPanel(user, "Sign-in to the directory");
  expect(within(pick).getByText("Leave empty for a public client (PKCE only).")).toBeVisible();
  expect(
    within(pick).queryByLabelText("Clear the saved secret (public client)"),
  ).not.toBeInTheDocument();
  await user.keyboard("{Escape}");
  await fill(user, [["Issuer", "https://other.example/"]]);
  await user.click(within(sheet).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sheet).not.toBeInTheDocument());
  expect(body!.backend.issuer).toBe("https://other.example/");
  expect(body!.backend).not.toHaveProperty("client_secret");
});

it("tests an OIDC realm without asking for a user", async () => {
  realms([OKTA]);
  const bodies: string[] = [];
  server.use(
    http.post(apiUrl("/realms/okta/actions/test"), async ({ request }) => {
      bodies.push(await request.text());
      return HttpResponse.json({
        steps: [
          { name: "discovery", ok: true, message: "issuer matches" },
          { name: "jwks", ok: false, message: "no RS256 or ES256 signing keys" },
        ],
        dn: null,
        groups: [],
        role: null,
      });
    }),
  );
  const user = userEvent.setup();
  renderPage(<RealmsPage />);
  await user.click(await screen.findByRole("button", { name: "Test okta" }));
  const dialog = await screen.findByRole("dialog", { name: "Test realm okta" });
  expect(dialog).toHaveTextContent(
    "Checks the identity provider's discovery document and signing keys. No one signs in.",
  );
  expect(within(dialog).queryByLabelText("Username")).not.toBeInTheDocument();
  expect(within(dialog).queryByLabelText("Password")).not.toBeInTheDocument();
  await user.click(within(dialog).getByRole("button", { name: "Test" }));
  const steps = await within(dialog).findByRole("table", { name: "Steps" });
  expect(
    within(steps)
      .getAllByRole("row")
      .slice(1)
      .map((r) =>
        within(r)
          .getAllByRole("cell")
          .map((c) => c.textContent),
      ),
  ).toEqual([
    ["Discovery", "OK", "issuer matches"],
    ["Signing keys", "Failed", "no RS256 or ES256 signing keys"],
  ]);
  // 사용자가 없으므로 DN·그룹·역할은 보이지 않는다.
  expect(within(dialog).queryByText("No role: sign-in would be refused.")).not.toBeInTheDocument();
  // 본문 없이 부른다.
  expect(bodies).toEqual([""]);
});

it("explains an empty realm list and offers to create one", async () => {
  realms([]);
  const user = userEvent.setup();
  renderPage(<RealmsPage />, { as: ADMIN });
  const empty = (
    await screen.findByText("No realms. Only local users can sign in.")
  ).closest<HTMLElement>("[data-slot=empty-state]")!;
  expect(empty).toHaveTextContent("Create one to let people sign in with company accounts.");
  expect(within(empty).queryByRole("button", { name: "Learn more" })).not.toBeInTheDocument();
  // 만들기 단추는 비었어도 머리에 하나만 있다(빈 상태 판에는 없다)
  expect(
    within(empty).queryByRole("button", { name: "Create a sign-in realm" }),
  ).not.toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Create a sign-in realm" }));
  expect(await screen.findByRole("dialog", { name: "Create an LDAP realm" })).toBeInTheDocument();
});

const SSO = {
  ...CORP,
  id: "00000000-0000-0000-0000-0000000000c3",
  name: "sso",
  revision: 4,
  display: "Company",
  scim_enabled: false,
  backend: {
    kind: "saml",
    idp_entity_id: "https://idp.example/saml",
    sso_url: "https://idp.example/sso",
    certificates: ["-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----"],
    certificates_expire_at: [1_900_000_000],
    effective_sp_entity_id: "urn:orbivisor:00000000-0000-0000-0000-0000000000c3",
    groups_attribute: "groups",
  },
};

it("creates a SAML realm from pasted metadata", async () => {
  realms([]);
  let sent: unknown;
  server.use(
    http.post(apiUrl("/realms"), async ({ request }) => {
      sent = await request.json();
      return HttpResponse.json({ ...SSO }, { status: 201 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<RealmsPage />);
  await user.click(await screen.findByRole("button", { name: "Create a sign-in realm" }));
  await screen.findByRole("dialog", { name: "Create an LDAP realm" });
  await choose(user, await openPanel(user, "Kind"), "SAML");
  const sheet = await screen.findByRole("dialog", { name: "Create a SAML realm" });
  // 바인드·TLS는 없고 IdP에 등록할 값이 있다.
  expect(within(sheet).queryByRole("button", { name: /^TLS and timeout/ })).toBeNull();
  await fill(user, [["Name", "sso"]]);
  const sp = await openPanel(user, "Service provider (SP)");
  expect(within(sp).getByLabelText("ACS URL")).toHaveValue(
    `${window.location.origin}/api/v1/auth/saml/sso/acs`,
  );
  await user.click(within(sp).getByRole("button", { name: "Apply" }));
  const connection = await openPanel(user, "Connection");
  await user.click(within(connection).getByLabelText("IdP metadata (XML)"));
  await user.paste("<EntityDescriptor/>");
  // 메타데이터가 있으면 나머지 칸은 묻지 않는다.
  expect(within(connection).queryByLabelText("Sign-in URL")).toBeNull();
  await user.click(within(connection).getByRole("button", { name: "Apply" }));
  await create(user);
  await waitFor(() =>
    expect(sent).toEqual({
      name: "sso",
      backend: {
        kind: "saml",
        metadata_xml: "<EntityDescriptor/>",
        groups_attribute: "groups",
      },
      roles: { groups: [] },
    }),
  );
}, 30_000);

it("turns SCIM on, shows the token once and turns it off", async () => {
  realms([SSO, CORP]);
  const TOKEN = { id: "00000000-0000-0000-0000-0000000000d1", created_at: 1, expires_at: 2 };
  let tokens: (typeof TOKEN)[] = [];
  server.use(
    http.get(apiUrl("/realms/sso/scim"), () =>
      HttpResponse.json({
        enabled: tokens.length > 0,
        path: "/api/v1/scim/v2/sso",
        tokens,
        last_request_at: null,
        users: 2,
        disabled_users: 1,
        unprovisioned_users: 1,
        unprovisioned: ["bob@sso"],
        groups: [
          { id: "g1", display_name: "Admins", external_id: null, members: 1, role: "admin" },
          { id: "g2", display_name: "Staff", external_id: null, members: 2, role: null },
        ],
      }),
    ),
    http.post(apiUrl("/realms/sso/scim-tokens"), () => {
      tokens = [TOKEN];
      return HttpResponse.json({ token: TOKEN, secret: "opl_scim_secret" }, { status: 201 });
    }),
    http.delete(apiUrl(`/realms/sso/scim-tokens/${TOKEN.id}`), () => {
      tokens = [];
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const user = userEvent.setup();
  renderPage(<RealmsPage />);
  await screen.findByText("sso");
  expect(await rowMenuItem("corp", "Provisioning (SCIM)")).toBeNull();
  await user.click((await rowMenuItem("sso", "Provisioning (SCIM)"))!);
  const dialog = await screen.findByRole("dialog", {
    name: "Provisioning (SCIM) for realm sso",
  });
  expect(await within(dialog).findByLabelText("SCIM URL")).toHaveValue(
    `${window.location.origin}/api/v1/scim/v2/sso`,
  );
  expect(within(dialog).getByText("Off")).toBeVisible();
  expect(within(dialog).getByText(/^Once SCIM is on, 1 user cannot sign in/)).toBeVisible();
  const rows = within(within(dialog).getByRole("table", { name: "SCIM groups" }));
  expect(rows.getByRole("row", { name: "Admins 1 Administrator" })).toBeVisible();
  expect(rows.getByRole("row", { name: "Staff 2 Not mapped" })).toBeVisible();

  await user.click(within(dialog).getByRole("button", { name: "Create token" }));
  expect(await within(dialog).findByLabelText("Token")).toHaveValue("opl_scim_secret");
  expect(await within(dialog).findByText("On")).toBeVisible();
  await expectNoAxeViolations(dialog);

  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  const confirm = await screen.findByRole("alertdialog", { name: "Delete this SCIM token?" });
  expect(within(confirm).getByText(/^This is the last token, so SCIM turns off/)).toBeVisible();
  await user.click(within(confirm).getByRole("button", { name: "Delete" }));
  expect(await within(dialog).findByText("Off")).toBeVisible();
}, 30_000);
