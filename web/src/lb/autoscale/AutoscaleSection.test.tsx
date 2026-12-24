import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { http, HttpResponse } from "msw";

import { AutoscaleSection } from "@/lb/autoscale/AutoscaleSection";
import { loadAutoscaleStrings } from "@/lb/autoscale/strings";
import { expectNoAxeViolations } from "@/test/axe";
import { lbView, vm } from "@/test/fixtures";
import { renderPage } from "@/test/render";
import { apiUrl, server } from "@/test/server";

const WEB = vm("web", "running");
const API = vm("api", "running");
const MEMBERS = [WEB, API].map((v) => ({
  listener: "tcp/80",
  vm: v.id,
  vm_name: v.name,
  port: 80,
  health: "online",
}));
const SPEC = { network: "t1", listeners: [{ protocol: "tcp", port: 80 }] };
const ON = {
  enabled: true,
  source: WEB.id,
  max_clones: 5,
  scale_out: { cpu_percent: 90, minutes: 5 },
  scale_in: { percent: 50, minutes: 10 },
};

beforeAll(() => loadAutoscaleStrings());

function patches() {
  const bodies: unknown[] = [];
  server.use(
    http.patch(apiUrl("/load-balancers/:key"), async ({ request }) => {
      bodies.push(await request.json());
      return HttpResponse.json(lbView("front", SPEC));
    }),
  );
  return bodies;
}

test("turns autoscaling on with the default values", async () => {
  const user = userEvent.setup();
  const bodies = patches();
  const { container } = renderPage(
    <AutoscaleSection lb={lbView("front", SPEC, { members: MEMBERS })} writes />,
  );
  await user.click(await screen.findByRole("button", { name: "Turn on autoscaling" }));
  const dialog = await screen.findByRole("dialog");
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(await within(dialog).findByText("Choose a VM.")).toBeInTheDocument();
  expect(bodies).toEqual([]);
  await user.selectOptions(within(dialog).getByLabelText("VM to clone"), WEB.id);
  await expectNoAxeViolations(container);
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  await waitFor(() =>
    expect(bodies).toEqual([
      {
        autoscale: {
          enabled: true,
          source: WEB.id,
          max_clones: 3,
          scale_out: { cpu_percent: 90, minutes: 5 },
          scale_in: { percent: 50, minutes: 10 },
        },
      },
    ]),
  );
});

test("checks values like the server", async () => {
  const user = userEvent.setup();
  const bodies = patches();
  renderPage(
    <AutoscaleSection
      lb={lbView("front", { ...SPEC, autoscale: ON }, { members: MEMBERS })}
      writes
    />,
  );
  await user.click(await screen.findByRole("button", { name: "Settings" }));
  const dialog = await screen.findByRole("dialog");
  await user.click(within(dialog).getByRole("checkbox", { name: "Watch memory" }));
  const minutes = within(dialog).getAllByLabelText("Lasting for (min)");
  await user.clear(minutes[0]!);
  await user.type(minutes[0]!, "2");
  const idle = within(dialog).getByLabelText("Average (% or less)");
  await user.clear(idle);
  await user.type(idle, "90");
  await user.click(within(dialog).getByRole("button", { name: "Save" }));
  expect(
    await within(dialog).findByText("Enter 3 to 60 minutes when watching memory."),
  ).toBeInTheDocument();
  expect(
    within(dialog).getByText("Enter 1 or more, below the values for adding."),
  ).toBeInTheDocument();
  expect(bodies).toEqual([]);
});

test("shows clones, the reason one was kept and recent activity", async () => {
  const user = userEvent.setup();
  const bodies = patches();
  server.use(
    http.get(apiUrl("/metrics/vms"), () =>
      HttpResponse.json({
        vms: [WEB, API].map((v, i) => ({
          vm: v.id,
          name: v.name,
          usage: "ok",
          samples: [{ t: 1, cpu: i === 0 ? 90 : 95 }],
        })),
        total: 2,
        unreachable: [],
        unsupported: [],
      }),
    ),
  );
  const lb = lbView(
    "front",
    { ...SPEC, autoscale: ON },
    {
      members: MEMBERS,
      status: {
        autoscale: {
          clones: [
            { name: "web-as-3f9a", task: WEB.id, vm: API.id, phase: "in-service", since: 1 },
            {
              name: "web-as-81c0",
              task: API.id,
              phase: "held",
              since: 2,
              reason: "the VM has snapshots",
            },
          ],
          cooldown_until: 0,
          failures: 1,
          retry_at: 60,
          last_error: "no node has room",
          events: [
            { at: 1, kind: "scale-out", vm: "web-as-3f9a", detail: "CPU average 93%" },
            { at: 2, kind: "attached", vm: "web-as-3f9a", detail: "" },
          ],
        },
      },
    },
  );
  renderPage(<AutoscaleSection lb={lb} writes />);
  expect(await screen.findByText("2 of up to 5")).toBeInTheDocument();
  expect(await screen.findByText("93%")).toBeInTheDocument();
  expect(screen.getByText("In service")).toBeInTheDocument();
  expect(screen.getByText(/not deleted automatically.*the VM has snapshots/)).toBeInTheDocument();
  expect(screen.getByText(/no node has room/)).toBeInTheDocument();
  expect(screen.getByText("Adding web-as-3f9a (CPU average 93%)")).toBeInTheDocument();
  // 복제가 있으면 원본을 바꿀 수 없다.
  await user.click(screen.getByRole("button", { name: "Settings" }));
  expect(await screen.findByLabelText("VM to clone")).toBeDisabled();
  await user.click(screen.getByRole("button", { name: "Cancel" }));
  await user.click(screen.getByRole("button", { name: "Turn off" }));
  const confirm = await screen.findByRole("alertdialog");
  expect(within(confirm).getByText(/2 clone\(s\) are kept/)).toBeInTheDocument();
  await user.click(within(confirm).getByRole("button", { name: "Turn off" }));
  await waitFor(() => expect(bodies).toEqual([{ autoscale: null }]));
});

test("a reader sees no buttons", async () => {
  renderPage(<AutoscaleSection lb={lbView("front", SPEC, { members: MEMBERS })} writes={false} />);
  expect(await screen.findByText("Autoscaling")).toBeInTheDocument();
  expect(screen.queryByRole("button")).toBeNull();
});
