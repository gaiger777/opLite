import { useId } from "react";

import { Switch } from "@/components/ui/switch";

/**
 * 목록 줄의 켬/끔 스위치(계획 85 틀 T1 규칙 3 — 표 안 스위치는 그 줄의 켬/끔뿐). 옆 글("켜짐"·"꺼짐", 지금 상태가 따로 있으면
 * `status` — "실행 중")은 `on`·`off`·`reserve` 가운데 가장 긴 글의 폭을 늘 차지해 상태가 바뀌어도 열 폭이 흔들리지 않는다. 바꾸는
 * 동안(`busy`)은 막는다. 지금 바꿀 수 없으면(`reason`) 스위치는 보이되 막히고 그 까닭을 풍선과 읽어 주기로 말한다.
 */
export function RowSwitch({
  checked,
  label,
  on,
  off,
  status,
  reserve = [],
  reason,
  busy = false,
  disabled = false,
  onChange,
}: {
  checked: boolean;
  /** 읽어 주기 이름("nightly 켜기") */
  label: string;
  on: string;
  off: string;
  /** 켬/끔 대신 옆에 보일 지금 상태("실행 중") */
  status?: string;
  /** 자리를 잡아 둘 다른 글(그 글이 될 수 있는 `status`들) */
  reserve?: readonly string[];
  /** 지금 바꿀 수 없는 까닭 */
  reason?: string | null;
  busy?: boolean;
  disabled?: boolean;
  onChange(next: boolean): void;
}) {
  const reasonId = useId();
  return (
    <span
      data-row-switch
      title={reason ?? undefined}
      className="inline-flex min-w-max items-center gap-2 whitespace-nowrap"
    >
      <Switch
        checked={checked}
        aria-label={label}
        aria-busy={busy || undefined}
        aria-describedby={reason ? reasonId : undefined}
        disabled={disabled || busy || !!reason}
        onCheckedChange={onChange}
      />
      <span aria-hidden className="inline-grid text-[13px] text-muted-foreground">
        <span className="col-start-1 row-start-1">{status ?? (checked ? on : off)}</span>
        {[on, off, ...reserve].map((text) => (
          <span key={text} className="invisible col-start-1 row-start-1">
            {text}
          </span>
        ))}
      </span>
      {reason && (
        <span id={reasonId} className="sr-only">
          {reason}
        </span>
      )}
    </span>
  );
}
