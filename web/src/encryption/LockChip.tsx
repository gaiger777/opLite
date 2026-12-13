import { Lock } from "lucide-react";
import { useTranslation } from "react-i18next";

import { Badge } from "@/components/ui/badge";
import { encryptionProvider, isEncrypted } from "@/encryption/model";

/** 암호화한 VM·볼륨의 자물쇠 칩(계획 103 §9). 평문이면 그리지 않는다. 풍선에 키 공급자 이름. */
export function LockChip({
  item,
  className,
}: {
  item: { spec: { encryption?: { provider?: string } | null } };
  className?: string;
}) {
  const { t } = useTranslation();
  if (!isEncrypted(item)) {
    return null;
  }
  return (
    <Badge
      variant="outline"
      className={className}
      title={t("encryption.chipTitle", { provider: encryptionProvider(item) || "—" })}
    >
      <Lock aria-hidden />
      {t("encryption.chip")}
    </Badge>
  );
}
