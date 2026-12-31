import { cn } from "cn";
import { useRef } from "react";

import type { FieldA11y } from "@/components/Field";

/** YAML 편집 칸: 줄 번호(문법 오류가 줄로 나온다)와 파일 끌어 놓기 */
export function YamlEditor({
  id,
  value,
  errorLine,
  onChange,
  onFiles,
  ...a11y
}: {
  id: string;
  value: string;
  /** 틀린 줄(1부터) */
  errorLine?: number;
  onChange(value: string): void;
  onFiles(files: readonly File[]): void;
} & FieldA11y) {
  const gutter = useRef<HTMLDivElement>(null);
  const lines = value.split("\n").length;
  return (
    <div
      className={cn(
        "flex h-[46svh] min-h-48 overflow-hidden rounded-lg border border-input font-mono text-xs leading-5 focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50",
        a11y["aria-invalid"] && "border-destructive",
      )}
    >
      <div
        ref={gutter}
        aria-hidden
        className="shrink-0 overflow-hidden border-r bg-muted/50 py-2 text-right text-muted-foreground select-none"
      >
        {/* 줄이 아주 많아도 칸은 하나다. 틀린 줄은 그 자리에 겹쳐 칠한다(줄 높이 1.25rem). */}
        <div className="relative px-2 whitespace-pre tabular-nums">
          {Array.from({ length: lines }, (_, i) => i + 1).join("\n")}
          {errorLine !== undefined && errorLine <= lines && (
            <span
              className="absolute inset-x-0 bg-danger-soft px-2 font-semibold text-danger-fg"
              style={{ top: `${(errorLine - 1) * 1.25}rem` }}
            >
              {errorLine}
            </span>
          )}
        </div>
      </div>
      <textarea
        id={id}
        wrap="off"
        spellCheck={false}
        autoComplete="off"
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onScroll={(e) => {
          if (gutter.current) {
            gutter.current.scrollTop = e.currentTarget.scrollTop;
          }
        }}
        onDragOver={(e) => {
          if (e.dataTransfer.types.includes("Files")) {
            e.preventDefault();
          }
        }}
        onDrop={(e) => {
          if (e.dataTransfer.files.length > 0) {
            e.preventDefault();
            onFiles([...e.dataTransfer.files]);
          }
        }}
        className="min-w-0 flex-1 resize-none overflow-auto bg-transparent px-2.5 py-2 whitespace-pre outline-none disabled:opacity-50"
        {...a11y}
      />
    </div>
  );
}
