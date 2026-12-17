// 통신 확인(계획 120 §3): "이 VM에서 저 VM(또는 주소):포트/프로토콜 — 허용/거절, 어느 규칙 때문". 판정은 서버
// `POST /security-groups/-check`가 노드(nftables)·OVN과 같은 펼치기로 한다 — 화면은 묻고 문장으로 옮기기만. 그룹 화면 안의
// 카드이고(탭 막대에 넣지 않음), 저장하지 않은 고침을 얹어 볼 수 있다.
import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import type { SecurityGroup, Vm } from "@/api/types";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { errorMessage } from "@/i18n/errors";
import { cn } from "@/lib/utils";
import { type RuleRow, toRule, validateRules } from "@/security-groups/rules";

type Check = components["schemas"]["PathCheck"];
type Side = components["schemas"]["PathSide"];
type Protocol = "tcp" | "udp" | "icmp" | "icmpv6";

/** 끝 고르기의 값: `vm:<id>:<nic>` 또는 `address` */
const ADDRESS = "address";

interface NicOption {
  value: string;
  label: string;
  vm: string;
  nic: number;
  /** 이 그룹을 건 NIC */
  member: boolean;
}

/** VM NIC 고르기 목록(템플릿 빼고): 이 그룹을 건 NIC가 먼저 */
export function nicOptions(vms: readonly Vm[], group: string): NicOption[] {
  const out: NicOption[] = [];
  for (const vm of vms.filter((v) => !v.spec.template)) {
    (vm.spec.nics ?? []).forEach((nic, i) => {
      const ip = nic.ips?.[0];
      out.push({
        value: `vm:${vm.name}:${i}`,
        label: `${vm.name} · NIC ${i} (${nic.network}${ip ? ` · ${ip}` : ""})`,
        vm: vm.name,
        nic: i,
        member: (nic.security_groups ?? []).includes(group),
      });
    });
  }
  return out.sort((a, b) => Number(b.member) - Number(a.member) || a.label.localeCompare(b.label));
}

/** 처음 값: 받는 쪽 = 이 그룹을 건 NIC, 보낸 쪽 = 다른 VM의 NIC(없으면 주소), 포트 = 이 그룹의 첫 들어오기 허용 규칙 */
export function defaults(options: readonly NicOption[], rows: readonly RuleRow[]) {
  const to = options.find((o) => o.member) ?? options[0];
  const from = options.find((o) => to && o.vm !== to.vm);
  const allow = rows.map(toRule).find((r) => r.direction === "in" && r.action === "accept");
  const protocol: Protocol =
    allow?.protocol === "udp" || allow?.protocol === "icmp" || allow?.protocol === "icmpv6"
      ? allow.protocol
      : "tcp";
  const port = allow?.ports ? String(allow.ports).split("-")[0] : protocol === "tcp" ? "443" : "";
  return {
    from: from?.value ?? ADDRESS,
    to: to?.value ?? ADDRESS,
    protocol,
    port: protocol === "tcp" || protocol === "udp" ? port : "",
  };
}

function end(value: string, address: string) {
  if (value === ADDRESS) return { address: address.trim() };
  const [, vm, nic] = value.split(":");
  return { vm, nic: Number(nic) };
}

/** 한 쪽 판정의 문장 */
export function sideText(t: TFunction, side: Side, dir: "in" | "out"): string {
  if (side.verdict === undefined) return t("flows.check.side.unknownPeer");
  if (side.verdict === "observe") return t("flows.check.side.noGroups");
  if (side.missing_group) return t("flows.check.side.missing");
  const verdict = t(`flows.check.verdict.${side.verdict}`);
  if (side.default) return t(`flows.check.side.default.${dir}`, { verdict });
  return t("flows.check.side.rule", { group: side.group ?? "", rule: side.rule, verdict });
}

export function PathCheckCard({
  group,
  vms,
  rows,
  mode,
  dirty,
}: {
  group: SecurityGroup;
  vms: readonly Vm[];
  /** 지금 표의 규칙(저장하지 않았을 수 있다) */
  rows: readonly RuleRow[];
  mode: "enforce" | "audit";
  /** 저장하지 않은 고침이 있다 */
  dirty: boolean;
}) {
  const { t } = useTranslation();
  const options = nicOptions(vms, group.name);
  const [start] = useState(() => defaults(options, rows));
  const [from, setFrom] = useState(start.from);
  const [to, setTo] = useState(start.to);
  const [fromAddress, setFromAddress] = useState("10.0.0.10");
  const [toAddress, setToAddress] = useState("");
  const [protocol, setProtocol] = useState<Protocol>(start.protocol);
  const [port, setPort] = useState(start.port);
  const [unsaved, setUnsaved] = useState(true);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<{ check: Check; asked: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const ports = protocol === "tcp" || protocol === "udp";
  const withEdits = dirty && unsaved;

  const label = (value: string, address: string) =>
    value === ADDRESS ? address.trim() : (options.find((o) => o.value === value)?.vm ?? value);

  async function run() {
    setError(null);
    if (from === ADDRESS && to === ADDRESS) {
      setError(t("flows.check.needVm"));
      return;
    }
    if (withEdits && Object.keys(validateRules([...rows])).length > 0) {
      setError(t("flows.check.fixRules"));
      return;
    }
    setBusy(true);
    try {
      const body = {
        from: end(from, fromAddress),
        to: end(to, toAddress),
        protocol,
        port: ports ? Number(port || "0") : 0,
        ...(withEdits && {
          change: {
            groups: [{ name: group.name, spec: { ...group.spec, rules: rows.map(toRule), mode } }],
          },
        }),
      };
      const check = await call(api.POST("/security-groups/-check", { body }));
      const what = ports && port ? `${port}/${protocol}` : protocol;
      setResult({
        check,
        asked: t("flows.check.asked", {
          from: label(from, fromAddress),
          to: label(to, toAddress),
          what,
        }),
      });
    } catch (e) {
      setResult(null);
      setError(errorMessage(t, e));
    } finally {
      setBusy(false);
    }
  }

  const endPicker = (
    id: string,
    title: string,
    value: string,
    set: (v: string) => void,
    address: string,
    setAddress: (v: string) => void,
  ) => (
    <div className="flex min-w-0 flex-col gap-1">
      <Label htmlFor={id}>{title}</Label>
      <NativeSelect id={id} value={value} onChange={(e) => set(e.target.value)}>
        {options.map((o) => (
          <NativeSelectOption key={o.value} value={o.value}>
            {o.label}
          </NativeSelectOption>
        ))}
        <NativeSelectOption value={ADDRESS}>{t("flows.check.address")}</NativeSelectOption>
      </NativeSelect>
      {value === ADDRESS && (
        <Input
          aria-label={t("flows.check.addressOf", { end: title })}
          value={address}
          placeholder="192.0.2.10"
          onChange={(e) => setAddress(e.target.value)}
        />
      )}
    </div>
  );

  const c = result?.check;
  return (
    <section
      aria-labelledby="sg-path-check"
      className="flex flex-col gap-3 rounded-lg border p-3"
      data-path-check
    >
      <div>
        <h2 id="sg-path-check" className="text-sm font-semibold">
          {t("flows.check.title")}
        </h2>
        <p className="text-xs text-muted-foreground">{t("flows.check.intro")}</p>
      </div>
      <div className="grid gap-3 sm:grid-cols-2">
        {endPicker(
          "sg-check-from",
          t("flows.check.from"),
          from,
          setFrom,
          fromAddress,
          setFromAddress,
        )}
        {endPicker("sg-check-to", t("flows.check.to"), to, setTo, toAddress, setToAddress)}
      </div>
      <div className="flex flex-wrap items-end gap-3">
        <Field id="sg-check-proto" label={t("flows.check.protocol")}>
          <NativeSelect
            id="sg-check-proto"
            value={protocol}
            onChange={(e) => setProtocol(e.target.value as Protocol)}
          >
            {(["tcp", "udp", "icmp", "icmpv6"] as const).map((p) => (
              <NativeSelectOption key={p} value={p}>
                {p}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </Field>
        {ports && (
          <Field id="sg-check-port" label={t("flows.check.port")}>
            <Input
              id="sg-check-port"
              className="w-28"
              inputMode="numeric"
              value={port}
              onChange={(e) => setPort(e.target.value.replace(/\D/g, ""))}
            />
          </Field>
        )}
        {dirty && (
          <div className="flex items-center gap-2 pb-2">
            <Checkbox
              id="sg-check-unsaved"
              checked={unsaved}
              onCheckedChange={(v) => setUnsaved(v === true)}
            />
            <Label htmlFor="sg-check-unsaved" className="font-normal">
              {t("flows.check.unsaved")}
            </Label>
          </div>
        )}
        <Button type="button" variant="outline" disabled={busy} onClick={() => void run()}>
          {t("flows.check.run")}
        </Button>
      </div>
      {error && <p className="text-sm text-destructive">{error}</p>}
      {c && result && (
        <div className="flex flex-col gap-1 text-sm" data-result={c.result}>
          <p
            className={cn(
              "font-medium",
              c.result === "deny" && "text-destructive",
              c.result === "allow" && "text-success-fg",
            )}
          >
            {t(`flows.check.result.${c.result}`)} — {result.asked}
          </p>
          {c.out && (
            <p className="text-xs">
              {t("flows.check.outSide", {
                vm: label(from, fromAddress),
                ip: c.from_ip ? `, ${c.from_ip}` : "",
              })}{" "}
              {sideText(t, c.out, "out")}
            </p>
          )}
          {c.in && (
            <p className="text-xs">
              {t("flows.check.inSide", {
                vm: label(to, toAddress),
                ip: c.to_ip ? `, ${c.to_ip}` : "",
              })}{" "}
              {sideText(t, c.in, "in")}
            </p>
          )}
          <p className="text-xs text-muted-foreground">{t("flows.check.scope")}</p>
        </div>
      )}
    </section>
  );
}
