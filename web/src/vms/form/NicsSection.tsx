import { Plus, X } from "lucide-react";
import { useTranslation } from "react-i18next";

import type { Network, NicSpec, SecurityGroup } from "@/api/types";
import { Field } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { Card, CardAction, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { objectTarget } from "@/auth/permissions";
import { usePermissions } from "@/auth/usePermissions";
import { NetworkGuideButton } from "@/networks/guide/NetworkGuideButton";
import { ipamNetwork, isSdnNetwork, splitList, subnetModes } from "@/sdn/ips";
import {
  allowedAddresses,
  hasQos,
  MAX_NICS,
  type NicRow,
  type QosRow,
  type VmFormValues,
} from "@/vms/form";
import { type DeviceMode, liveRemovable, savedCount } from "@/vms/hotplug";
import { NicIpNotice } from "@/vms/NicIpNotice";

/** 더하기 단추가 넣는 빈 줄(하드웨어 탭의 "+ 네트워크 카드"도 같은 줄을 넣는다) */
export const NEW_NIC: NicRow = {
  network: "user",
  model: "virtio",
  mac: "",
  securityGroups: [],
  ips: "",
};

/**
 * 네트워크 카드 행. 실행 중(`live`)에는 끝에 붙이기, 실행 중 붙인 것을 끝에서부터 떼기, 보안 그룹 바꾸기만 한다.
 * SDN 네트워크(계획 65)의 NIC는 주소 칸(비면 자동)이 있고 보안 그룹을 걸 수 없다(포트 보안만, 계획 66에 옴). 켜진 VM의
 * 있던 NIC 주소는 모든 노드가 `live-nic-ip`를 알 때만 바꿀 수 있다(`liveIps`, 계획 128 — 아니면 서버 409 `vm_running`).
 */
export function NicsSection({
  values,
  errors,
  onChange,
  onRowsChange,
  networks,
  securityGroups,
  mode,
  saved,
  boot,
  template = false,
  noTc = null,
  liveIps = false,
}: {
  values: VmFormValues;
  errors: Record<string, string>;
  onChange: (patch: Partial<VmFormValues>) => void;
  /** 행을 넣거나 뺀다. 행 번호로 단 오류가 다른 행을 가리키므로 오류도 지운다. */
  onRowsChange: (nics: NicRow[]) => void;
  networks: Network[] | undefined;
  securityGroups: SecurityGroup[] | undefined;
  /**
   * NIC를 바꾸는 방식(`deviceMode`). `locked`(하드웨어 기록이 없는 실행 중 VM): 개수·순서·MAC은 서버가 바꾸지
   * 않는다. `restart`: 네트워크·모델도 바꾸지 못한다(보안 그룹만).
   */
  mode: DeviceMode;
  /** 저장된(도는 QEMU에 붙은) NIC. `live`에서만 본다. */
  saved: readonly NicSpec[];
  /** 켤 때 단 NIC 수. 그 뒤의 것만 실행 중에 뗄 수 있다. */
  boot: number;
  /** 템플릿을 고친다: 서버가 템플릿의 주소를 늘 지우므로 주소 칸을 보이지 않는다(리뷰 1 #9). */
  template?: boolean;
  /**
   * 단순 NIC의 속도 제한(tap의 tc)을 걸 수 없는 곳: 고른 노드의 이름, 노드를 고르지 않았는데 tc가 되는 노드가 없으면 빈 글,
   * 걸 수 있으면 null(리뷰 2 웹 m2 — 서버 409 `qos_unsupported`를 미리 알림).
   */
  noTc?: string | null;
  /** 켜진 VM의 있던 NIC 주소를 바꿀 수 있다(모든 노드가 `live-nic-ip`, 계획 128). 바꾸면 알림과 게스트 명령을 보인다. */
  liveIps?: boolean;
}) {
  const { t } = useTranslation();
  const perms = usePermissions();
  const locked = mode === "locked" || mode === "restart";
  const live = mode === "live";
  const savedRows = live
    ? savedCount(
        values.nics,
        saved,
        (n, s) =>
          n.network === s.network && n.model === s.model && n.mac.toLowerCase() === (s.mac ?? ""),
      )
    : 0;
  const setNic = (i: number, patch: Partial<NicRow>) =>
    onChange({ nics: values.nics.map((n, j) => (j === i ? { ...n, ...patch } : n)) });
  return (
    // 줄의 칸 수는 이 카드의 폭을 따른다(편집 화면은 넓게, 하드웨어 탭의 옆 서랍은 두 칸씩)
    <Card className="@container">
      <CardHeader>
        <CardTitle>{t("vms.nics")}</CardTitle>
        <CardAction>
          <NetworkGuideButton topic="overview" />
        </CardAction>
      </CardHeader>
      <CardContent className="flex flex-col gap-3">
        {mode === "locked" && (
          <p className="text-sm text-muted-foreground">{t("vmForm.nicsRunning")}</p>
        )}
        {live && <p className="text-sm text-muted-foreground">{t("vmForm.nicsLive")}</p>}
        {values.nics.map((nic, i) => {
          // 도는 장치: 네트워크·모델·MAC은 바꾸지 못한다(보안 그룹은 된다).
          const fixed = mode === "restart" || (live && i < savedRows);
          const net = networks?.find((n) => n.name === nic.network);
          const sdn = isSdnNetwork(net);
          // 서브넷이 있는 네트워크(SDN이든 아니든 — 계획 107)는 주소를 네트워크가 정한다: 주소 칸이 보인다.
          const ipam = ipamNetwork(net);
          // 켜진 VM의 저장된 NIC(같은 MAC·네트워크)는 `liveIps`일 때만 주소를 바꿀 수 있다(옛 주소를 함께 받는 전환, 계획
          // 128). 주소가 하나도 없던 NIC에는 늘 줄 수 있다(그 포트는 꺼져 있었다 — 리뷰 2 N-4).
          const savedNic = saved.find(
            (s) => s.network === nic.network && (s.mac ?? "") === nic.mac.toLowerCase(),
          );
          const stored = savedNic !== undefined;
          const bare = stored && !savedNic.ips?.length;
          const ipsFixed = mode !== "free" && stored && !bare && !liveIps;
          // 켜진 채 있던 주소를 바꾼다(빈 칸은 지금 주소를 둔다).
          const changing =
            mode !== "free" &&
            stored &&
            !bare &&
            liveIps &&
            splitList(nic.ips).length > 0 &&
            splitList(nic.ips).join(",") !== (savedNic.ips ?? []).join(",");
          const removable = live ? liveRemovable(i, savedRows, boot) : !locked;
          return (
            <fieldset
              key={i}
              aria-label={t("vmForm.nicN", { n: i + 1 })}
              className="grid grid-cols-2 items-end gap-2 rounded-md border p-3 @3xl:grid-cols-4"
            >
              <Field id={`nic-${i}-network`} label={t("vms.network")} info="vmForm.nicNetwork">
                <NativeSelect
                  id={`nic-${i}-network`}
                  className="w-full"
                  disabled={fixed}
                  value={nic.network}
                  // `user` 네트워크(QEMU NAT)에는 보안 그룹을 걸 수 없다(SDN 네트워크는 계획 66부터 OVN ACL로 건다).
                  // 주소는 네트워크마다다.
                  onChange={(e) =>
                    setNic(
                      i,
                      e.target.value === "user"
                        ? { network: e.target.value, securityGroups: [], ips: "", qos: undefined }
                        : { network: e.target.value, ips: "" },
                    )
                  }
                >
                  <NativeSelectOption value="user">{t("vmForm.userNetwork")}</NativeSelectOption>
                  {networks?.map((n) => (
                    <NativeSelectOption key={n.id} value={n.name}>
                      {n.name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              </Field>
              <Field id={`nic-${i}-model`} label={t("vms.model")} info="vmForm.nicModel">
                <NativeSelect
                  id={`nic-${i}-model`}
                  className="w-full"
                  disabled={fixed}
                  value={nic.model}
                  onChange={(e) => setNic(i, { model: e.target.value as NicRow["model"] })}
                >
                  <NativeSelectOption value="virtio">
                    {t("vmForm.nicModelVirtio")}
                  </NativeSelectOption>
                  <NativeSelectOption value="e1000e">
                    {t("vmForm.nicModelE1000e")}
                  </NativeSelectOption>
                </NativeSelect>
              </Field>
              <Field
                id={`nic-${i}-mac`}
                label={t("vms.mac")}
                error={errors[`nics.${i}.mac`]}
                info="vmForm.nicMac"
              >
                {(a11y) => (
                  <Input
                    id={`nic-${i}-mac`}
                    {...a11y}
                    placeholder={t("vmForm.macAuto")}
                    disabled={locked || fixed}
                    value={nic.mac}
                    onChange={(e) => setNic(i, { mac: e.target.value })}
                  />
                )}
              </Field>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                aria-label={t("vmForm.removeNic", { n: i + 1 })}
                disabled={!removable}
                onClick={() => onRowsChange(values.nics.filter((_, j) => j !== i))}
              >
                <X />
              </Button>
              {/* 멀티큐(계획 139-1): tap이 있는 virtio NIC만. 큐 수는 켤 때 정해지므로 켜진 VM의 저장된 NIC는 바꾸지 못한다. */}
              {nic.model === "virtio" && nic.network !== "user" && (
                <Field
                  id={`nic-${i}-queues`}
                  label={t("vmForm.nicQueues")}
                  error={errors[`nics.${i}.queues`]}
                  help={t(
                    mode !== "free" && stored ? "vmForm.nicQueuesRunning" : "vmForm.nicQueuesHint",
                  )}
                  info="vmForm.nicQueues"
                >
                  {(a11y) => (
                    <Input
                      id={`nic-${i}-queues`}
                      {...a11y}
                      inputMode="numeric"
                      autoComplete="off"
                      placeholder="1"
                      disabled={locked || (mode !== "free" && stored)}
                      value={nic.queues ?? ""}
                      onChange={(e) => setNic(i, { queues: e.target.value })}
                    />
                  )}
                </Field>
              )}
              {ipam && (
                <div className="col-span-full flex flex-col gap-1.5">
                  {!template && (
                    <Field
                      id={`nic-${i}-ips`}
                      label={t("vmForm.nicIps")}
                      error={errors[`nics.${i}.ips`]}
                      // 저장된 NIC를 비워 보내면 서버가 지금 주소를 둔다(새 NIC만 자동으로 받는다).
                      help={t(
                        ipsFixed
                          ? "vmForm.nicIpsRunning"
                          : mode !== "free" && stored && !bare
                            ? "vmForm.nicIpsLive"
                            : bare && mode !== "free"
                              ? "vmForm.nicIpsGiveRunning"
                              : stored
                                ? "vmForm.nicIpsKeepHint"
                                : "vmForm.nicIpsHint",
                      )}
                    >
                      {(a11y) => (
                        <Input
                          id={`nic-${i}-ips`}
                          {...a11y}
                          placeholder={stored ? undefined : t("vmForm.nicIpsAuto")}
                          disabled={ipsFixed}
                          value={nic.ips}
                          onChange={(e) => setNic(i, { ips: e.target.value })}
                        />
                      )}
                    </Field>
                  )}
                  {changing && !template && <NicIpNotice network={net} ips={splitList(nic.ips)} />}
                  {!template && (
                    <NicAllowed
                      index={i}
                      nic={nic}
                      // 넣거나 넓히려면 그 네트워크의 `network.config`(계획 139-2 — 서버 403). 없으면 값만 보인다.
                      writable={!!net && perms.has("network.config", objectTarget("network", net))}
                      error={errors[`nics.${i}.allowedAddresses`]}
                      onChange={(allowed) => setNic(i, { allowedAddresses: allowed })}
                    />
                  )}
                  {subnetModes(net).length > 0 && (
                    <p className="text-xs text-muted-foreground">
                      {t("vmForm.nicSubnets", {
                        subnets: subnetModes(net)
                          .map((m) =>
                            t("vmForm.nicSubnet", {
                              cidr: m.cidr,
                              mode: t(m.dhcp ? "vmForm.subnetDhcp" : "vmForm.subnetStatic"),
                            }),
                          )
                          .join(", "),
                      })}
                    </p>
                  )}
                  <p className="text-xs text-muted-foreground">{t("vmForm.sdnPortSecurity")}</p>
                </div>
              )}
              {nic.network !== "user" && (
                <NicQos
                  index={i}
                  qos={nic.qos}
                  sdn={sdn}
                  noTc={noTc}
                  errors={errors}
                  onChange={(qos) => setNic(i, { qos })}
                />
              )}
              {nic.network !== "user" && (
                <NicGroups
                  index={i}
                  chosen={nic.securityGroups}
                  groups={securityGroups}
                  error={errors[`nics.${i}.securityGroups`]}
                  onChange={(chosen) => setNic(i, { securityGroups: chosen })}
                />
              )}
            </fieldset>
          );
        })}
        {!locked && values.nics.length < MAX_NICS && (
          <div>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => onRowsChange([...values.nics, { ...NEW_NIC }])}
            >
              <Plus />
              {t("vmForm.addNic")}
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  );
}

/**
 * NIC 하나의 허용 주소(계획 139-2): 포트 보안이 제 주소 밖에서 더 받는 대역(쉼표로 여럿). 값이 있으면 경고 글을 보인다. 그
 * 네트워크의 `network.config`가 없으면 칸을 막는다(서버도 403).
 */
function NicAllowed({
  index,
  nic,
  writable,
  error,
  onChange,
}: {
  index: number;
  nic: NicRow;
  writable: boolean;
  error: string | undefined;
  onChange: (allowed: string) => void;
}) {
  const { t } = useTranslation();
  const id = `nic-${index}-allowed`;
  return (
    <>
      <Field
        id={id}
        label={t("vmForm.nicAllowed")}
        error={error}
        help={t(writable ? "vmForm.nicAllowedHint" : "vmForm.nicAllowedNoPermission")}
      >
        {(a11y) => (
          <Input
            id={id}
            {...a11y}
            autoComplete="off"
            placeholder={writable ? "10.0.0.0/8, 0.0.0.0/0" : undefined}
            disabled={!writable}
            value={nic.allowedAddresses ?? ""}
            onChange={(e) => onChange(e.target.value)}
          />
        )}
      </Field>
      {allowedAddresses(nic).length > 0 && (
        <p role="status" className="text-xs text-warning-fg">
          {t("vmForm.nicAllowedWarning")}
        </p>
      )}
    </>
  );
}

/**
 * NIC 하나의 QoS(계획 67 §8): 보내기·받기 속도(Mbit/s)·버스트(kbit)·DSCP. 속도 제한은 폴리싱(넘으면 버림)이고 실행 중에도
 * 바뀐다. DSCP는 SDN NIC만(단순 NIC는 tap의 tc라 속도만 — 칸이 막히고 까닭을 보인다). 값이 있으면 펼쳐 보인다.
 */
function NicQos({
  index,
  qos,
  sdn,
  noTc,
  errors,
  onChange,
}: {
  index: number;
  qos: QosRow | undefined;
  sdn: boolean;
  noTc: string | null;
  errors: Record<string, string>;
  onChange: (qos: QosRow) => void;
}) {
  const { t } = useTranslation();
  const value = qos ?? { out: "", in: "", burst: "", dscp: "" };
  const field = (key: keyof QosRow, label: string, disabled = false, hint?: string) => (
    <Field
      id={`nic-${index}-qos-${key}`}
      label={label}
      error={errors[`nics.${index}.qos.${key}`]}
      help={hint}
    >
      {(a11y) => (
        <Input
          id={`nic-${index}-qos-${key}`}
          inputMode="numeric"
          autoComplete="off"
          disabled={disabled}
          value={value[key]}
          onChange={(e) => onChange({ ...value, [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  return (
    <details className="col-span-full" open={hasQos(qos)}>
      <summary className="cursor-pointer text-sm font-medium">{t("vmForm.qos.title")}</summary>
      <div className="mt-2 grid grid-cols-2 gap-2 sm:grid-cols-4">
        {field("out", t("vmForm.qos.out"))}
        {field("in", t("vmForm.qos.in"))}
        {field("burst", t("vmForm.qos.burst"), false, t("vmForm.qos.burstHint"))}
        {field(
          "dscp",
          t("vmForm.qos.dscp"),
          !sdn && value.dscp === "",
          sdn ? undefined : t("vmForm.qos.dscpSdnOnly"),
        )}
      </div>
      <p className="mt-1 text-xs text-muted-foreground">{t("vmForm.qos.hint")}</p>
      {!sdn && noTc !== null && (value.out.trim() !== "" || value.in.trim() !== "") && (
        <p role="status" className="mt-1 text-xs text-warning-fg">
          {noTc === "" ? t("vmForm.qos.noTcAnywhere") : t("vmForm.qos.noTc", { node: noTc })}
        </p>
      )}
    </details>
  );
}

/** NIC 하나의 보안 그룹 고르기. 고른 차례대로 규칙을 본다. */
function NicGroups({
  index,
  chosen,
  groups,
  error,
  onChange,
}: {
  index: number;
  chosen: string[];
  groups: SecurityGroup[] | undefined;
  error: string | undefined;
  onChange: (chosen: string[]) => void;
}) {
  const { t } = useTranslation();
  // 목록을 아직 읽지 못했어도 이미 건 그룹은 보인다.
  const names = [...new Set([...(groups ?? []).map((g) => g.name), ...chosen])].sort();
  const errorId = `nic-${index}-groups-error`;
  return (
    <div
      role="group"
      aria-label={t("vmForm.nicGroups", { n: index + 1 })}
      {...(error && { "aria-describedby": errorId })}
      className="col-span-full flex flex-col gap-1.5"
    >
      <span className="text-sm font-medium">{t("vmForm.securityGroups")}</span>
      {names.length === 0 ? (
        <p className="text-xs text-muted-foreground">{t("vmForm.noSecurityGroups")}</p>
      ) : (
        <div className="flex flex-wrap gap-x-4 gap-y-2">
          {names.map((name) => {
            const id = `nic-${index}-group-${name}`;
            return (
              <div key={name} className="flex items-center gap-2">
                <Checkbox
                  id={id}
                  checked={chosen.includes(name)}
                  onCheckedChange={(on) =>
                    onChange(on === true ? [...chosen, name] : chosen.filter((g) => g !== name))
                  }
                />
                <Label htmlFor={id}>{name}</Label>
              </div>
            );
          })}
        </div>
      )}
      {error && (
        <p id={errorId} className="text-xs text-destructive">
          {t(error)}
        </p>
      )}
    </div>
  );
}
