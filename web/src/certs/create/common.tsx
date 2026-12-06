// 인증서 만들기 흐름(CX-8 — 인증서·ACME 계정·DNS 공급자)이 함께 쓰는 조각: 이름 규칙, 글 상자 모양, 이름표 붙은 체크 상자.
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";

/** 서버의 이름 규칙(옛 대화상자 그대로) */
export const NAME = /^[a-z0-9][a-z0-9-]{0,62}$/;

export const TEXTAREA =
  "w-full min-w-0 rounded-lg border border-input bg-transparent px-2.5 py-1 font-mono text-xs break-all outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50 dark:bg-input/30";

export function Check({
  id,
  checked,
  onChange,
  children,
}: {
  id: string;
  checked: boolean;
  onChange(v: boolean): void;
  children: React.ReactNode;
}) {
  return (
    <div className="flex items-center gap-2">
      <Checkbox id={id} checked={checked} onCheckedChange={(v) => onChange(v === true)} />
      <Label htmlFor={id} className="font-normal">
        {children}
      </Label>
    </div>
  );
}

/** 빠른 카드 입력 칸: 위끝을 맞춘 격자(공유 카드의 줄은 아래끝 맞춤이라 설명 길이가 다르면 칸이 들쭉날쭉하다). 한 줄 전체는 `col-span-full`. */
export const FIELDS = "grid items-start gap-3 sm:grid-cols-[repeat(auto-fit,minmax(13rem,1fr))]";
