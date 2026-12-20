// 계획 139-2: NIC 허용 주소 칸 — 값이 있으면 경고 글, 그 네트워크의 `network.config`가 없으면 막는다(값은 보인다).
import { screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";

import { sdnNetwork } from "@/test/fixtures";
import { ADMIN, renderPage } from "@/test/render";
import { emptyForm, type NicRow, type VmFormValues } from "@/vms/form";
import { NicsSection } from "@/vms/form/NicsSection";

const NET = sdnNetwork("t", [{ cidr: "10.0.0.0/24" }]);

function Harness({ nic }: { nic: NicRow }) {
  const [values, setValues] = useState<VmFormValues>({ ...emptyForm("q35"), nics: [nic] });
  return (
    <NicsSection
      values={values}
      errors={{}}
      onChange={(patch) => setValues((v) => ({ ...v, ...patch }))}
      onRowsChange={(nics) => setValues((v) => ({ ...v, nics }))}
      networks={[NET]}
      securityGroups={[]}
      mode="free"
      saved={[]}
      boot={0}
    />
  );
}

const NIC: NicRow = { network: "t", model: "virtio", mac: "", securityGroups: [], ips: "" };

it("lets a network admin give allowed addresses and warns about them", async () => {
  renderPage(<Harness nic={NIC} />);
  const input = await screen.findByLabelText("Allowed addresses");
  expect(input).toBeEnabled();
  expect(screen.queryByText(/send from other addresses/)).not.toBeInTheDocument();
  await userEvent.type(input, "0.0.0.0/0");
  expect(screen.getByRole("status")).toHaveTextContent(
    "This interface can send from other addresses (for router and firewall VMs).",
  );
});

it("locks allowed addresses without network.config on the network", async () => {
  renderPage(<Harness nic={{ ...NIC, allowedAddresses: "10.9.0.0/16" }} />, {
    as: { ...ADMIN, role: "operator" },
  });
  const input = await screen.findByLabelText("Allowed addresses");
  expect(input).toBeDisabled();
  expect(input).toHaveValue("10.9.0.0/16");
  expect(screen.getByText(/needs network\.config on this network/)).toBeInTheDocument();
});
