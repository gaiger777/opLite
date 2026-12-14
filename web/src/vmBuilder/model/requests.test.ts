import type { Node } from "@/api/types";
import { builderCtx, CEPH, LOCAL, NODE_A, NODE_ARM, NODE_B, TEMPLATE } from "@/test/builder";
import { pool, poolState } from "@/test/fixtures";
import { drop } from "@/vmBuilder/model/drop";
import { parts } from "@/vmBuilder/model/parts";
import { cliPlan } from "@/vmBuilder/model/cli";
import {
  checkBody,
  encryptionRequest,
  jsonText,
  masked,
  requestPath,
  requests,
  zoneRule,
} from "@/vmBuilder/model/requests";
import { type BuilderState, initialState, setName } from "@/vmBuilder/model/state";
import { PASSWORD_MASK } from "@/vms/cloudInit";
import { toSpec } from "@/vms/form";

const ctx = builderCtx();

function build(steps: [string, string][], from = initialState("q35")): BuilderState {
  return steps.reduce((s, [id, at]) => {
    const p = parts(s, ctx).find((x) => x.id === id)!;
    const next = drop(s, p, at, ctx);
    expect(next, `${id} on ${at}`).not.toBe(s);
    return next;
  }, from);
}
const GIB = 1024 ** 3;

it("creates new volumes, then the VM with the form's spec", () => {
  const s = setName(
    build([
      ["size:m", "compute"],
      ["pool:ceph", "disks"],
      ["volume:spare", "disks"],
      ["pool:local", "disks"],
      ["network:lan", "nics"],
    ]),
    "web",
  );
  const reqs = requests(s, ctx);
  expect(reqs.map((r) => `${r.method} ${requestPath(r)}`)).toEqual([
    "POST /api/v1/volumes",
    "POST /api/v1/volumes",
    "POST /api/v1/vms",
  ]);
  expect(reqs[0]!.body).toEqual({
    name: "web-disk0",
    spec: { pool: "ceph", size_bytes: 20 * GIB, format: "qcow2" },
  });
  expect(reqs[1]!.body).toMatchObject({ name: "web-disk2", spec: { pool: "local" } });
  // 만들기와 같은 `toSpec` — 켠 채로 만든다(폼의 처음 값).
  expect(reqs[2]!.body).toEqual({ name: "web", spec: toSpec(s.values, "running", [false]) });
  expect(reqs[2]!.body).toMatchObject({
    spec: {
      cpu: { sockets: 1, cores: 2, model: "host" },
      memory_mib: 4096,
      machine: "q35",
      disks: [
        { volume: "web-disk0", bus: "virtio-blk", boot_order: null },
        { volume: "spare", bus: "virtio-blk", boot_order: null },
        { volume: "web-disk2", bus: "virtio-blk", boot_order: null },
      ],
      nics: [{ network: "lan", model: "virtio", mac: null }],
      power: "running",
    },
  });
});

it("creates shared LVM disks in the server's default format (qcow2 once every node knows it)", () => {
  // 계획 91: 서버 `default_pool_format`·CLI와 같다 — 모든 노드가 `lvm-shared-qcow2`를 알면 qcow2, 아니면 raw
  const san = pool("san", { backend: { kind: "lvm-shared", vg: "san" } });
  const withSan = (features: (n: Node) => string[]) =>
    builderCtx({
      pools: [CEPH, LOCAL, san],
      nodes: [NODE_A, NODE_B, NODE_ARM].map((n) => ({
        ...n,
        status: {
          ...n.status,
          features: features(n),
          pools: { ...n.status.pools, san: poolState("san") },
        },
      })),
    });
  const all = withSan((n) => [...(n.status.features ?? []), "lvm-shared-qcow2"]);
  const mixed = withSan((n) =>
    n.id === NODE_B.id
      ? (n.status.features ?? [])
      : [...(n.status.features ?? []), "lvm-shared-qcow2"],
  );
  for (const [world, format] of [
    [all, "qcow2"],
    [mixed, "raw"],
  ] as const) {
    const p = parts(initialState("q35"), world).find((x) => x.id === "pool:san")!;
    const s = setName(drop(initialState("q35"), p, "disks", world), "db");
    expect(JSON.stringify(requests(s, world)[0]!.body)).toBe(
      JSON.stringify({ name: "db-disk0", spec: { pool: "san", size_bytes: 20 * GIB, format } }),
    );
  }
});

it("creates the zone rule before the VM", () => {
  const s = setName(
    build([
      ["zone:b", "placement"],
      ["network:lan", "nics"],
    ]),
    "web",
  );
  expect(zoneRule(s)).toEqual({
    name: "web-zone",
    spec: { kind: "node-affinity", vms: ["web"], node_tag: "zone=b", enabled: true },
  });
  expect(zoneRule({ ...s, zone: { ...s.zone!, hard: false } })!.spec.kind).toBe(
    "soft-node-affinity",
  );
  expect(requests(s, ctx).map((r) => r.path)).toEqual(["/placement-rules", "/vms"]);
  expect(zoneRule(initialState("q35"))).toBeNull();
});

it("deploys a template with only the changed fields", () => {
  let s = setName(build([[`template:${TEMPLATE.id}`, "vm"]]), "web");
  expect(requests(s, ctx)).toEqual([
    {
      method: "POST",
      path: "/vms/{key}/clone",
      key: TEMPLATE.id,
      body: { name: "web", start: true },
    },
  ]);
  s = build(
    [
      ["size:l", "compute"],
      ["network:tenant", "nics.0"],
      ["node:n1", "placement"],
      ["cpu:x86-64-v3", "compute"],
      ["ci:user", "cloudInit"],
      ["zone:a", "placement"],
    ],
    s,
  );
  s = {
    ...s,
    base: { kind: "template", id: TEMPLATE.id, linked: true, pool: "" },
    values: {
      ...s.values,
      start: false,
      disks: [{ ...s.values.disks[0]!, sizeGib: "20.5" }],
      nics: [{ ...s.values.nics[0]!, ips: "10.10.0.7" }],
      cloudInit: { ...s.values.cloudInit, user: "ops", password: "secret" },
    },
  };
  const reqs = requests(s, ctx);
  expect(reqs.map((r) => r.path)).toEqual(["/placement-rules", "/vms/{key}/clone"]);
  expect(requestPath(reqs[1]!)).toBe(`/api/v1/vms/${TEMPLATE.id}/clone`);
  expect(reqs[1]!.body).toEqual({
    name: "web",
    linked: true,
    vcpus: 4,
    memory_mib: 8192,
    nics: ["tenant"],
    ips: [["10.10.0.7"]],
    disks: [Math.ceil((20.5 * GIB) / 1024 ** 2) * 1024 ** 2],
    cloud_init: { user: "ops", password: "secret" },
    cpu_model: "x86-64-v3",
  });
});

it("checks without the plain password and not for templates", () => {
  let s = setName(
    build([
      ["pool:ceph", "disks"],
      ["zone:a", "placement"],
      ["ci:password", "cloudInit"],
    ]),
    "web",
  );
  s = { ...s, values: { ...s.values, cloudInit: { ...s.values.cloudInit, password: "secret" } } };
  const body = checkBody(s, ctx)!;
  expect(body.name).toBe("web");
  expect(body.labels).toEqual({});
  expect(body.volumes?.map((v) => v.name)).toEqual(["web-disk0"]);
  expect(body.rules?.map((r) => r.name)).toEqual(["web-zone"]);
  expect(JSON.stringify(body)).not.toContain("secret");
  expect(body.spec.cloud_init).toBeDefined();
  expect(checkBody(build([[`template:${TEMPLATE.id}`, "vm"]]), ctx)).toBeNull();
  // 이 화면이 이미 만든 규칙은 "만들 규칙"이 아니다(보내면 서버가 name_taken).
  expect(checkBody(s, ctx, (r) => r.name === "web-zone")!.rules).toEqual([]);
});

it("masks the cloud-init password in the JSON preview", () => {
  let s = setName(build([["ci:password", "cloudInit"]]), "web");
  s = { ...s, values: { ...s.values, cloudInit: { ...s.values.cloudInit, password: "hunter2" } } };
  const reqs = requests(s, ctx);
  const text = jsonText(reqs, "masked!");
  expect(text).not.toContain("hunter2");
  expect(text).toContain(`"password": "${PASSWORD_MASK}"`);
  expect(text.split("\n")[0]).toBe("# masked!");
  expect(text).toContain('# POST /api/v1/vms\n{\n  "name": "web",');
  // 원래 요청(만들기)은 그대로다.
  expect(JSON.stringify(reqs)).toContain("hunter2");
  const plain = requests(setName(initialState("q35"), "web"), ctx);
  expect(jsonText(plain, "masked!").startsWith("# POST")).toBe(true);
  expect(masked(plain[0]!).masked).toBe(false);
});

// 계획 103: 암호화 칸이 켜지면 새 디스크는 암호화 볼륨, VM은 암호화 VM(기본 공급자는 `{}`), CLI는 `--encrypt[=P]`.
// 템플릿 바탕은 원본을 따르므로 싣지 않는다.
it("asks for encrypted volumes and an encrypted VM when the encryption slot is on", () => {
  const base = setName(build([["pool:ceph", "disks"]]), "web");
  expect(encryptionRequest(base)).toBeUndefined();
  const s: BuilderState = { ...base, encryption: { provider: "" } };
  const reqs = requests(s, ctx);
  expect(reqs[0]!.body).toMatchObject({ spec: { pool: "ceph", encryption: {} } });
  expect(reqs.at(-1)!.body).toMatchObject({ spec: { encryption: {} } });
  expect(checkBody(s, ctx)).toMatchObject({
    spec: { encryption: {} },
    volumes: [{ spec: { encryption: {} } }],
  });
  const kms: BuilderState = { ...base, encryption: { provider: "kms" } };
  expect(requests(kms, ctx).at(-1)!.body).toMatchObject({
    spec: { encryption: { provider: "kms" } },
  });
  const plan = cliPlan(kms, ctx);
  expect(plan.commands[0]).toContain("--encrypt=kms");
  expect(plan.commands.at(-1)).toContain("--encrypt=kms");
  expect(cliPlan(s, ctx).commands.at(-1)).toContain("--encrypt");
  const template: BuilderState = {
    ...s,
    base: { kind: "template", id: TEMPLATE.id, linked: null, pool: "" },
  };
  expect(encryptionRequest(template)).toBeUndefined();
});

// 계획 104: 강화 스위치가 채운 상태는 강화 VM 본문(UEFI·Secure Boot·TPM·암호화 요청)과 `--hardened`가 된다.
it("asks for a hardened VM with every required field", () => {
  const base = setName(build([["pool:ceph", "disks"]]), "web");
  const s: BuilderState = {
    ...base,
    values: { ...base.values, hardened: true, firmware: "uefi", tpm: true, secureBoot: true },
    encryption: { provider: "" },
  };
  expect(checkBody(s, ctx)).toMatchObject({
    spec: { hardened: true, firmware: "uefi", tpm: true, secure_boot: true, encryption: {} },
  });
  expect(cliPlan(s, ctx).commands.at(-1)).toContain("--hardened");
  expect(cliPlan(base, ctx).commands.at(-1)).not.toContain("--hardened");
});

// 계획 106: 기밀 VM은 본문의 `confidential`과 `--confidential <기술>`이 된다(끄면 둘 다 없음).
it("asks for a confidential VM in the body and the CLI", () => {
  const base = setName(build([["pool:ceph", "disks"]]), "web");
  const s: BuilderState = { ...base, values: { ...base.values, confidential: "tdx" } };
  expect(checkBody(s, ctx)).toMatchObject({ spec: { confidential: "tdx" } });
  const cmd = cliPlan(s, ctx).commands.at(-1)!;
  expect(cmd[cmd.indexOf("--confidential") + 1]).toBe("tdx");
  expect(checkBody(base, ctx)!.spec).not.toHaveProperty("confidential");
  expect(cliPlan(base, ctx).commands.at(-1)).not.toContain("--confidential");
});
