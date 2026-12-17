import { builderCtx } from "@/test/builder";
import {
  batchBody,
  type BatchOptions,
  checkBatchBody,
  defaultPad,
  defaultPattern,
  expandNames,
  lanNics,
  missingNames,
} from "@/vmBuilder/model/batch";
import { drop } from "@/vmBuilder/model/drop";
import { parts } from "@/vmBuilder/model/parts";
import { type BuilderState, initialState, setName } from "@/vmBuilder/model/state";

const ctx = builderCtx();

function build(steps: [string, string][]): BuilderState {
  return steps.reduce((s, [id, at]) => {
    const p = parts(s, ctx).find((x) => x.id === id)!;
    return drop(s, p, at, ctx);
  }, initialState("q35"));
}

const OPTS: BatchOptions = {
  count: 3,
  pattern: "web-{n}",
  first: 1,
  pad: null,
  spread: true,
  statics: [],
};

it("expands the name pattern", () => {
  expect(defaultPattern("web")).toBe("web-{n}");
  expect(defaultPattern("db-{n}-a")).toBe("db-{n}-a");
  expect(defaultPattern("")).toBe("vm-{n}");
  expect(defaultPad(1, 10)).toBe(2);
  expect(expandNames(OPTS)).toEqual(["web-1", "web-2", "web-3"]);
  expect(expandNames({ ...OPTS, first: 9, pad: 3 })).toEqual(["web-009", "web-010", "web-011"]);
  expect(expandNames({ ...OPTS, pattern: "web" })).toEqual([]);
  expect(expandNames({ ...OPTS, pattern: "{n}-{n}" })).toEqual([]);
  expect(expandNames({ ...OPTS, count: 101 })).toEqual([]);
});

it("turns the single-VM requests into one batch body", () => {
  const s = setName(
    build([
      ["size:m", "compute"],
      ["pool:ceph", "disks"],
      ["network:lan", "nics"],
      ["network:tenant", "nics"],
    ]),
    "web",
  );
  expect(lanNics(s, ctx)).toEqual([true, false]);
  const body = batchBody(s, ctx, {
    ...OPTS,
    statics: [{ start: " 192.168.0.150 ", prefix: "24", gateway: "192.168.0.1" }, null],
  })!;
  expect(body.names).toEqual(["web-1", "web-2", "web-3"]);
  expect(body.spread).toBe(true);
  expect(body.volumes).toEqual([
    expect.objectContaining({
      name: "{name}-disk0",
      spec: expect.objectContaining({ pool: "ceph" }),
    }),
  ]);
  expect(body.spec.disks?.[0]?.volume).toBe("{name}-disk0");
  expect(body.static_ips).toEqual([{ start: "192.168.0.150", prefix: 24, gateway: "192.168.0.1" }]);
  // DHCP만이면 고정 범위를 보내지 않는다. 다시 만들기는 준 이름만.
  const dhcp = batchBody(s, ctx, OPTS, ["web-2"])!;
  expect(dhcp.static_ips).toBeUndefined();
  expect(dhcp.names).toEqual(["web-2"]);
});

it("does not send the password with the preview", () => {
  const s = setName(build([["size:m", "compute"]]), "web");
  const body = batchBody(s, ctx, OPTS)!;
  const withPassword = {
    ...body,
    spec: { ...body.spec, cloud_init: { user: "ops", password: "secret-1" } },
  };
  expect(checkBatchBody(withPassword).spec.cloud_init).toEqual({ user: "ops" });
});

it("finds the VMs still missing", () => {
  expect(missingNames(["taken", "web-2"], ctx)).toEqual(["web-2"]);
});
