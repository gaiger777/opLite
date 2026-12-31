import { ShieldAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import type { Vm } from "@/api/types";
import { useClusterFeature } from "@/flows/feature";
import { isOpen, RANSOMWARE_GUARD, stateOf, useIncidents } from "@/ransomware/ransomware";

/** VM 상세의 알림 줄: 열린 랜섬웨어 인시던트가 있으면(네트워크가 끊긴 까닭일 수 있다) 알리고 그 화면으로 보낸다. */
export function VmRansomwareNotice({ vm }: { vm: Vm }) {
  const { t } = useTranslation();
  const incidents = useIncidents(useClusterFeature(RANSOMWARE_GUARD) === "yes");
  const found = incidents.data?.find((i) => i.spec.vm === vm.id && isOpen(i));
  if (!found) {
    return null;
  }
  const contained = stateOf(found) === "contained";
  return (
    <p
      role="status"
      className="flex flex-wrap items-center gap-x-2 gap-y-1 rounded-md border border-danger bg-danger-soft px-3 py-2 text-sm"
    >
      <ShieldAlert aria-hidden className="size-4 shrink-0" />
      {t(contained ? "vms.ransomware.contained" : "vms.ransomware.suspected")}
      <Link to={`/ransomware?open=${found.id}`} className="font-medium underline">
        {t("vms.ransomware.open")}
      </Link>
    </p>
  );
}
