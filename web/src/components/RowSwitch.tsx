import { Switch } from "@/components/ui/switch";

/**
 * 목록 줄의 켬/끔 스위치(계획 85 틀 T1 규칙 3 — 표 안 스위치는 그 줄의 켬/끔뿐). 옆 글("켜짐"·"꺼짐")은 두 글 중 긴 것의
 * 폭을 늘 차지해 켜고 꺼도 열 폭이 흔들리지 않는다. 바꾸는 동안(`busy`)은 막는다. 쓸 수 없으면(`disabled`) 글만 흐리게 남는다.
 */
export function RowSwitch({
  checked,
  label,
  on,
  off,
  busy = false,
  disabled = false,
  onChange,
}: {
  checked: boolean;
  /** 읽어 주기 이름("nightly 켜기") */
  label: string;
  on: string;
  off: string;
  busy?: boolean;
  disabled?: boolean;
  onChange(next: boolean): void;
}) {
  return (
    <span data-row-switch className="inline-flex items-center gap-2 whitespace-nowrap">
      <Switch
        checked={checked}
        aria-label={label}
        aria-busy={busy || undefined}
        disabled={disabled || busy}
        onCheckedChange={onChange}
      />
      <span aria-hidden className="inline-grid text-[13px] text-muted-foreground">
        <span className="col-start-1 row-start-1">{checked ? on : off}</span>
        <span className="invisible col-start-1 row-start-1">{on}</span>
        <span className="invisible col-start-1 row-start-1">{off}</span>
      </span>
    </span>
  );
}
