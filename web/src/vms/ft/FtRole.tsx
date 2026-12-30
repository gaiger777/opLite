// 목록의 "이중화(FT)" 칸: 이 줄이 Primary(실행 중인 쪽)인지 Secondary인지와 보호 상태. VM이 이중화가 아니면 "—".
import { useTranslation } from "react-i18next";

import type { Vm } from "@/api/types";
import { StatusChip } from "@/components/StatusChip";
import { Badge } from "@/components/ui/badge";
import { stateHint } from "@/stateHints/stateHint";
import { holdsFt } from "@/vms/ft/model";

export function FtRole({ vm, role }: { vm: Vm; role: "primary" | "secondary" }) {
  const { t } = useTranslation();
  if (!holdsFt(vm)) {
    return <span className="text-muted-foreground">—</span>;
  }
  const kind = vm.status.ft?.state.kind ?? "none";
  const state = t(`vms.ftList.state.${kind}`);
  return (
    <span className="inline-flex items-center gap-2">
      <Badge variant={role === "primary" ? "secondary" : "outline"}>
        {t(`vms.ftList.${role}`)}
      </Badge>
      <StatusChip
        tone={kind === "protected" ? "success" : "warning"}
        hint={kind !== "protected" && stateHint(`ft.${kind}`)}
      >
        {state}
      </StatusChip>
    </span>
  );
}
