// 목록의 노드 칸: 이중화한 VM이면 실행 노드 옆에 사본이 있는 보조 노드를, 보호되지 않으면 그 상태를 보인다.
import { useTranslation } from "react-i18next";

import type { Vm } from "@/api/types";
import { Badge } from "@/components/ui/badge";
import { holdsFt } from "@/vms/ft/model";

export function FtNode({
  vm,
  nodeName,
}: {
  vm: Vm;
  nodeName: (id: string | null | undefined) => string;
}) {
  const { t } = useTranslation();
  if (!holdsFt(vm)) {
    return null;
  }
  const ft = vm.status.ft;
  const kind = ft?.state.kind ?? "none";
  const state = t(`ft.state.${kind}`);
  return (
    <Badge
      variant="outline"
      className={kind === "protected" ? undefined : "text-warning-fg"}
      title={t("ft.listTitle", { state })}
    >
      {kind === "protected" && ft?.secondary
        ? t("ft.listSecondary", { node: nodeName(ft.secondary) })
        : state}
    </Badge>
  );
}
