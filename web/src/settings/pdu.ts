// 스마트 PDU(계획 123) 폼 모델: 보기 → 폼, 폼 → 보낼 스펙, 입력 오류. 비밀번호 칸은 비워 두면 보내지 않는다(서버가 같은
// 곳이면 저장된 것을 쓴다 — 주소·사용자 등을 바꾸면 서버가 400 `password_required`로 다시 달라 한다).
import type { components } from "@/api/schema";

type Schemas = components["schemas"];
export type PduView = Schemas["Resource_PduSpecView_PduStatus"];
export type PduSpec = Schemas["PduSpec"];
export type PduTestResult = Schemas["PduTestResult"];
export type PduProtocol = Schemas["PduProtocol"];
export type PduVendor = Schemas["PduVendor"];
export type SnmpAuthProtocol = Schemas["SnmpAuthProtocol"];
export type SnmpVersion = Schemas["SnmpVersion"];

export const PDU_FEATURE = "pdu-power";
export const PDUS_KEY = ["pdus"] as const;
export const VENDORS: PduVendor[] = ["auto", "apc", "raritan", "eaton", "vertiv"];
export const AUTHS: SnmpAuthProtocol[] = ["sha256", "sha384", "sha512", "sha1"];

export interface PduForm {
  name: string;
  address: string;
  protocol: PduProtocol;
  vendor: PduVendor;
  snmp_version: SnmpVersion;
  auth: SnmpAuthProtocol;
  user: string;
  password: string;
  priv_password: string;
  fingerprint: string;
  allow_legacy: boolean;
  poll_secs: string;
  control: boolean;
  control_user: string;
  control_password: string;
  control_priv_password: string;
}

export function pduFormOf(view?: PduView): PduForm {
  const s = view?.spec;
  return {
    name: view?.name ?? "",
    address: s?.address ?? "",
    protocol: s?.protocol ?? "snmp",
    vendor: s?.vendor === "redfish" ? "auto" : (s?.vendor ?? "auto"),
    snmp_version: s?.snmp_version ?? "v3",
    auth: s?.auth ?? "sha256",
    user: s?.read.user ?? "",
    password: "",
    priv_password: "",
    fingerprint: s?.fingerprint ?? "",
    allow_legacy: s?.allow_legacy ?? false,
    poll_secs: String(s?.poll_secs ?? 20),
    control: s?.control !== undefined,
    control_user: s?.control?.user ?? "",
    control_password: "",
    control_priv_password: "",
  };
}

/** SNMPv3(사용자·두 비밀번호)인가 */
export const isV3 = (f: PduForm) => f.protocol === "snmp" && f.snmp_version === "v3";

/** 보낼 스펙(빈 비밀번호는 빼서 저장된 것을 쓴다) */
export function pduSpecOf(f: PduForm): PduSpec {
  const secret = (password: string, priv: string) => ({
    ...(password !== "" && { password }),
    ...(isV3(f) && priv !== "" && { priv_password: priv }),
  });
  const read = {
    ...(f.snmp_version === "v2c" && f.protocol === "snmp" ? {} : { user: f.user.trim() }),
    ...secret(f.password, f.priv_password),
  };
  const spec: PduSpec = {
    address: f.address.trim(),
    protocol: f.protocol,
    read,
    poll_secs: Number(f.poll_secs),
  };
  if (f.protocol === "snmp") {
    spec.vendor = f.vendor;
    spec.snmp_version = f.snmp_version;
    if (f.snmp_version === "v3") spec.auth = f.auth;
    spec.allow_legacy = f.allow_legacy;
  } else {
    spec.fingerprint = f.fingerprint.trim();
  }
  if (f.control) {
    spec.control = {
      ...(f.snmp_version === "v2c" && f.protocol === "snmp" ? {} : { user: f.control_user.trim() }),
      ...secret(f.control_password, f.control_priv_password),
    };
  }
  return spec;
}

/** 입력 오류(칸 → 번역 키). `stored`면 빈 비밀번호는 저장된 것을 쓴다. */
export function pduErrors(f: PduForm, stored?: PduView): Record<string, string> {
  const e: Record<string, string> = {};
  const k = (key: string) => `settingsUi.pdu.errors.${key}`;
  if (!stored && !/^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/.test(f.name.trim())) e.name = k("name");
  const address = f.address.trim();
  if (address === "" || /[\s/@?#]|:\/\//.test(address)) e.address = k("address");
  const poll = Number(f.poll_secs);
  if (!Number.isInteger(poll) || poll < 15 || poll > 30) e.poll_secs = k("poll");
  const legacy = f.protocol === "snmp" && (f.snmp_version === "v2c" || f.auth === "sha1");
  if (legacy && !f.allow_legacy) e.allow_legacy = k("legacy");
  if (
    f.protocol === "redfish" &&
    !/^([0-9a-fA-F]{2}:?){31}[0-9a-fA-F]{2}$/.test(f.fingerprint.trim())
  )
    e.fingerprint = k("fingerprint");
  const userNeeded = !(f.protocol === "snmp" && f.snmp_version === "v2c");
  const sameRead = stored?.spec.read.has_password === true;
  const check = (prefix: "" | "control_", user: string, kept: boolean) => {
    if (userNeeded && user.trim() === "") e[`${prefix}user`] = k("user");
    const password = f[`${prefix}password`];
    const priv = f[`${prefix}priv_password`];
    if (password === "" && !kept) e[`${prefix}password`] = k("password");
    if (isV3(f)) {
      if (password !== "" && password.length < 8) e[`${prefix}password`] = k("short");
      if (priv === "" && !kept) e[`${prefix}priv_password`] = k("password");
      if (priv !== "" && priv.length < 8) e[`${prefix}priv_password`] = k("short");
    }
  };
  check("", f.user, sameRead);
  if (f.control) check("control_", f.control_user, stored?.spec.control?.has_password === true);
  return e;
}

/** 보안 점검이 경고하는 레거시(v2c·SHA-1) */
export const isLegacy = (p: PduView) =>
  p.spec.protocol === "snmp" && (p.spec.snmp_version === "v2c" || p.spec.auth === "sha1");
