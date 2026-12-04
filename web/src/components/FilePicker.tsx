import { cn } from "cn";
import { FileUp, X } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import type { FieldA11y } from "@/components/Field";
import { Button } from "@/components/ui/button";
import { formatBytes } from "@/lib/format";

/**
 * 파일 하나 고르기(계획 85 진단 C15 — 브라우저 기본 "Choose File No file chosen" 대신): 끌어 놓는 칸 + "파일 고르기" 단추,
 * 고른 뒤에는 파일 이름과 크기. 진짜 `<input type="file">`은 눈에서만 감춰 두므로 이름표(`Field`의 `htmlFor={id}` 하나)·키보드
 * (Tab → Enter/Space)·화면 읽기가 그대로 닿는다. `Field`의 접근성 속성(`aria-describedby`·`aria-invalid`)을 그대로 넘긴다.
 */
export function FilePicker({
  id,
  file,
  onChange,
  accept,
  disabled,
  clearable = false,
  className,
  ...a11y
}: {
  id: string;
  file: File | null;
  onChange(file: File | null): void;
  /** 받을 확장자(`.iso`, `.ova,.ovf`)나 MIME 무늬(`image/*`) — 고른 파일도 끌어 놓은 파일도 이것으로 거른다 */
  accept?: string;
  disabled?: boolean;
  /** 고른 파일을 지우는 × 단추를 보인다(고르지 않은 채로 되돌릴 수 있는 폼 — OVA 올리기) */
  clearable?: boolean;
  className?: string;
} & FieldA11y) {
  const { t } = useTranslation();
  const input = useRef<HTMLInputElement>(null);
  const [over, setOver] = useState(false);
  const [rejected, setRejected] = useState(false);
  // `accept`의 무늬: 확장자(`.iso`)나 MIME(`image/*`, `application/x-tar`) — 브라우저의 `<input accept>`와 같다
  const accepts = (chosen: File) =>
    !accept ||
    accept
      .split(",")
      .map((pattern) => pattern.trim().toLowerCase())
      .filter(Boolean)
      .some((pattern) =>
        pattern.startsWith(".")
          ? chosen.name.toLowerCase().endsWith(pattern)
          : pattern.endsWith("/*")
            ? chosen.type.toLowerCase().startsWith(pattern.slice(0, -1))
            : chosen.type.toLowerCase() === pattern,
      );
  /** 고르거나 끌어 놓은 파일: 맞지 않으면 받지 않고 까닭을 보인다(고른 파일은 그대로). 고르기를 취소하면 그대로 둔다. */
  const take = (chosen: File | undefined) => {
    if (!chosen) {
      return;
    }
    const ok = accepts(chosen);
    setRejected(!ok);
    if (ok) {
      onChange(chosen);
    }
  };
  return (
    // 칸은 이름표가 아니다(이름표는 `Field`의 것 하나 — 칸의 글·고른 파일 이름이 입력의 이름에 섞이지 않게).
    // 칸을 누르면 입력을 대신 눌러 준다. 키보드·화면 읽기는 진짜 입력으로 간다.
    <div
      data-slot="file-picker"
      data-over={over ? "" : undefined}
      onClick={(e) => {
        if (!disabled && e.target !== input.current) {
          input.current?.click();
        }
      }}
      className={cn(
        "flex min-h-20 cursor-pointer flex-col items-center justify-center gap-1 rounded-lg border border-dashed px-4 py-3 text-center text-sm text-muted-foreground",
        "focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/40 hover:bg-muted/50 data-over:border-brand data-over:bg-brand-soft",
        a11y["aria-invalid"] && "border-destructive",
        disabled && "cursor-not-allowed opacity-60",
        className,
      )}
      onDragOver={(e) => {
        if (!disabled) {
          e.preventDefault();
          setOver(true);
        }
      }}
      // 칸 안의 글·아이콘 위를 지날 때도 dragleave가 온다 — 칸 밖으로 나갔을 때만 끈다(깜박임)
      onDragLeave={(e) => {
        if (!(e.relatedTarget instanceof Node) || !e.currentTarget.contains(e.relatedTarget)) {
          setOver(false);
        }
      }}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        if (!disabled) {
          take(e.dataTransfer.files[0]);
        }
      }}
    >
      <input
        ref={input}
        id={id}
        type="file"
        accept={accept}
        disabled={disabled}
        className="sr-only"
        onChange={(e) => {
          take(e.target.files?.[0]);
          // 같은 파일을 다시 골라도 change가 오게 비운다(고른 파일은 `file`이 들고 있다)
          e.target.value = "";
        }}
        {...a11y}
      />
      <FileUp aria-hidden className="size-5" />
      {file ? (
        <span className="flex max-w-full items-center gap-1 text-foreground">
          <span>
            <span className="font-medium break-all">{file.name}</span>
            <span className="text-muted-foreground tabular-nums"> · {formatBytes(file.size)}</span>
          </span>
          {clearable && !disabled && (
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t("filePicker.clear", { name: file.name })}
              onClick={(e) => {
                // 칸을 누른 것으로 치지 않는다(파일 고르기 창을 열지 않는다)
                e.stopPropagation();
                setRejected(false);
                onChange(null);
              }}
            >
              <X />
            </Button>
          )}
        </span>
      ) : (
        <span>{t("filePicker.drop")}</span>
      )}
      <span className="font-medium text-foreground underline underline-offset-4">
        {t(file ? "filePicker.change" : "filePicker.choose")}
      </span>
      <span role="status" className="text-xs text-destructive empty:hidden">
        {rejected ? t("filePicker.rejected", { accept }) : ""}
      </span>
    </div>
  );
}
