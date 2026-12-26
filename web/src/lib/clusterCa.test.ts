import { X509Certificate } from "node:crypto";
import { writeFileSync } from "node:fs";
import { env } from "node:process";

import { describe, expect, it } from "vitest";

import { fingerprint, ipBytes, signNodeToken } from "./clusterCa";
import fixture from "./clusterCa.fixture.json";

// `crates/orbivisor-pki/tests/browser.rs`와 짝이다. 브라우저가 만든 묶음은 Rust 쪽이 풀어 본다.

const fromPem = (pem: string) => Buffer.from(pem.replace(/-----[^-]+-----|\s/g, ""), "base64");

/** DER 항목들(태그와 내용) */
function items(b: Buffer): { tag: number; body: Buffer; raw: Buffer }[] {
  const out = [];
  for (let at = 0; at < b.length;) {
    let len = b[at + 1]!;
    let start = at + 2;
    if (len >= 128) {
      const n = len & 0x7f;
      len = b.readUIntBE(start, n);
      start += n;
    }
    out.push({
      tag: b[at]!,
      body: b.subarray(start, start + len),
      raw: b.subarray(at, start + len),
    });
    at = start + len;
  }
  return out;
}

/** 키·일련번호·때를 뺀 인증서의 칸(16진수) */
function shape(pem: string) {
  const tbs = items(items(items(fromPem(pem))[0]!.body)[0]!.body);
  const [version, serial, alg, issuer, validity, subject, spki, ...rest] = tbs;
  const [from, to] = items(validity!.body).map((t) => t.tag);
  return {
    fixed: [version, alg, issuer, subject, ...rest].map((i) => i!.raw.toString("hex")),
    serial: serial!.tag,
    time: [from, to],
    key: items(spki!.body)[0]!.raw.toString("hex"),
  };
}

/** 토큰의 비밀로 묶음을 푼다. */
async function open(made: Awaited<ReturnType<typeof signNodeToken>>) {
  const secret = Buffer.from(made.secret.split("_")[2]!, "hex");
  const base = await crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveKey"]);
  const info = Buffer.from("orbivisor-join-wrap-v2");
  const key = await crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: Buffer.alloc(0), info },
    base,
    { name: "AES-GCM", length: 256 },
    false,
    ["decrypt"],
  );
  const iv = Buffer.from(made.bundle.nonce, "base64");
  const additionalData = Buffer.from(made.token.replaceAll("-", ""), "hex");
  const sealed = Buffer.from(made.bundle.sealed, "base64");
  const plain = await crypto.subtle.decrypt({ name: "AES-GCM", iv, additionalData }, key, sealed);
  return JSON.parse(Buffer.from(plain).toString()) as Record<string, string>;
}

describe("signNodeToken", () => {
  it("makes the same certificates as the CLI", async () => {
    const made = await signNodeToken(fixture.lock, fixture.code, fixture.node);
    const bundle = await open(made);
    expect(shape(bundle.cert_pem!)).toEqual(shape(fixture.cert_pem));
    expect(shape(bundle.api_cert_pem!)).toEqual(shape(fixture.api_cert_pem));
    const ca = new X509Certificate(fixture.lock.ca_pem);
    for (const cert of [bundle.cert_pem!, bundle.api_cert_pem!]) {
      const got = new X509Certificate(cert);
      expect(got.verify(ca.publicKey)).toBe(true);
      const days = (Date.parse(got.validTo) - Date.now()) / 86_400_000;
      expect(Math.round(days)).toBe(824);
    }
    expect(await fingerprint(fixture.lock.ca_pem)).toBe(
      `sha256:${ca.fingerprint256.replaceAll(":", "").toLowerCase()}`,
    );
    if (env.UPDATE_FIXTURES === "1") {
      writeFileSync("src/lib/clusterCa.browser.json", `${JSON.stringify(made, null, 2)}\n`);
    }
  });

  it("tells a mistyped code from another cluster's code", async () => {
    const { lock, code, node } = fixture;
    const last = code.at(-1) === "A" ? "B" : "A";
    for (const bad of ["", "hello", code.slice(0, -1) + last, code.slice(0, -5)]) {
      await expect(signNodeToken(lock, bad, node)).rejects.toMatchObject({ kind: "code" });
    }
    const messy = `  ${code.toLowerCase().replaceAll("-", " ")}\n`;
    await expect(signNodeToken(lock, messy, node)).resolves.toBeTruthy();
    const other = { ...lock, cluster: crypto.randomUUID() };
    await expect(signNodeToken(other, code, node)).rejects.toMatchObject({ kind: "wrong" });
  });

  it("keeps the code and the CA key out of what it returns", async () => {
    const made = await signNodeToken(fixture.lock, fixture.code, fixture.node);
    expect(JSON.stringify(made)).not.toContain(fixture.code);
    expect(JSON.stringify(await open(made))).not.toContain(fixture.code);
  });
});

it("reads IP addresses", () => {
  expect(ipBytes("10.0.0.7")).toEqual(Uint8Array.of(10, 0, 0, 7));
  expect(ipBytes("::1")).toEqual(Uint8Array.of(...new Array<number>(15).fill(0), 1));
  expect(ipBytes("fd00::7")?.length).toBe(16);
  expect(ipBytes("1:2:3:4:5:6:7:8")?.[15]).toBe(8);
  for (const no of ["node2", "10.0.0.256", "a:b"]) expect(ipBytes(no)).toBeNull();
});
