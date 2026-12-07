import { guestIdFrom } from "@/exports/create/ExportCard";

it("guesses the VMware guestId from the OS the guest agent reported", () => {
  expect(guestIdFrom("Ubuntu 24.04.1 LTS", "x86_64")).toBe("ubuntu64Guest");
  expect(guestIdFrom("Debian GNU/Linux 12 (bookworm)", "x86_64")).toBe("debian12_64Guest");
  expect(guestIdFrom("Rocky Linux 10.0 (Red Quartz)", "x86_64")).toBe("rockylinux_64Guest");
  expect(guestIdFrom("Red Hat Enterprise Linux 9.4 (Plow)", "x86_64")).toBe("rhel9_64Guest");
  expect(guestIdFrom("Microsoft Windows Server 2019 Standard", "x86_64")).toBe(
    "windows2019srv_64Guest",
  );
  expect(guestIdFrom("Arch Linux", "x86_64")).toBe("otherLinux64Guest");
  // 모르면 서버 기본(가져온 VM의 값, 그것도 없으면 otherGuest64)
  expect(guestIdFrom("Plan 9", "x86_64")).toBeNull();
  expect(guestIdFrom(undefined, "x86_64")).toBeNull();
  // aarch64 guestId는 짐작하지 않는다.
  expect(guestIdFrom("Ubuntu 24.04.1 LTS", "aarch64")).toBeNull();
});
