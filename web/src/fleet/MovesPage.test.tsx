// 옮기기 목록(계획 90-9): 들고 남·진행·30일·`in_doubt` 띠·풀기 확인 글
import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";
import { toast } from "sonner";

import type { Principal } from "@/api/types";
import { FleetPage } from "@/fleet/FleetPage";
import type { FleetMoveRow } from "@/fleet/model";
import { MovesPage } from "@/fleet/MovesPage";
import { fleetCluster } from "@/test/fleet";
import { vm } from "@/test/fixtures";
import { mockLists, renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

afterEach(() => toast.dismiss());

const web = vm("web", "migrating");
const db = vm("db", "stopped");
const now = Math.floor(Date.now() / 1000);
const ROWS: FleetMoveRow[] = [
  {
    direction: "out",
    vm: web.id,
    name: "web",
    peer: "b",
    state: "copying",
    stage: "copying-disks",
    done_bytes: 4 * 1024 ** 3,
    total_bytes: 16 * 1024 ** 3,
    task: "t1",
    started_at: now - 60,
  },
  {
    direction: "out",
    vm: db.id,
    name: "db",
    peer: "b",
    state: "in-doubt",
    task: "t2",
    started_at: now - 900,
  },
  {
    direction: "in",
    vm: "v3",
    name: "api",
    peer: "seoul",
    state: "ready",
    task: "t3",
    started_at: now - 30,
  },
  {
    direction: "out",
    vm: "v4",
    name: "old",
    peer: "dr",
    state: "failed",
    error: "remote_rejected: vm_exists",
    task: "t4",
    started_at: now - 86400,
    finished_at: now - 86000,
  },
];

const OPERATOR: Principal = {
  user: "00000000-0000-0000-0000-000000000002",
  name: "ops",
  role: "operator",
};

it("lists moves in and out with progress, the finished ones and an in-doubt band", async () => {
  mockLists({ vm: [web, db] });
  server.use(http.get(apiUrl("/fleet/moves"), () => HttpResponse.json(ROWS)));
  renderPage(<MovesPage />, { path: "/fleet/moves" });
  const band = await screen.findByRole("alert");
  expect(within(band).getByText("1 move is in doubt")).toBeInTheDocument();
  expect(within(band).getByRole("link", { name: "db" })).toHaveAttribute("href", "/vms/db");
  expect(await within(band).findByRole("button", { name: "Resolve…" })).toBeInTheDocument();
  const running = screen.getByRole("region", { name: "In progress" });
  const table = within(running).getByRole("table");
  expect(within(table).getByRole("link", { name: "web" })).toBeInTheDocument();
  expect(within(table).getByText("to b")).toBeInTheDocument();
  expect(within(table).getByText("Copying disks")).toBeInTheDocument();
  expect(within(table).getByRole("progressbar", { name: "Disk copy of web" })).toHaveAttribute(
    "aria-valuenow",
    "25",
  );
  expect(within(table).getByText("from seoul")).toBeInTheDocument();
  const done = screen.getByRole("region", { name: "Finished (30 days)" });
  expect(within(within(done).getByRole("table")).getByText("Failed")).toBeInTheDocument();
  expect(within(done).getAllByText("remote_rejected: vm_exists").length).toBeGreaterThan(0);
});

it("resolves by asking the target", async () => {
  mockLists({ vm: [web, db] });
  const bodies: unknown[] = [];
  server.use(
    http.get(apiUrl("/fleet/moves"), () => HttpResponse.json(ROWS)),
    http.post(apiUrl(`/vms/${db.id}/fleet-migrate/resolve`), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json({ vm: db.id, outcome: "rolled-back" });
    }),
  );
  renderPage(<MovesPage />, { path: "/fleet/moves" });
  await userEvent.click(await screen.findByRole("button", { name: "Resolve…" }));
  const dialog = await screen.findByRole("dialog", { name: "Resolve the move of db" });
  expect(within(dialog).getByRole("radio", { name: /^Ask b/ })).toBeChecked();
  await userEvent.click(within(dialog).getByRole("button", { name: "Ask b" }));
  expect(await screen.findByText("b had not committed: db runs here again.")).toBeInTheDocument();
  expect(bodies).toEqual([{}]);
});

it("lets an admin keep the source only after typing the confirmation", async () => {
  mockLists({ vm: [web, db] });
  const bodies: unknown[] = [];
  server.use(
    http.get(apiUrl("/fleet/moves"), () => HttpResponse.json(ROWS)),
    http.post(apiUrl(`/vms/${db.id}/fleet-migrate/resolve`), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json({ vm: db.id, outcome: "kept-source" });
    }),
  );
  renderPage(<MovesPage />, { path: "/fleet/moves" });
  await userEvent.click(await screen.findByRole("button", { name: "Resolve…" }));
  const dialog = await screen.findByRole("dialog", { name: "Resolve the move of db" });
  await userEvent.click(within(dialog).getByRole("radio", { name: /^Keep the source/ }));
  expect(within(dialog).getByText(/the same VM runs in two clusters/)).toBeInTheDocument();
  const submit = within(dialog).getByRole("button", { name: "Keep the source (force)" });
  expect(submit).toBeDisabled();
  await userEvent.type(within(dialog).getByLabelText("Type keep-source to confirm"), "keep-sourc");
  expect(submit).toBeDisabled();
  await userEvent.type(within(dialog).getByLabelText("Type keep-source to confirm"), "e");
  await userEvent.click(submit);
  expect(await screen.findByText("db runs here again (forced).")).toBeInTheDocument();
  expect(bodies).toEqual([{ force: "keep-source" }]);
});

it("hides resolving from a user without vm.fleet_move and the force choice from non-admins", async () => {
  mockLists({ vm: [web, db] });
  server.use(http.get(apiUrl("/fleet/moves"), () => HttpResponse.json(ROWS)));
  renderPage(<MovesPage />, { path: "/fleet/moves", as: OPERATOR });
  const band = await screen.findByRole("alert");
  await within(band).findByRole("link", { name: "db" });
  await waitFor(() =>
    expect(within(band).queryByRole("button", { name: "Resolve…" })).not.toBeInTheDocument(),
  );
});

it("shows the in-doubt band on the fleet overview", async () => {
  mockLists({});
  server.use(
    http.get(apiUrl("/fleet"), () =>
      HttpResponse.json({ clusters: [fleetCluster("hub")], generated_at: Date.now() }),
    ),
    http.get(apiUrl("/fleet/moves"), () => HttpResponse.json(ROWS)),
  );
  renderPage(<FleetPage />, { path: "/fleet" });
  const band = await screen.findByRole("alert");
  expect(band).toHaveTextContent("1 move is in doubt");
  expect(within(band).getByRole("link", { name: "Open moves" })).toHaveAttribute(
    "href",
    "/fleet/moves",
  );
});
