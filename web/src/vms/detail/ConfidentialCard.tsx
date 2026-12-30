// VM 상세 개요의 "기밀 VM" 카드(계획 106 §7): 기술·켠 노드·예상 launch measurement(앞뒤 8자, 복사 단추로 전체)·host_data
// (TDX는 mrconfigid)·펌웨어 해시·확인. 값은 노드가 켤 때 셈한 기대값이라 "계산값 — 실기 검증 전" 배지를 단다. 꺼져 있으면
// "켜면 계산됨". ⓘ는 게스트에서 증명 보고서를 만들어 이 값과 견주는 법(도움말 패널).
import { useTranslation } from "react-i18next";

import { useList } from "@/api/live";
import type { Vm } from "@/api/types";
import { CopyButton } from "@/components/CopyButton";
import { InfoButton } from "@/components/InfoButton";
import { Section } from "@/components/Section";
import { StatusChip } from "@/components/StatusChip";
import { formatTime } from "@/lib/format";
import { stateHint } from "@/stateHints/stateHint";
import { shortHex, techLabel } from "@/vms/confidential";
import { Row } from "@/vms/detail/facts";

/** hex 값 한 칸: 앞뒤 8자와 전체를 복사하는 단추. 비면 `empty` */
function Hex({ value, label, empty }: { value: string; label: string; empty: string }) {
  const { t } = useTranslation();
  if (value === "") {
    return <span className="text-muted-foreground">{empty}</span>;
  }
  return (
    <span className="flex items-center gap-2">
      <span className="font-mono text-xs" title={value}>
        {shortHex(value)}
      </span>
      <CopyButton text={value} label={t("vms.cvm.copy", { name: label })} />
    </span>
  );
}

export function ConfidentialCard({ vm }: { vm: Vm }) {
  const { t, i18n } = useTranslation();
  const nodes = useList("node");
  const tech = vm.spec.confidential ?? vm.status.confidential?.tech;
  if (!tech) {
    return null;
  }
  const c = vm.status.confidential;
  const title = t("vms.cvm.title");
  const hostData = tech === "tdx" ? "MRCONFIGID" : "HOST_DATA";
  return (
    <Section
      title={title}
      card
      actions={<InfoButton topic="vms.confidential" label={title} line={t("vms.cvm.verifyHint")} />}
    >
      <dl className="flex flex-col divide-y divide-border/60 [&>div:first-child]:pt-0 [&>div:last-child]:pb-0">
        <Row label={t("vms.cvm.tech")}>
          <span className="flex flex-wrap items-center gap-2">
            {techLabel(tech)}
            {c && (
              <StatusChip tone="info" hint={t("vms.cvm.estimatedTitle")}>
                {t("vms.cvm.estimated")}
              </StatusChip>
            )}
          </span>
        </Row>
        {!c ? (
          <Row label={t("vms.cvm.measurement")}>
            <span className="text-muted-foreground">{t("vms.cvm.notStarted")}</span>
          </Row>
        ) : (
          <>
            <Row label={t("vms.cvm.node")}>
              {nodes.data?.find((n) => n.id === c.node)?.name ?? c.node}
              <span className="text-muted-foreground">
                {" · "}
                {formatTime(new Date(c.started_at), i18n.language)}
              </span>
            </Row>
            <Row label={t("vms.cvm.measurement")}>
              <Hex
                value={c.measurement}
                label={t("vms.cvm.measurement")}
                empty={t("vms.cvm.notComputed")}
              />
            </Row>
            <Row label={hostData}>
              <Hex value={c.host_data} label={hostData} empty="—" />
            </Row>
            <Row label={t("vms.cvm.firmware")}>
              <Hex value={c.firmware_sha256} label={t("vms.cvm.firmware")} empty="—" />
            </Row>
            <Row label={t("vms.cvm.vcpus")}>
              {c.vcpus}
              {c.policy && (
                <span className="text-muted-foreground">
                  {" · "}
                  {t("vms.cvm.policy", { policy: c.policy })}
                </span>
              )}
            </Row>
            <Row label={t("vms.cvm.verified")}>
              {c.verified === undefined || c.verified === null ? (
                <span className="text-muted-foreground">{t("vms.cvm.verifiedUnknown")}</span>
              ) : (
                <StatusChip
                  tone={c.verified ? "success" : "danger"}
                  hint={!c.verified && stateHint("cvm.verifiedNo")}
                >
                  {t(c.verified ? "vms.cvm.verifiedYes" : "vms.cvm.verifiedNo")}
                </StatusChip>
              )}
            </Row>
          </>
        )}
      </dl>
    </Section>
  );
}
