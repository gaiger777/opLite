// 요청 바이트 고정물(만들기 개편 CX-8): 옛 서랍이 보내던 JSON 글자 그대로(키 차례까지).
import { accountError, accountRequest, initialAccount } from "@/certs/create/account";
import { certProblems, certRequest, initialCert, nameOf, similarCert } from "@/certs/create/cert";
import { dnsError, dnsRequest, initialDns } from "@/certs/create/dns";
import { account, certificate, dnsProvider } from "@/test/declarative";
import { NODE } from "@/test/fixtures";

const json = (x: unknown) => JSON.stringify(x);

it("sends the same ACME account bodies as the old drawer", () => {
  const base = initialAccount([]);
  expect(base).toMatchObject({ name: "le", directory: "letsencrypt", tos: true });
  expect(json(accountRequest(base))).toBe(
    '{"name":"le","directory":"letsencrypt","agree_tos":true}',
  );
  expect(
    json(
      accountRequest({
        ...base,
        name: "zero",
        directory: "zerossl",
        email: " ops@example.com ",
        kid: " kid-1 ",
        hmac: "c2VjcmV0",
      }),
    ),
  ).toBe(
    '{"name":"zero","directory":"zerossl","agree_tos":true,"email":"ops@example.com","eab":{"kid":"kid-1","hmac_key":"c2VjcmV0"}}',
  );
  expect(
    json(
      accountRequest({
        ...base,
        name: "inhouse",
        directory: "custom",
        url: " https://ca.lan/acme/directory ",
        ca: "-----BEGIN CERTIFICATE-----\n",
      }),
    ),
  ).toBe(
    '{"name":"inhouse","directory":"https://ca.lan/acme/directory","agree_tos":true,"ca_bundle":"-----BEGIN CERTIFICATE-----"}',
  );
  // 이름 → URL → 약관 → EAB 차례
  expect(accountError({ ...base, name: "Bad" })).toBe("certCreate.errors.name");
  expect(accountError({ ...base, directory: "custom", url: "http://x" })).toBe(
    "certCreate.errors.url",
  );
  expect(accountError({ ...base, tos: false })).toBe("certCreate.errors.tos");
  expect(accountError({ ...base, kid: "k" })).toBe("certCreate.errors.eab");
  expect(accountError(base)).toBeNull();
  expect(initialAccount(["le"]).name).toBe("le-2");
});

it("sends the same DNS provider bodies as the old drawer", () => {
  const base = initialDns([]);
  expect(base).toMatchObject({ name: "cloudflare", kind: "cloudflare" });
  expect(
    json(
      dnsRequest({
        ...base,
        name: "ns1",
        kind: "rfc2136",
        values: { secret: "a2V5", server: "192.0.2.53:53", key_name: " acme. ", zone: "" },
        zones: "example.com, example.org",
      }),
    ),
  ).toBe(
    '{"name":"ns1","provider":{"kind":"rfc2136","server":"192.0.2.53:53","key_name":"acme.","secret":"a2V5"},"zones":["example.com","example.org"]}',
  );
  expect(json(dnsRequest({ ...base, values: { api_token: "tok" } }))).toBe(
    '{"name":"cloudflare","provider":{"kind":"cloudflare","api_token":"tok"}}',
  );
  expect(dnsError(base)).toEqual({ key: "certCreate.errors.requiredField", field: "api_token" });
  expect(dnsError({ ...base, kind: "hook", values: { path: "/tmp/x" } })).toEqual({
    key: "certCreate.errors.hook",
  });
  expect(dnsError({ ...base, kind: "hook", values: { path: "/etc/opl/acme-hooks/x" } })).toBeNull();
});

it("sends the same certificate bodies as the old drawer, keeping precheck", () => {
  const world = {
    certs: ["api"],
    accounts: [account("le")],
    dns: [dnsProvider("cf")],
    nodes: [NODE],
  };
  const base = initialCert(world);
  expect(base).toMatchObject({
    account: "le",
    challenge: "dns01",
    provider: "cf",
    scope: "shared",
  });
  expect(
    json(
      certRequest({
        ...base,
        name: "vip",
        names: ["*.example.com"],
        profile: "shortlived",
      }),
    ),
  ).toBe(
    '{"name":"vip","account":"le","names":["*.example.com"],"scope":{"kind":"shared"},"challenge":{"kind":"dns01","dns":"cf"},"key":"ecdsa-p256","precheck":true,"profile":"shortlived"}',
  );
  expect(
    json(
      certRequest({
        ...base,
        name: "nodes",
        names: ["{node}.example.com"],
        scope: "per_node",
        challenge: "http01",
        key: "ecdsa-p384",
      }),
    ),
  ).toBe(
    '{"name":"nodes","account":"le","names":["{node}.example.com"],"scope":{"kind":"per_node"},"challenge":{"kind":"http01"},"key":"ecdsa-p384","precheck":true}',
  );
  // 이름은 첫 이름에서, 겹치지 않게
  expect(nameOf(["api.example.com"], ["api"])).toBe("api-2");
  expect(nameOf(["*.example.com"], [])).toBe("wildcard");
  expect(nameOf(["{node}.example.com"], [])).toBe("node");
  // 검사: 빈 것, 와일드카드 + HTTP-01, 포트 80 리스너 없음(알림), 공유 + {node}(알림)
  const keys = (v: typeof base) => certProblems(v, world).map((p) => `${p.at}:${p.key}:${p.level}`);
  expect(keys(base)).toEqual([
    "name:certCreate.errors.name:error",
    "names:certCreate.errors.names:error",
  ]);
  expect(
    keys({ ...base, name: "w", names: ["*.example.com", "{node}.x.org"], challenge: "http01" }),
  ).toEqual([
    "names:certCreate.errors.wildcard:error",
    "challenge:certCreate.cert.http01Missing:warn",
    "scope:certCreate.cert.nodeShared:warn",
  ]);
});

it("makes a similar certificate with a new name", () => {
  const api = certificate("api", 40);
  expect(similarCert(api, ["api"])).toEqual({
    name: "api-2",
    nameAuto: false,
    names: ["api.example.com"],
    account: "le",
    scope: "shared",
    challenge: "dns01",
    provider: "cf",
    key: "ecdsa-p256",
    profile: "",
    install: "api",
  });
});

it("asks for a load balancer certificate only when chosen", () => {
  const api = similarCert(certificate("api", 40), ["api"]);
  expect(certRequest(api)).not.toHaveProperty("install");
  expect(certRequest({ ...api, install: "load_balancer" })).toMatchObject({
    scope: { kind: "shared" },
    install: "load_balancer",
  });
});

it("keeps where a certificate is used when making a similar one", () => {
  const cert = certificate("s3", 40);
  for (const install of ["s3", "none"] as const) {
    const like = similarCert({ ...cert, spec: { ...cert.spec, install } }, ["s3"]);
    expect(certRequest(like)).toMatchObject({ scope: { kind: "shared" }, install });
  }
});
