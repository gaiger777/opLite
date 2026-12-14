// 계획 106: VM 고치기 보안 카드의 기밀 VM 고르기 — 실행 중이면 잠금과 까닭, GPU VM은 GPU를 먼저 빼라, 강화 VM이 기밀을 끄면
// TPM·Secure Boot를 다시 채운다.
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import type { Node } from "@/api/types";
import { NODE } from "@/test/fixtures";
import { renderPage } from "@/test/render";
import { CONFIDENTIAL_VM } from "@/vms/confidential";
import { emptyForm, type VmFormValues } from "@/vms/form";
import { SecuritySection } from "@/vms/form/FirmwareSection";

const CVM_NODE: Node = {
  ...NODE,
  status: {
    ...NODE.status,
    arch: "x86_64",
    firmware_caps: { tpm: true, secure_boot: true },
    features: [CONFIDENTIAL_VM, "hardened-vm"],
    confidential: { sev_snp: { state: "ready" }, tdx: { state: "unsupported" } },
  },
};

function Harness({
  initial,
  stopped = true,
  gpus = false,
  seen,
}: {
  initial: Partial<VmFormValues>;
  stopped?: boolean;
  gpus?: boolean;
  seen: Partial<VmFormValues>[];
}) {
  const [values, setValues] = useState<VmFormValues>({ ...emptyForm("q35"), ...initial });
  return (
    <SecuritySection
      values={values}
      errors={{}}
      onChange={(patch) => {
        seen.push(patch);
        setValues((v) => ({ ...v, ...patch }));
      }}
      nodes={[CVM_NODE]}
      stopped={stopped}
      firmwareNode={null}
      live={!stopped}
      hardened={{ encrypted: true, ready: true }}
      gpus={gpus}
    />
  );
}

it("locks the choice of a running VM and says why", async () => {
  renderPage(<Harness initial={{ confidential: "sev-snp" }} stopped={false} seen={[]} />);
  const select = await screen.findByLabelText("Confidential VM");
  expect(select).toHaveValue("sev-snp");
  expect(select).toBeDisabled();
  expect(screen.getByText("Stop the VM to change this.")).toBeInTheDocument();
});

it("asks to remove the GPUs of a GPU VM first", async () => {
  renderPage(<Harness initial={{}} gpus seen={[]} />);
  expect(await screen.findByLabelText("Confidential VM")).toBeDisabled();
  expect(
    screen.getByText("Remove the GPUs first: a confidential VM cannot use GPUs."),
  ).toBeInTheDocument();
});

it("fills TPM and Secure Boot again when a hardened VM stops being confidential", async () => {
  const seen: Partial<VmFormValues>[] = [];
  renderPage(<Harness initial={{ hardened: true, tpm: true, secureBoot: true }} seen={seen} />);
  const user = userEvent.setup();
  await user.selectOptions(await screen.findByLabelText("Confidential VM"), "sev-snp");
  expect(screen.getByRole("switch", { name: "TPM 2.0" })).not.toBeChecked();
  expect(
    screen.getByText("Changed for the confidential VM: Secure Boot, TPM."),
  ).toBeInTheDocument();
  // 강화 스위치는 켜진 채(기밀 VM에는 TPM·Secure Boot를 요구하지 않음)
  expect(screen.getByRole("switch", { name: "Hardened VM" })).toBeChecked();
  await user.selectOptions(screen.getByLabelText("Confidential VM"), "");
  expect(seen.at(-1)).toMatchObject({ confidential: "", tpm: true, secureBoot: true });
  expect(screen.getByRole("switch", { name: "TPM 2.0" })).toBeChecked();
});
