import { vm } from "@/test/fixtures";
import { vmAddresses } from "@/vms/addresses";

it("lists static, IPAM and guest addresses once each, without the prefix length", () => {
  const web = vm("web", "running", {
    spec: {
      ...vm("web", "running").spec,
      nics: [
        { network: "blue", model: "virtio", mac: null, ips: ["10.7.0.5", "fd00::5"] },
        { network: "lan", model: "virtio", mac: null },
      ],
      cloud_init: {
        networks: [
          { ipv4: { mode: "static", address: "10.0.0.9/24", gateway: "10.0.0.1" } },
          { ipv4: { mode: "dhcp" } },
        ],
      },
    },
  });
  expect(vmAddresses(web)).toEqual(["10.0.0.9", "10.7.0.5", "fd00::5"]);
  // 게스트가 알린 주소는 뒤에, 겹치면 한 번만
  expect(vmAddresses(web, ["10.7.0.5/24", "192.168.1.20/24"])).toEqual([
    "10.0.0.9",
    "10.7.0.5",
    "fd00::5",
    "192.168.1.20",
  ]);
  expect(vmAddresses(vm("bare", "stopped"))).toEqual([]);
});
