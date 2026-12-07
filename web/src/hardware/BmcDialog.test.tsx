// 계획 82-6 BMC 설정 대화상자: 저장된 비밀번호(has_password)는 자리표시만, 비우면 보내지 않음, If-Match, 펜싱 설정 사용 경고,
// 무시 목록 칩, 연결 시험(닿음·단계·전원, 실패는 일반 이유), 지우기.
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { BmcDialog, specOf, formOf } from "@/hardware/BmcDialog";
import { expectNoAxeViolations } from "@/test/axe";
import { NODE } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const VIEW = {
  node: "node-a",
  revision: 7,
  bmc: {
    kind: "redfish",
    url: "https://10.0.9.11",
    user: "monitor",
    has_password: true,
    insecure: true,
  },
  inband_ipmi: true,
  smart: true,
  ignore: ["PSU3"],
};

function mockSettings(view: object = VIEW) {
  const sent: { body: unknown; ifMatch: string | null }[] = [];
  server.use(
    http.get(apiUrl("/nodes/:key/hardware-settings"), () => HttpResponse.json(view)),
    http.put(apiUrl("/nodes/:key/hardware-settings"), async ({ request }) => {
      const body = await request.json();
      sent.push({ body, ifMatch: request.headers.get("If-Match") });
      return HttpResponse.json({ ...(view as object), revision: 8 });
    }),
  );
  return sent;
}

function open() {
  mockLists({ node: [NODE] });
  const onClose = vi.fn();
  const r = renderPage(<BmcDialog node={NODE} onClose={onClose} />);
  return { ...r, onClose };
}

it("keeps the saved password when the field is empty and saves with If-Match", async () => {
  const sent = mockSettings();
  const { onClose, baseElement } = open();
  const dialog = await screen.findByRole("dialog", { name: "BMC settings for node-a" });
  const password = await within(dialog).findByLabelText("Password");
  expect(password).toHaveAttribute("placeholder", "Saved — type only to change");
  expect(password).toHaveValue("");
  expect(within(dialog).getByLabelText("BMC URL")).toHaveValue("https://10.0.9.11");
  // 무시 목록은 칩
  const ignored = within(dialog).getByRole("list", { name: "Ignored parts" });
  expect(within(ignored).getByText("PSU3")).toBeInTheDocument();
  await expectNoAxeViolations(baseElement);
  // 바꾼 것이 없으면 저장을 막는다.
  expect(within(dialog).getByRole("button", { name: "Save" })).toBeDisabled();
  await userEvent.type(
    within(dialog).getByRole("textbox", { name: "Ignored parts" }),
    "Fan9{Enter}",
  );
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(sent).toEqual([
    {
      ifMatch: "7",
      body: {
        bmc: { kind: "redfish", url: "https://10.0.9.11", user: "monitor", insecure: true },
        inband_ipmi: true,
        smart: true,
        ignore: ["PSU3", "Fan9"],
      },
    },
  ]);
});

it("asks for the password again when the BMC target changes", async () => {
  const sent = mockSettings();
  const { onClose } = open();
  const dialog = await screen.findByRole("dialog", { name: "BMC settings for node-a" });
  const password = await within(dialog).findByLabelText("Password");
  // 사용자를 바꾸면 저장된 비밀번호를 쓰지 않는다 — "저장됨" 안내가 사라지고 비밀번호를 받는다.
  await userEvent.clear(within(dialog).getByLabelText("User"));
  await userEvent.type(within(dialog).getByLabelText("User"), "reader");
  expect(password).not.toHaveAttribute("placeholder");
  expect(within(dialog).queryByText("Leave empty to keep the saved password.")).toBeNull();
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(
    await within(dialog).findByText("The connection target changed — enter the password again."),
  ).toBeInTheDocument();
  expect(password).toHaveAttribute("aria-invalid", "true");
  expect(sent).toEqual([]);
  // 되돌리면 다시 "저장됨"
  await userEvent.clear(within(dialog).getByLabelText("User"));
  await userEvent.type(within(dialog).getByLabelText("User"), "monitor");
  expect(password).toHaveAttribute("placeholder", "Saved — type only to change");
  await userEvent.clear(within(dialog).getByLabelText("User"));
  await userEvent.type(within(dialog).getByLabelText("User"), "reader");
  await userEvent.type(password, "n3w");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(sent[0]!.body).toMatchObject({
    bmc: { kind: "redfish", user: "reader", password: "n3w" },
  });
});

it("shows the server's reason when it still wants the password", async () => {
  mockSettings();
  server.use(
    http.put(apiUrl("/nodes/:key/hardware-settings"), () =>
      HttpResponse.json(
        {
          code: "invalid_request",
          message: "bmc: password must be given again when the address, port or user changes",
        },
        { status: 400 },
      ),
    ),
  );
  open();
  const dialog = await screen.findByRole("dialog", { name: "BMC settings for node-a" });
  await within(dialog).findByLabelText("Password");
  await userEvent.click(within(dialog).getByLabelText("Do not verify the BMC certificate"));
  await userEvent.type(within(dialog).getByLabelText("Password"), "x");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await within(dialog).findByText(/password must be given again/)).toBeInTheDocument();
});

it("sends a typed password and checks the IPMI fields", async () => {
  const sent = mockSettings({ node: "node-a", inband_ipmi: true, smart: true, ignore: [] });
  open();
  const dialog = await screen.findByRole("dialog", { name: "BMC settings for node-a" });
  const method = await within(dialog).findByLabelText("Connection");
  expect(method).toHaveValue("none");
  await userEvent.selectOptions(method, "ipmi");
  expect(within(dialog).getByLabelText("Password")).not.toHaveAttribute("placeholder");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  // 주소·사용자 없음
  expect(within(dialog).getAllByText("Enter a value.").length).toBeGreaterThanOrEqual(2);
  expect(sent).toEqual([]);
  await userEvent.type(within(dialog).getByLabelText("BMC address"), "10.0.9.12");
  await userEvent.type(within(dialog).getByLabelText("User"), "monitor");
  await userEvent.type(within(dialog).getByLabelText("Password"), "s3cret");
  await userEvent.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() => expect(sent).toHaveLength(1));
  // 둔 적이 없으면(리비전 없음) If-Match 없이
  expect(sent[0]).toEqual({
    ifMatch: null,
    body: {
      bmc: {
        kind: "ipmi",
        address: "10.0.9.12",
        port: 623,
        user: "monitor",
        password: "s3cret",
        lanplus: true,
      },
      inband_ipmi: true,
      smart: true,
      ignore: [],
    },
  });
});

it("warns that fencing settings read sensors with a power account", async () => {
  mockSettings({
    node: "node-a",
    revision: 2,
    bmc: { kind: "from_fence", method: "ipmi" },
    inband_ipmi: true,
    smart: true,
    ignore: [],
  });
  const { baseElement } = open();
  const dialog = await screen.findByRole("dialog", { name: "BMC settings for node-a" });
  const note = await within(dialog).findByRole("note");
  expect(note).toHaveTextContent(
    "Sensors are read with an account that can switch power — a read-only account is recommended.",
  );
  expect(note).toHaveTextContent("Uses the fencing IPMI method.");
  expect(within(dialog).queryByLabelText("Password")).not.toBeInTheDocument();
  await expectNoAxeViolations(baseElement);
});

it("tests the saved connection and shows the result or a plain reason", async () => {
  mockSettings();
  let fail = false;
  server.use(
    http.post(apiUrl("/nodes/:key/hardware-settings/test"), () =>
      fail
        ? HttpResponse.json(
            { code: "bmc_test_failed", message: "node did not answer" },
            { status: 502 },
          )
        : HttpResponse.json({
            node: "node-a",
            kind: "redfish",
            reachable: true,
            health: "warning",
            power: "On",
          }),
    ),
  );
  open();
  const dialog = await screen.findByRole("dialog", { name: "BMC settings for node-a" });
  await userEvent.click(await within(dialog).findByRole("button", { name: "Test connection" }));
  const result = await within(dialog).findByRole("status", { name: "Connection test result" });
  expect(result).toHaveTextContent("Reachable");
  expect(result).toHaveTextContent("Read by node-a.");
  expect(result).toHaveTextContent("OverallWarning");
  expect(result).toHaveTextContent("Power On");
  fail = true;
  await userEvent.click(within(dialog).getByRole("button", { name: "Test connection" }));
  expect(await within(dialog).findByRole("alert")).toHaveTextContent(
    "The node did not answer: node did not answer",
  );
  // 고치면 저장한 뒤에만 시험한다.
  await userEvent.type(within(dialog).getByLabelText("User"), "x");
  expect(within(dialog).getByRole("button", { name: "Test connection" })).toBeDisabled();
});

it("removes the settings with If-Match", async () => {
  mockSettings();
  const removed: (string | null)[] = [];
  server.use(
    http.delete(apiUrl("/nodes/:key/hardware-settings"), ({ request }) => {
      removed.push(request.headers.get("If-Match"));
      return new HttpResponse(null, { status: 204 });
    }),
  );
  const { onClose } = open();
  const dialog = await screen.findByRole("dialog", { name: "BMC settings for node-a" });
  await userEvent.click(await within(dialog).findByRole("button", { name: "Remove settings" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(removed).toEqual(["7"]);
});

it("builds the body from the form without an empty password", () => {
  const form = formOf(VIEW as never);
  expect(specOf(form).bmc).not.toHaveProperty("password");
  expect(specOf({ ...form, password: "pw" }).bmc).toHaveProperty("password", "pw");
  expect(specOf({ ...form, method: "none" })).not.toHaveProperty("bmc");
});

it("keeps the power settings it does not edit", () => {
  const power = { source: "rapl", rapl_overhead_w: 60 };
  expect(specOf(formOf({ ...VIEW, power } as never)).power).toEqual(power);
  expect(specOf(formOf(VIEW as never))).not.toHaveProperty("power");
});
