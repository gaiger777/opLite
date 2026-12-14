import type { Node } from "@/api/types";
import { NODE, vm } from "@/test/fixtures";
import {
  confidentialConflicts,
  confidentialFields,
  isConfidential,
  readyTechs,
  shortHex,
  techLabel,
} from "@/vms/confidential";
import { emptyForm, type VmFormValues } from "@/vms/form";

type Cvm = NonNullable<Node["status"]["confidential"]>;

function node(id: string, confidential: Cvm | undefined, witness = false): Node {
  return {
    ...NODE,
    id,
    name: id,
    spec: { ...NODE.spec, witness },
    status: { ...NODE.status, confidential },
  };
}

const SNP: Cvm = { sev_snp: { state: "ready" }, tdx: { state: "unsupported" } };
const TDX: Cvm = { sev_snp: { state: "unsupported" }, tdx: { state: "ready", qgs: true } };

it("names the technologies like the server", () => {
  expect(techLabel("sev-snp")).toBe("SEV-SNP");
  expect(techLabel("tdx")).toBe("TDX");
});

it("offers a technology only when a non-witness node has it ready", () => {
  expect(readyTechs(undefined)).toEqual([]);
  expect(readyTechs([node("a", undefined)])).toEqual([]);
  expect(readyTechs([node("a", SNP)])).toEqual(["sev-snp"]);
  expect(readyTechs([node("a", SNP), node("b", TDX)])).toEqual(["sev-snp", "tdx"]);
  expect(readyTechs([node("w", TDX, true)])).toEqual([]);
  expect(
    readyTechs([node("a", { sev_snp: { state: "disabled", reason: "x" }, tdx: TDX.sev_snp })]),
  ).toEqual([]);
});

it("knows a confidential VM by its spec or its status", () => {
  expect(isConfidential(vm("a", "running"))).toBe(false);
  const spec = vm("b", "stopped");
  expect(isConfidential({ ...spec, spec: { ...spec.spec, confidential: "tdx" } })).toBe(true);
  const status = vm("c", "running");
  expect(
    isConfidential({
      ...status,
      status: {
        ...status.status,
        confidential: {
          tech: "sev-snp",
          node: "n1",
          started_at: 1,
          measurement: "",
          host_data: "",
          firmware_sha256: "",
          vcpus: 2,
        },
      },
    }),
  ).toBe(true);
});

// 서버 `VmSpec::confidential_conflicts`와 같은 이름·차례
it("lists the conflicting fields in the server's order and fixes them", () => {
  const plain: VmFormValues = { ...emptyForm("q35"), cores: "2", memory: "2048" };
  expect(confidentialConflicts(plain)).toEqual([]);
  expect(confidentialConflicts({ ...plain, machine: "" })).toEqual([]);
  const bad: VmFormValues = {
    ...plain,
    machine: "virt",
    firmware: "bios",
    secureBoot: true,
    tpm: true,
    maxMemory: "4096",
    maxVcpus: "4",
    model: "cluster",
    numa: { ...plain.numa, hugepages: "2M", memory: "strict" },
  };
  expect(confidentialConflicts(bad, true)).toEqual([
    "machine",
    "firmware",
    "secure_boot",
    "tpm",
    "gpus",
    "hugepages",
    "max_memory_mib",
    "max_vcpus",
    "cpu",
    "numa_memory",
  ]);
  // 상한이 켤 때 값과 같으면 통과, 플래그만 있어도 `cpu`
  expect(confidentialConflicts({ ...plain, maxMemory: "2048", maxVcpus: "2" })).toEqual([]);
  expect(confidentialConflicts({ ...plain, cpuFlags: ["+aes"] })).toEqual(["cpu"]);
  const fixed = { ...bad, ...confidentialFields(bad, "sev-snp") };
  expect(fixed.confidential).toBe("sev-snp");
  expect(confidentialConflicts(fixed)).toEqual([]);
});

it("shortens long hex values", () => {
  expect(shortHex("ab")).toBe("ab");
  expect(shortHex("0123456789abcdef".repeat(6))).toBe("01234567…89abcdef");
});
