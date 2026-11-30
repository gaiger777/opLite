// VM 가져오기(OVA·ESXi)의 상태·오류·만든 VM 조각: 이전·가져오기 목록(`migrate/MigrationsPage`)과 가져오기 화면이 같이 쓴다.
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import type { VmImport } from "@/api/types";
import { Badge } from "@/components/ui/badge";
import { CREDENTIALS_LOST } from "@/imports/imports";

type ImportPhase = components["schemas"]["ImportPhase"];

const PHASE_VARIANT = {
  ready: "default",
  importing: "secondary",
  done: "outline",
  failed: "destructive",
} as const;

/** 가져오기 상태 */
export function ImportPhaseBadge({ phase }: { phase: ImportPhase }) {
  const { t } = useTranslation();
  return <Badge variant={PHASE_VARIANT[phase]}>{t(`imports.phase.${phase}`)}</Badge>;
}

/** 가져오기의 오류. ESXi 자격 증명이 사라진 오류는 무엇을 할지 알려 주는 문장으로 바꾼다. */
export function useImportError(imp: VmImport): string | null | undefined {
  const { t } = useTranslation();
  const error = imp.status.error;
  return error === CREDENTIALS_LOST ? t("imports.credentialsLost") : error;
}

/** 목록의 상태 아래 오류 */
export function ImportError({ imp }: { imp: VmImport }) {
  const error = useImportError(imp);
  return error ? (
    <div className="max-w-xs text-xs whitespace-normal break-words text-destructive">{error}</div>
  ) : null;
}

/** 만든 VM으로 가는 링크. 만들지 않았으면 "—", VM을 지웠으면 그렇다고 보인다. */
export function ImportedVm({ imp }: { imp: VmImport }) {
  const { t } = useTranslation();
  const vms = useList("vm");
  const id = imp.status.vm;
  if (!id) {
    return <>—</>;
  }
  const vm = vms.data?.find((v) => v.id === id);
  if (!vm) {
    return <>{vms.isSuccess ? t("imports.vmGone") : "—"}</>;
  }
  return (
    <Link to={`/vms/${encodeURIComponent(vm.name)}`} className="underline-offset-4 hover:underline">
      {vm.name}
    </Link>
  );
}
