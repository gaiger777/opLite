// VM 만들기의 "강화 VM" 스위치(계획 104 §5): 용도 다음 머리 줄에 둔다. 켜면 UEFI·Secure Boot·TPM(폼 칸)과 암호화 칸을 채우고
// 잠근다(고급 서랍의 펌웨어·보안 칸, 암호화 칸 체크), 끄면 풀린다(채운 값은 그대로). 빈 VM 바탕만(템플릿 배포는 원본을 따름),
// 모든 노드가 `hardened-vm`을 알 때만 보인다. 빠진 칸(GPU 등)은 서버 미리 확인의 `hardened_requires`가 알린다.
import { ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { encryptionReady } from "@/encryption/model";
import { clusterHas } from "@/storage/san";
import { useBuilder } from "@/vmBuilder/context";
import { HARDENED_VM, hardenedFields } from "@/vms/hardened";

export function HardenedSwitch() {
  const { t } = useTranslation();
  const b = useBuilder();
  if (b.s.base.kind === "template" || !clusterHas(b.ctx.nodes, HARDENED_VM)) {
    return null;
  }
  const on = b.s.values.hardened;
  const blocked = !on && !encryptionReady(b.ctx.nodes);
  return (
    <div
      className="flex items-center gap-2"
      title={blocked ? t("vmBuilder.hardened.encryptionOff") : t("vmBuilder.hardened.hint")}
    >
      <ShieldCheck aria-hidden className="size-4 text-muted-foreground" />
      <Switch
        id="vb-hardened"
        aria-describedby="vb-hardened-hint"
        checked={on}
        disabled={b.busy || blocked}
        onCheckedChange={(next) => {
          b.record(
            next
              ? {
                  ...b.s,
                  values: { ...b.s.values, ...hardenedFields(b.s.values) },
                  encryption: b.s.encryption ?? { provider: "" },
                }
              : { ...b.s, values: { ...b.s.values, hardened: false } },
          );
          b.announce(t(next ? "vmBuilder.hardened.on" : "vmBuilder.hardened.off"));
        }}
      />
      <Label htmlFor="vb-hardened" className="text-sm">
        {t("vmBuilder.hardened.toggle")}
      </Label>
      <span id="vb-hardened-hint" className="sr-only">
        {blocked ? t("vmBuilder.hardened.encryptionOff") : t("vmBuilder.hardened.hint")}
      </span>
    </div>
  );
}
