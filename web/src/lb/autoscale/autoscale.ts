// 부하 분산 자동 확장(계획 156)의 순수 도움 함수: 설정 폼의 값·검사(서버 `LbAutoscale::validate`와 같음), 최근 일의 글.
import type { TFunction } from "i18next";

import type { components } from "@/api/schema";
import type { LoadBalancer } from "@/lb/lb";

type Schemas = components["schemas"];
export type Autoscale = Schemas["LbAutoscale"];
export type AutoscaleEvent = Schemas["AutoscaleEvent"];

/** 서버 기본값 */
export const DEFAULTS = { max: 3, percent: 90, outMinutes: 5, inPercent: 50, inMinutes: 10 };

/** 폼의 값(글 입력 그대로) */
export interface AutoscaleForm {
  enabled: boolean;
  source: string;
  max: string;
  useCpu: boolean;
  cpu: string;
  useMemory: boolean;
  memory: string;
  outMinutes: string;
  inPercent: string;
  inMinutes: string;
}

export function autoscaleForm(a: Autoscale | undefined, only?: string): AutoscaleForm {
  const out = a?.scale_out;
  return {
    enabled: a?.enabled ?? true,
    source: a?.source ?? only ?? "",
    max: String(a?.max_clones ?? DEFAULTS.max),
    useCpu: a ? out?.cpu_percent !== undefined : true,
    cpu: String(out?.cpu_percent ?? DEFAULTS.percent),
    useMemory: out?.memory_percent !== undefined,
    memory: String(out?.memory_percent ?? DEFAULTS.percent),
    outMinutes: String(out?.minutes ?? DEFAULTS.outMinutes),
    inPercent: String(a?.scale_in?.percent ?? DEFAULTS.inPercent),
    inMinutes: String(a?.scale_in?.minutes ?? DEFAULTS.inMinutes),
  };
}

function int(text: string, min: number, max: number): number | null {
  const n = /^\d+$/.test(text.trim()) ? Number(text.trim()) : NaN;
  return n >= min && n <= max ? n : null;
}

/** 칸마다의 오류(번역 키) */
export type AutoscaleErrors = Partial<Record<keyof AutoscaleForm, string>>;

/** 칸마다의 오류와 보낼 설정 */
export function checkAutoscale(f: AutoscaleForm): {
  errors: AutoscaleErrors;
  value: Autoscale;
} {
  const errors: AutoscaleErrors = {};
  const read = (key: keyof AutoscaleForm, min: number, max: number, error: string) => {
    const n = int(String(f[key]), min, max);
    if (n === null) {
      errors[key] = `lbAutoscale.errors.${error}`;
    }
    return n ?? 0;
  };
  if (!f.source) {
    errors.source = "lbAutoscale.errors.source";
  }
  const max = read("max", 0, 32, "max");
  if (!f.useCpu && !f.useMemory) {
    errors.useCpu = "lbAutoscale.errors.metric";
  }
  const cpu = f.useCpu ? read("cpu", 1, 100, "percent") : undefined;
  const memory = f.useMemory ? read("memory", 1, 100, "percent") : undefined;
  const least = f.useMemory ? 3 : 1;
  const minutes = f.useMemory ? "memoryMinutes" : "minutes";
  const outMinutes = read("outMinutes", least, 60, minutes);
  const inMinutes = read("inMinutes", least, 60, minutes);
  const limit = Math.min(cpu || 100, memory || 100);
  const percent = read("inPercent", 1, limit - 1, "inPercent");
  return {
    errors,
    value: {
      enabled: f.enabled,
      source: f.source,
      max_clones: max,
      scale_out: {
        ...(cpu !== undefined && { cpu_percent: cpu }),
        ...(memory !== undefined && { memory_percent: memory }),
        minutes: outMinutes,
      },
      scale_in: { percent, minutes: inMinutes },
    },
  };
}

/** 복제할 수 있는 멤버 VM(id → 이름): NIC 멤버이고 이름이 보이는 것, 자동 확장이 만든 복제는 뺀다. */
export function sourceChoices(lb: LoadBalancer): [string, string][] {
  const clones = new Set((lb.status.autoscale?.clones ?? []).map((c) => c.vm));
  const out = new Map<string, string>();
  for (const m of lb.members) {
    if (m.vm && m.vm_name && !clones.has(m.vm)) {
      out.set(m.vm, m.vm_name);
    }
  }
  return [...out].sort((a, b) => a[1].localeCompare(b[1]));
}

/** 서버가 영어로 적은 까닭(`CPU average 95%, memory average 80%`, `max_clones is 1`)을 화면 말로 */
function detailText(t: TFunction, detail: string): string {
  return detail
    .split(", ")
    .map((part) => {
      const avg = /^(CPU|memory) average (\d+)%$/.exec(part);
      if (avg) {
        return t(`lbAutoscale.average.${avg[1] === "CPU" ? "cpu" : "memory"}`, { n: avg[2] });
      }
      const max = /^max_clones is (\d+)$/.exec(part);
      return max ? t("lbAutoscale.average.max", { n: max[1] }) : part;
    })
    .join(", ");
}

export function eventText(t: TFunction, e: AutoscaleEvent): string {
  return t(`lbAutoscale.event.${e.kind}`, { vm: e.vm, detail: detailText(t, e.detail) });
}
