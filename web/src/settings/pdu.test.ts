import { describe, expect, it } from "vitest";

import { meterErrors, meterFormOf, meterOf } from "@/nodes/PowerMeterDialog";
import { isLegacy, pduErrors, pduFormOf, pduSpecOf, type PduView } from "@/settings/pdu";

const stored = {
  id: "0",
  name: "rack1-a",
  labels: {},
  revision: 4,
  spec: {
    address: "10.0.9.21",
    protocol: "snmp",
    vendor: "apc",
    snmp_version: "v3",
    auth: "sha256",
    allow_legacy: false,
    poll_secs: 20,
    read: { user: "orbi", has_password: true, has_priv_password: true },
    mapped: { svc01: ["1", "2"] },
  },
  status: { reachable: true, vendor: "apc", outlets: 24 },
} as unknown as PduView;

describe("pdu form", () => {
  it("sends SNMPv3 without empty passwords so the server keeps the stored ones", () => {
    const f = { ...pduFormOf(stored), poll_secs: "30" };
    expect(pduErrors(f, stored)).toEqual({});
    expect(pduSpecOf(f)).toEqual({
      address: "10.0.9.21",
      protocol: "snmp",
      vendor: "apc",
      snmp_version: "v3",
      auth: "sha256",
      allow_legacy: false,
      poll_secs: 30,
      read: { user: "orbi" },
    });
  });

  it("needs passwords for a new PDU and the legacy opt-in for v2c and SHA-1", () => {
    const f = { ...pduFormOf(), name: "rack1-b", address: "10.0.9.22", user: "orbi" };
    expect(pduErrors(f)).toMatchObject({
      password: "settingsUi.pdu.errors.password",
      priv_password: "settingsUi.pdu.errors.password",
    });
    const v2c = { ...f, snmp_version: "v2c" as const, password: "community1" };
    expect(pduErrors(v2c)).toEqual({ allow_legacy: "settingsUi.pdu.errors.legacy" });
    expect(pduSpecOf({ ...v2c, allow_legacy: true })).toEqual({
      address: "10.0.9.22",
      protocol: "snmp",
      vendor: "auto",
      snmp_version: "v2c",
      allow_legacy: true,
      poll_secs: 20,
      read: { password: "community1" },
    });
    const sha1 = { ...f, auth: "sha1" as const, password: "authpass1", priv_password: "privpass1" };
    expect(pduErrors(sha1)).toEqual({ allow_legacy: "settingsUi.pdu.errors.legacy" });
    expect(isLegacy(stored)).toBe(false);
  });

  it("rejects URLs and short passwords and needs a Redfish fingerprint", () => {
    const f = {
      ...pduFormOf(),
      name: "r",
      address: "https://10.0.9.22/redfish",
      protocol: "redfish" as const,
      user: "pdu-ro",
      password: "x",
    };
    expect(pduErrors(f)).toEqual({
      address: "settingsUi.pdu.errors.address",
      fingerprint: "settingsUi.pdu.errors.fingerprint",
    });
    const ok = { ...f, address: "10.0.9.22:8443", fingerprint: "AB:".repeat(31) + "AB" };
    expect(pduErrors(ok)).toEqual({});
    expect(
      pduSpecOf({ ...ok, control: true, control_user: "pdu-rw", control_password: "y" }),
    ).toEqual({
      address: "10.0.9.22:8443",
      protocol: "redfish",
      fingerprint: "AB:".repeat(31) + "AB",
      poll_secs: 20,
      read: { user: "pdu-ro", password: "x" },
      control: { user: "pdu-rw", password: "y" },
    });
    const short = {
      ...pduFormOf(),
      name: "s",
      address: "a",
      user: "u",
      password: "short",
      priv_password: "privpass1",
    };
    expect(pduErrors(short)).toEqual({ password: "settingsUi.pdu.errors.short" });
  });
});

describe("power meter outlets", () => {
  it("keeps the outlets and checks them", () => {
    const f = meterFormOf({ source: "pdu", outlets: [{ pdu: "rack1-a", outlet: "1" }] });
    expect(meterOf(f)).toEqual({ source: "pdu", outlets: [{ pdu: "rack1-a", outlet: "1" }] });
    expect(meterErrors(f)).toEqual({});
    const twice = { ...f, outlets: [...f.outlets, { pdu: "rack1-a", outlet: "1" }] };
    expect(meterErrors(twice)).toEqual({ "outlet-1": "energy.meter.errors.twice" });
    expect(meterErrors({ ...f, outlets: [] })).toEqual({ source: "energy.meter.errors.noOutlets" });
    expect(meterErrors({ ...f, outlets: [{ pdu: "", outlet: "../x" }] })).toEqual({
      "pdu-0": "energy.meter.errors.pdu",
      "outlet-0": "energy.meter.errors.outlet",
    });
  });
});
