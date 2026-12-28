import { http, HttpResponse } from "msw";

import { vm } from "@/test/fixtures";
import { apiUrl, server } from "@/test/server";
import { fromVm } from "@/vms/form";
import { isConflict, updateVm } from "@/vms/form/submit";

it("sends the read revision as If-Match and reports a conflict", async () => {
  const web = vm("web", "stopped", { labels: { team: "a" } });
  const sent: { ifMatch: string | null; body: unknown }[] = [];
  server.use(
    http.put(apiUrl(`/vms/${web.id}`), async ({ request }) => {
      sent.push({ ifMatch: request.headers.get("If-Match"), body: await request.json() });
      return HttpResponse.json(
        { code: "revision_mismatch", message: "expected 1, found 2" },
        { status: 412 },
      );
    }),
  );
  const err: unknown = await updateVm(web, 1, fromVm(web)).catch((e: unknown) => e);
  expect(isConflict(err)).toBe(true);
  expect(isConflict(new Error("boom"))).toBe(false);
  expect(sent).toEqual([
    {
      ifMatch: "1",
      body: expect.objectContaining({ labels: { team: "a" }, spec: expect.anything() }),
    },
  ]);
});

it("returns the hotplug task id from the response header", async () => {
  const web = vm("web", "running");
  server.use(
    http.put(apiUrl(`/vms/${web.id}`), () =>
      HttpResponse.json(web, { headers: { "orbivisor-task": "t-hot" } }),
    ),
  );
  expect(await updateVm(web, 1, fromVm(web))).toBe("t-hot");
  server.use(http.put(apiUrl(`/vms/${web.id}`), () => HttpResponse.json(web)));
  expect(await updateVm(web, 1, fromVm(web))).toBeNull();
});

it("keeps a container a container", async () => {
  const ct = vm("ct", "stopped");
  ct.spec.container = { nesting: true };
  let body: { spec: { container?: object } } | undefined;
  server.use(
    http.put(apiUrl(`/vms/${ct.id}`), async ({ request }) => {
      body = (await request.json()) as typeof body;
      return HttpResponse.json(ct);
    }),
  );
  await updateVm(ct, 1, fromVm(ct));
  expect(body?.spec.container).toEqual({ nesting: true });
  await updateVm(ct, 1, { ...fromVm(ct), container: { nesting: false } });
  expect(body?.spec.container).toEqual({});
  ct.spec.container = { isolation: "vm" };
  await updateVm(ct, 1, fromVm(ct));
  expect(body?.spec.container).toEqual({ isolation: "vm" });
});

it("keeps what the form does not show", async () => {
  const web = vm("web", "stopped");
  web.spec.gpus = [{ pool: "a100" }] as unknown as typeof web.spec.gpus;
  web.spec.scsi_controller = true;
  web.spec.placement = { pinned: true, node_group: "gpu", mode: "soft" };
  web.spec.cloud_init = { user: "demo", instance_id: "vm" } as typeof web.spec.cloud_init;
  web.spec.disks = [
    { volume: "root", bus: "virtio-blk", boot_order: 1, serial: "S1", read_only: true },
    { volume: "data", bus: "scsi", boot_order: null, serial: "S2" },
  ];
  let spec: typeof web.spec | undefined;
  server.use(
    http.put(apiUrl(`/vms/${web.id}`), async ({ request }) => {
      spec = ((await request.json()) as { spec: typeof web.spec }).spec;
      return HttpResponse.json(web);
    }),
  );
  const values = fromVm(web);
  await updateVm(web, 1, { ...values, memory: "4096", disks: values.disks.slice(0, 1) });
  expect(spec?.memory_mib).toBe(4096);
  expect(spec?.gpus).toEqual(web.spec.gpus);
  expect(spec?.scsi_controller).toBe(true);
  expect(spec?.placement).toEqual(web.spec.placement);
  expect(spec?.cloud_init).toEqual(web.spec.cloud_init);
  expect(spec?.disks).toEqual([web.spec.disks[0]]);
  // 고정을 풀면 노드 그룹만 남고, 폼에서 지운 것은 되살아나지 않는다.
  await updateVm(web, 1, {
    ...values,
    pinned: false,
    cloudInit: { ...values.cloudInit, enabled: false },
  });
  expect(spec?.placement).toEqual({ node_group: "gpu", mode: "soft" });
  expect(spec).not.toHaveProperty("cloud_init");
});
