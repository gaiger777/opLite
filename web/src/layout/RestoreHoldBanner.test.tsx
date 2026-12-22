import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { RestoreHoldBanner } from "@/layout/RestoreHoldBanner";
import { ADMIN, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const HOLD = {
  file: "20261222T023000Z.osb",
  created_at: 1_766_370_600,
  restored_at: 1_766_400_000,
  as_node: "node-b",
};

function cluster(hold: typeof HOLD | null) {
  return {
    name: "lab",
    ca_fingerprint: "x",
    node: "n1",
    members: [],
    ...(hold && { restore_hold: hold }),
  };
}

it("shows the restore hold and lifts it after the confirm", async () => {
  let held = true;
  let confirmed = 0;
  server.use(
    http.get(apiUrl("/cluster"), () => HttpResponse.json(cluster(held ? HOLD : null))),
    http.post(apiUrl("/cluster/restore-confirm"), () => {
      confirmed += 1;
      held = false;
      return new HttpResponse(null, { status: 204 });
    }),
  );
  renderPage(<RestoreHoldBanner />);
  const banner = (await screen.findByText(/restored from a backup/)).closest("[data-restore-hold]");
  expect(banner).not.toBeNull();
  await userEvent.click(screen.getByRole("button", { name: "Confirm restore" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByText(/20261222T023000Z\.osb/)).toBeInTheDocument();
  // 새 하드웨어로 맡은 노드가 있으면 펜싱·PDU 설정을 확인하라는 줄
  expect(within(dialog).getByText(/node-b.*fencing and PDU/)).toBeInTheDocument();
  await userEvent.click(within(dialog).getByRole("button", { name: "Confirm restore" }));
  expect(confirmed).toBe(1);
  await vi.waitFor(() => expect(document.querySelector("[data-restore-hold]")).toBeNull());
});

it("counts the VMs found running on another node", async () => {
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json(cluster({ ...HOLD, running_on: { vm1: "n2", vm2: "n3" } } as never)),
    ),
  );
  renderPage(<RestoreHoldBanner />);
  await userEvent.click(await screen.findByRole("button", { name: "Confirm restore" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).getByText(/2 VMs run on a different node/)).toBeInTheDocument();
});

it("has no new-hardware line without a taken-over node", async () => {
  server.use(
    http.get(apiUrl("/cluster"), () =>
      HttpResponse.json(cluster({ ...HOLD, as_node: undefined } as never)),
    ),
  );
  renderPage(<RestoreHoldBanner />);
  await userEvent.click(await screen.findByRole("button", { name: "Confirm restore" }));
  const dialog = await screen.findByRole("alertdialog");
  expect(within(dialog).queryByText(/fencing and PDU/)).toBeNull();
});

it("shows the banner without the confirm button to non-admins", async () => {
  server.use(http.get(apiUrl("/cluster"), () => HttpResponse.json(cluster(HOLD))));
  renderPage(<RestoreHoldBanner />, { as: { ...ADMIN, role: "operator" } });
  expect(await screen.findByText(/restored from a backup/)).toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Confirm restore" })).toBeNull();
});

it("has no banner without a restore hold", async () => {
  let asked = false;
  server.use(
    http.get(apiUrl("/cluster"), () => {
      asked = true;
      return HttpResponse.json(cluster(null));
    }),
  );
  renderPage(<RestoreHoldBanner />);
  await vi.waitFor(() => expect(asked).toBe(true));
  expect(document.querySelector("[data-restore-hold]")).toBeNull();
});
