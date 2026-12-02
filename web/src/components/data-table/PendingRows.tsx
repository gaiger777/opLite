/**
 * 표를 읽는 동안 온 새 줄을 알리는 조용한 단추(계획 85 — `calm.ts`). 높이 없는 붙는 칸이라 자리를 차지하지 않고(표가 밀리지 않는다)
 * 긴 표를 아래까지 내려 읽어도 보인다. 표(또는 목록) 바로 위, `flex-col gap-2` 안에 둔다.
 */
export function PendingRows({ label, onShow }: { label: string | null; onShow(): void }) {
  return (
    <div className="pointer-events-none sticky top-2 z-20 -mb-2 flex h-0 justify-center">
      {label !== null && (
        <button
          type="button"
          data-slot="pending-rows"
          onClick={onShow}
          className="pointer-events-auto h-7 rounded-full border bg-popover px-3 text-xs font-medium whitespace-nowrap text-foreground shadow-md outline-none hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring"
        >
          {label}
        </button>
      )}
    </div>
  );
}
