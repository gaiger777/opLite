// 방금 생성하거나 교체한 접근 키(계획 195). 비밀 키는 이 창에만 있고 닫으면 다시 볼 수 없으므로 Esc나 바깥 누름으로 닫히지 않는다.
import { type RefObject } from "react";
import { useTranslation } from "react-i18next";

import type { CreatedKey, KeyAccess } from "@/buckets/buckets";
import { ConnectionGuide } from "@/buckets/ConnectionGuide";
import { CopyButton } from "@/components/CopyButton";
import { focusBack } from "@/components/focusBack";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";

export interface Handed {
  key: CreatedKey;
  /** 교체면 옛 키를 이만큼(시간) 더 쓸 수 있다. */
  overlap?: number;
  access: KeyAccess;
}

export function SecretDialog({
  bucket,
  handed: { key, overlap, access },
  returnFocus,
  onClose,
}: {
  bucket: string;
  handed: Handed;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const row = (label: string, value: string, copy: string) => (
    <div className="flex flex-col gap-1">
      <span className="text-sm font-medium">{label}</span>
      <div className="flex items-center gap-2">
        <Input
          readOnly
          aria-label={label}
          className="font-mono text-xs"
          value={value}
          onFocus={(e) => e.target.select()}
        />
        <CopyButton text={value} label={copy} />
      </div>
    </div>
  );
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent
        showCloseButton={false}
        size="lg"
        className="max-h-[90dvh] overflow-y-auto"
        onEscapeKeyDown={(e) => e.preventDefault()}
        onInteractOutside={(e) => e.preventDefault()}
        onCloseAutoFocus={(e) => focusBack(e, returnFocus)}
      >
        <DialogHeader>
          <DialogTitle>{t("buckets.secretTitle", { name: key.name })}</DialogTitle>
          <DialogDescription className="font-medium text-warning-fg">
            {t("buckets.secretOnce")}
          </DialogDescription>
        </DialogHeader>
        <div className="flex min-w-0 flex-col gap-4">
          {row(t("buckets.accessKey"), key.access_key, t("buckets.copyAccessKey"))}
          {row(t("buckets.secretKey"), key.secret_key, t("buckets.copySecretKey"))}
          {!key.applied && (
            <p role="status" className="text-sm text-warning-fg">
              {t("buckets.notApplied")}
            </p>
          )}
          {overlap !== undefined && (
            <p className="text-sm text-muted-foreground">
              {overlap > 0
                ? t("buckets.oldKeyFor", {
                    name: `${key.name}-old`,
                    // 옛 키의 만료가 겹치는 시간보다 이를 수 있다.
                    time: new Date(key.old_expires_at ?? 0).toLocaleString(),
                  })
                : t(key.applied ? "buckets.oldKeyStopped" : "buckets.oldKeyUntilApplied")}
            </p>
          )}
          <ConnectionGuide bucket={bucket} created={key} access={access} />
        </div>
        <DialogFooter>
          <Button onClick={onClose}>{t("buckets.saved")}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
