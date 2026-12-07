// 유동 IP를 붙일 NIC 고르기(만들기 빠른 카드·붙이기 대화상자가 함께 씀)
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { Field } from "@/components/Field";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { type NicChoice, nicChoices, useFloatingIps, useRouted } from "@/routing/routing";

/** NIC 후보의 이름 `web #1 (tenant-a)` */
export function nicLabel(
  t: (key: string, values?: Record<string, unknown>) => string,
  c: NicChoice,
) {
  return t("fip.nicLabel", { vm: c.vm.name, n: c.index + 1, network: c.network });
}

/**
 * NIC 후보 고르기: 라우팅되는 NIC만 고를 수 있다. 막힌 NIC는 까닭을 붙여 고를 수 없게 보인다(서버의 409
 * `fip_not_routable`·`fip_in_use`를 미리 알린다). `vm.config`가 없는 VM은 서버가 403이므로 막는다.
 */
export function useNicChoices(network: string, self?: string) {
  const perms = usePermissions();
  const vms = useList("vm");
  const networks = useList("network");
  // 읽을 수 없는 라우터 뒤의 NIC도 서버가 알리는 `routed`로 고른다(리뷰 2 웹 I1).
  const routed = useRouted();
  const fips = useFloatingIps();
  const ready = vms.data && networks.data && routed.data && fips.data;
  const choices = ready
    ? nicChoices(network, vms.data!, networks.data!, routed.data!, fips.data!, self).map((c) =>
        c.reason || perms.has("vm.config", objectTarget("vm", c.vm))
          ? c
          : { ...c, reason: { key: "fip.why.denied" } },
      )
    : [];
  return { ready: !!ready, choices };
}

export function NicSelect({
  id,
  choices,
  value,
  optional,
  error,
  onChange,
}: {
  id: string;
  choices: NicChoice[];
  value: string;
  optional?: boolean;
  error?: string;
  onChange(value: string): void;
}) {
  const { t } = useTranslation();
  const usable = choices.some((c) => !c.reason);
  return (
    <>
      <Field
        id={id}
        label={t(optional ? "fip.attachOptional" : "fip.nic")}
        error={error}
        help={t("fip.nicHint")}
        info="fip.nic"
      >
        {(a11y) => (
          <NativeSelect
            id={id}
            className="w-full"
            value={value}
            onChange={(e) => onChange(e.target.value)}
            {...a11y}
          >
            <NativeSelectOption value="">
              {t(optional ? "fip.noAttach" : "fip.pickNic")}
            </NativeSelectOption>
            {choices.map((c) => (
              <NativeSelectOption
                key={`${c.vm.id}/${c.mac}`}
                value={`${c.vm.id}/${c.mac}`}
                disabled={!!c.reason}
              >
                {c.reason
                  ? t("fip.blockedNic", {
                      nic: nicLabel(t, c),
                      reason: t(c.reason.key, c.reason.values),
                    })
                  : nicLabel(t, c)}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
      </Field>
      {!usable && <p className="text-xs text-muted-foreground">{t("fip.noRoutableNic")}</p>}
    </>
  );
}

/** `vmId/mac` → 붙일 대상 */
export function targetOf(value: string): { vm: string; mac: string } | null {
  const at = value.indexOf("/");
  return at > 0 ? { vm: value.slice(0, at), mac: value.slice(at + 1) } : null;
}
