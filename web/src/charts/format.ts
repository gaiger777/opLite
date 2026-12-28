import { formatBytes } from "@/lib/format";

// 차트(`TimeChart`, 따로 내려받음)도 쓰므로 react-query·API 없이 둔다.

/**
 * 값의 단위: CPU %, 메모리·용량 MiB, 디스크·네트워크 바이트/초, IOPS, CPU 수(용량 예측 — 논리 CPU도 vCPU로 센다),
 * GPU 온도 ℃·전력 W(계획 94-8), 개수(부하 분산의 연결·멤버 — 계획 178), 응답 시간 ms
 */
export type Unit =
  "percent" | "mib" | "bytesRate" | "opsRate" | "vcpu" | "celsius" | "watts" | "count" | "ms";

/** 값을 단위와 함께. 모르는 값(`null`)은 "—" */
export function formatValue(value: number | null | undefined, unit: Unit): string {
  if (value === null || value === undefined || !Number.isFinite(value)) {
    return "—";
  }
  switch (unit) {
    case "percent":
      return `${+value.toFixed(1)} %`;
    case "mib":
      return formatBytes(Math.max(0, value) * 1024 * 1024);
    case "bytesRate":
      return `${formatBytes(Math.max(0, value))}/s`;
    case "opsRate":
      return `${+value.toFixed(1)}/s`;
    case "vcpu":
      return `${+value.toFixed(1)} vCPU`;
    case "celsius":
      return `${+value.toFixed(1)} °C`;
    case "count":
      return String(+value.toFixed(1));
    case "ms":
      return `${+value.toFixed(1)} ms`;
    case "watts":
      return `${+value.toFixed(1)} W`;
  }
}
