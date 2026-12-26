// 잠근 클러스터 CA로 새 노드의 인증서를 브라우저 안에서 만든다(계획 171 §4). `orbivisor-pki`의 lock.rs·bundle.rs·lib.rs와 같은
// 셈이다. 복구 코드와 푼 키는 이 모듈 밖으로 나가지 않는다. 서버에는 감싼 묶음과 토큰의 확인 값만 보낸다.

const subtle = () => crypto.subtle;
const utf8 = (s: string) => new TextEncoder().encode(s);

type Bytes = Uint8Array<ArrayBuffer>;

/** `code`: 코드에 오타가 있다. `wrong`: 이 클러스터의 코드가 아니다. */
export class CaCodeError extends Error {
  constructor(readonly kind: "code" | "wrong") {
    super(kind);
  }
}

function concat(...parts: Uint8Array[]): Bytes {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

const toHex = (b: Uint8Array) => Array.from(b, (x) => x.toString(16).padStart(2, "0")).join("");
const fromHex = (s: string) => Uint8Array.from(s.match(/../g) ?? [], (x) => parseInt(x, 16));
const uuidBytes = (id: string) => fromHex(id.replaceAll("-", ""));
const toBase64 = (b: Uint8Array) => btoa(String.fromCharCode(...b));
const fromBase64 = (s: string) => Uint8Array.from(atob(s), (c) => c.charCodeAt(0));

const pem = (label: string, der: Uint8Array) =>
  `-----BEGIN ${label}-----\n${(toBase64(der).match(/.{1,64}/g) ?? []).join("\n")}\n-----END ${label}-----\n`;
const unpem = (text: string) =>
  fromBase64(text.replace(/-----[^-]+-----/g, "").replace(/\s+/g, ""));

async function sha256(data: Bytes): Promise<Bytes> {
  return new Uint8Array(await subtle().digest("SHA-256", data));
}

/** 인증서(PEM)의 지문 `sha256:<16진수>` */
export async function fingerprint(certPem: string): Promise<string> {
  return `sha256:${toHex(await sha256(unpem(certPem)))}`;
}

/** 복구 코드(대소문자·공백·`-`는 가리지 않는다)의 32바이트 */
async function parseCode(text: string): Promise<Bytes> {
  const body = text.replace(/[\s-]/g, "").toUpperCase();
  const raw = body.startsWith("OCA1") ? base32(body.slice(4)) : null;
  if (raw?.length !== 34) {
    throw new CaCodeError("code");
  }
  const code = raw.slice(0, 32);
  const sum = await sha256(code);
  if (sum[0] !== raw[32] || sum[1] !== raw[33]) {
    throw new CaCodeError("code");
  }
  return code;
}

function base32(text: string): Bytes | null {
  const out: number[] = [];
  let bits = 0;
  let value = 0;
  for (const c of text) {
    const v = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(c);
    if (v < 0) {
      return null;
    }
    value = ((value << 5) | v) & 0xfff;
    bits += 5;
    if (bits >= 8) {
      bits -= 8;
      out.push((value >> bits) & 0xff);
    }
  }
  // 남은 비트는 0이어야 한다.
  return (value & ((1 << bits) - 1)) === 0 ? Uint8Array.from(out) : null;
}

const hkdf = (info: string) => ({
  name: "HKDF",
  hash: "SHA-256",
  salt: new Uint8Array(),
  info: utf8(info),
});

async function aeadKey(secret: Bytes, info: string): Promise<CryptoKey> {
  const base = await subtle().importKey("raw", secret, "HKDF", false, ["deriveKey"]);
  const aes = { name: "AES-GCM", length: 256 };
  return subtle().deriveKey(hkdf(info), base, aes, false, ["encrypt", "decrypt"]);
}

const EC = { name: "ECDSA", namedCurve: "P-256" };
const SIGN = { name: "ECDSA", hash: "SHA-256" };

/** 푼 CA. 키는 꺼낼 수 없는 CryptoKey로만 있다. */
interface Ca {
  key: CryptoKey;
  /** 발급자 이름(DER 그대로) */
  issuer: Uint8Array;
}

async function unlock(
  locked: { nonce: string; sealed: string },
  codeText: string,
  cluster: string,
  caPem: string,
): Promise<Ca> {
  const code = await parseCode(codeText);
  const additionalData = concat(uuidBytes(cluster), utf8(await fingerprint(caPem)));
  const key = await aeadKey(code, "orbivisor-ca-key-v1");
  code.fill(0);
  let plain: Bytes;
  try {
    const iv = fromBase64(locked.nonce);
    const open = { name: "AES-GCM", iv, additionalData };
    plain = new Uint8Array(await subtle().decrypt(open, key, fromBase64(locked.sealed)));
  } catch {
    throw new CaCodeError("wrong");
  }
  const pkcs8 = unpem(new TextDecoder().decode(plain));
  plain.fill(0);
  const signer = await subtle().importKey("pkcs8", pkcs8, EC, false, ["sign"]);
  pkcs8.fill(0);
  // 풀린 키가 이 CA 인증서의 짝인지
  const { subject, spki } = readCa(unpem(caPem));
  const probe = utf8("orbivisor");
  const pub = await subtle().importKey("spki", spki, EC, false, ["verify"]);
  const sig = await subtle().sign(SIGN, signer, probe);
  if (!(await subtle().verify(SIGN, pub, sig, probe))) {
    throw new CaCodeError("wrong");
  }
  return { key: signer, issuer: subject };
}

// --- DER ---

function der(tag: number, ...content: Uint8Array[]): Bytes {
  const body = concat(...content);
  const n = body.length;
  const len = n < 128 ? [n] : n < 256 ? [0x81, n] : [0x82, n >> 8, n & 0xff];
  return concat(Uint8Array.from([tag, ...len]), body);
}
const seq = (...c: Uint8Array[]) => der(0x30, ...c);
const oid = (hex: string) => der(0x06, fromHex(hex));
const octets = (b: Uint8Array) => der(0x04, b);
/** 부호 없는 큰 수 */
function integer(b: Uint8Array): Bytes {
  let at = 0;
  while (at < b.length - 1 && b[at] === 0) at++;
  const v = b.slice(at);
  return der(0x02, (v[0] ?? 0) & 0x80 ? concat(new Uint8Array(1), v) : v);
}

/** `at`의 항목: 내용의 처음과 끝 */
function item(b: Uint8Array, at: number): { start: number; end: number } {
  const first = b[at + 1] ?? 0;
  if (first < 128) {
    return { start: at + 2, end: at + 2 + first };
  }
  const n = first & 0x7f;
  let len = 0;
  for (let i = 0; i < n; i++) len = len * 256 + (b[at + 2 + i] ?? 0);
  return { start: at + 2 + n, end: at + 2 + n + len };
}

/** CA 인증서의 subject와 공개 키(DER 그대로) */
function readCa(cert: Bytes): { subject: Bytes; spki: Bytes } {
  let at = item(cert, item(cert, 0).start).start;
  const next = () => {
    const from = at;
    at = item(cert, at).end;
    return cert.slice(from, at);
  };
  if (cert[at] === 0xa0) next(); // 판
  next(); // 일련번호
  next(); // 서명 알고리즘
  next(); // 발급자
  next(); // 기간
  return { subject: next(), spki: next() };
}

const ECDSA_SHA256 = seq(oid("2a8648ce3d040302"));

function time(at: Date): Bytes {
  const s = at.toISOString().replace(/[-:T]|\.\d+/g, ""); // YYYYMMDDHHMMSSZ
  return at.getUTCFullYear() < 2050 ? der(0x17, utf8(s.slice(2))) : der(0x18, utf8(s));
}

/** IP 주소의 바이트. IP가 아니면 null */
export function ipBytes(host: string): Uint8Array | null {
  const v4 = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(host);
  if (v4) {
    const parts = v4.slice(1).map(Number);
    return parts.every((p) => p < 256) ? Uint8Array.from(parts) : null;
  }
  if (!host.includes(":")) {
    return null;
  }
  let norm: string;
  try {
    norm = new URL(`http://[${host}]/`).hostname.slice(1, -1);
  } catch {
    return null;
  }
  const [head = "", tail] = norm.split("::");
  const words = (s: string) => (s === "" ? [] : s.split(":").map((w) => parseInt(w, 16)));
  const a = words(head);
  const z = words(tail ?? "");
  const all = [...a, ...new Array<number>(8 - a.length - z.length).fill(0), ...z];
  return Uint8Array.from(all.flatMap((w) => [w >> 8, w & 0xff]));
}

const DAY = 86_400_000;
const NODE_DAYS = 824;

async function certificate(ca: Ca, cn: string, names: string[], usages: string[]) {
  const pair = await subtle().generateKey(EC, true, ["sign", "verify"]);
  const spki = new Uint8Array(await subtle().exportKey("spki", pair.publicKey));
  const pkcs8 = new Uint8Array(await subtle().exportKey("pkcs8", pair.privateKey));
  const serial = crypto.getRandomValues(new Uint8Array(16));
  serial[0] = (serial[0] ?? 0) & 0x7f;
  const now = Date.now();
  const san = names.map((n) => {
    const ip = ipBytes(n);
    return ip ? der(0x87, ip) : der(0x82, utf8(n));
  });
  const tbs = seq(
    der(0xa0, integer(Uint8Array.of(2))),
    integer(serial),
    ECDSA_SHA256,
    ca.issuer,
    seq(time(new Date(now - DAY)), time(new Date(now + NODE_DAYS * DAY))),
    seq(der(0x31, seq(oid("550403"), der(0x0c, utf8(cn))))),
    spki,
    der(
      0xa3,
      seq(
        seq(oid("551d11"), octets(seq(...san))),
        // digitalSignature, keyEncipherment
        seq(
          oid("551d0f"),
          der(0x01, Uint8Array.of(0xff)),
          octets(der(0x03, Uint8Array.of(5, 0xa0))),
        ),
        seq(oid("551d25"), octets(seq(...usages.map(oid)))),
      ),
    ),
  );
  const raw = new Uint8Array(await subtle().sign(SIGN, ca.key, tbs));
  const sig = seq(integer(raw.slice(0, 32)), integer(raw.slice(32)));
  const cert = seq(tbs, ECDSA_SHA256, der(0x03, new Uint8Array(1), sig));
  const out = { cert: pem("CERTIFICATE", cert), key: pem("PRIVATE KEY", pkcs8) };
  pkcs8.fill(0);
  return out;
}

const SERVER_AUTH = "2b06010505070301";
const CLIENT_AUTH = "2b06010505070302";

export interface CaLock {
  cluster: string;
  ca_pem: string;
  locked: { nonce: string; sealed: string };
  tag: string;
  api_names: string[];
}

/**
 * 새 노드의 인증서를 만들어 새 토큰으로 감싼다. `hosts`는 노드에 닿는 주소들이다. `secret`(조인 URL의 비밀)은 서버로 보내면 안 된다.
 */
export async function signNodeToken(
  lock: CaLock,
  code: string,
  node: { id: string; name: string; hosts: string[] },
) {
  const ca = await unlock(lock.locked, code, lock.cluster, lock.ca_pem);
  const names = [...new Set([...node.hosts, "localhost", "127.0.0.1", "::1"])];
  const own = await certificate(ca, node.id, names, [SERVER_AUTH, CLIENT_AUTH]);
  const apiNames = [...new Set([...names, ...lock.api_names])];
  const api = await certificate(ca, "orbivisor-api", apiNames, [SERVER_AUTH]);
  const bundle = utf8(
    JSON.stringify({
      node: node.id,
      name: node.name,
      cert_pem: own.cert,
      key_pem: own.key,
      api_cert_pem: api.cert,
      api_key_pem: api.key,
      ca_pem: lock.ca_pem,
      tag: lock.tag,
    }),
  );
  const token = crypto.randomUUID();
  const secret = crypto.getRandomValues(new Uint8Array(32));
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const key = await aeadKey(secret, "orbivisor-join-wrap-v2");
  const seal = { name: "AES-GCM", iv, additionalData: uuidBytes(token) };
  const sealed = new Uint8Array(await subtle().encrypt(seal, key, bundle));
  bundle.fill(0);
  return {
    token,
    secret: `oplk_${token.replaceAll("-", "")}_${toHex(secret)}`,
    checkHash: await checkHash(secret),
    bundle: { nonce: toBase64(iv), sealed: toBase64(sealed) },
  };
}

/** 서버가 토큰을 확인할 때 쓰는 값의 해시. 확인 값은 비밀에서 뽑은 32바이트의 16진수 글자다. */
async function checkHash(secret: Bytes): Promise<string> {
  const base = await subtle().importKey("raw", secret, "HKDF", false, ["deriveBits"]);
  const bits = await subtle().deriveBits(hkdf("orbivisor-join-check-v2"), base, 256);
  return toHex(await sha256(utf8(toHex(new Uint8Array(bits)))));
}
