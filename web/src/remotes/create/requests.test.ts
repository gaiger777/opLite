// 요청 바이트 고정물(만들기 개편 CX-8): 원격·VMware 연결 더하기가 옛 대화상자와 같은 JSON 글자를 보낸다(키 차례까지).
import { remoteError, type RemoteForm, remoteNameOf, remoteRequest } from "@/remotes/create/remote";
import { sourceNameOf } from "@/remotes/create/vmwareSource";
import { sourceCreateBody } from "@/vmware/SourceDialog";

const json = (x: unknown) => JSON.stringify(x);
const FP = `sha256:${"cd".repeat(32)}`;

it("sends the same remote body as the old dialog", () => {
  const v: RemoteForm = {
    name: "dr",
    nameAuto: true,
    url: "https://dr.example:8006/",
    token: " opl_tok ",
    confirmed: true,
    probe: { url: "https://dr.example:8006", ca_fingerprint: FP, for: "https://dr.example:8006/" },
    probing: false,
    probeError: null,
    attempt: 0,
  };
  expect(json(remoteRequest(v, v.probe!))).toBe(
    `{"name":"dr","url":"https://dr.example:8006","ca_fingerprint":"${FP}","token":"opl_tok"}`,
  );
  expect(remoteError(v)).toBeNull();
  // 차례: URL → 이름 → CA(낡은 답은 없는 것) → 확인 → 토큰
  expect(remoteError({ ...v, url: "" })).toBe("connCreate.remote.errors.url");
  expect(remoteError({ ...v, name: "Bad name" })).toBe("forms.name");
  expect(remoteError({ ...v, url: "https://other.example" })).toBe("remotes.errors.probeFirst");
  expect(remoteError({ ...v, probe: null, probing: true })).toBe("connCreate.remote.probing");
  expect(remoteError({ ...v, confirmed: false })).toBe("remotes.errors.confirm");
  expect(remoteError({ ...v, token: " " })).toBe("connCreate.remote.errors.token");
});

it("names connections after their host", () => {
  expect(remoteNameOf("https://dr.example:8006", [])).toBe("dr");
  expect(remoteNameOf("dr-site.lan", ["dr-site"])).toBe("dr-site-2");
  expect(remoteNameOf("https://10.0.0.5:8006", [])).toBe("remote");
  expect(sourceNameOf("VC1.example.com", [])).toBe("vc1");
  expect(sourceNameOf("192.0.2.10", ["vcenter"])).toBe("vcenter-2");
});

it("sends the same VMware source body as the old dialog", () => {
  const form = {
    name: "vc2",
    host: " vc2.example.com ",
    port: "443",
    user: " migr@vsphere.local ",
    password: "s3cret",
    datacenter: "",
    vddk: false,
    libdir: "",
  };
  expect(json(sourceCreateBody(form))).toBe(
    '{"name":"vc2","host":"vc2.example.com","port":443,"user":"migr@vsphere.local","password":"s3cret"}',
  );
  expect(
    json(sourceCreateBody({ ...form, datacenter: "dc1", vddk: true, libdir: "/opt/vddk" }, "AA")),
  ).toBe(
    '{"name":"vc2","host":"vc2.example.com","port":443,"user":"migr@vsphere.local","password":"s3cret","datacenter_hint":"dc1","vddk":{"libdir":"/opt/vddk"},"fingerprint":"AA"}',
  );
});
