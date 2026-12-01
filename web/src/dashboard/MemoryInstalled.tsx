// 메모리 장착 내역(사용자 피드백): 노드의 할당 막대는 운영체제가 쓸 수 있는 메모리(`memory_mib`, Linux MemTotal)에 대해 센다.
// 장착 용량(`memory_installed_mib`)을 알고 그보다 크면 ⓘ를 눌러 빠진 몫(kdump 예약·커널·펌웨어)을 본다.
import type { TFunction } from "i18next";
import { Info } from "lucide-react";
import { useTranslation } from "react-i18next";

import type { Node } from "@/api/types";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { formatCapacity } from "@/lib/format";

export interface MemoryBreakdown {
  installed: number;
  usable: number;
  /** kdump 예약(없으면 0) */
  kdump: number;
  /** 커널·펌웨어 = 장착 − 쓸 수 있음 − kdump(0 이상) */
  other: number;
}

/** 장착 용량을 모르거나 쓸 수 있는 값보다 크지 않으면 null */
export function memoryBreakdown(status: Node["status"]): MemoryBreakdown | null {
  const installed = status.memory_installed_mib ?? 0;
  const usable = status.memory_mib;
  if (installed <= usable) return null;
  const kdump = status.memory_kdump_mib ?? 0;
  return { installed, usable, kdump, other: Math.max(0, installed - usable - kdump) };
}

/** "장착 8 GiB · kdump 예약 320 MiB · 커널·펌웨어 276 MiB"(kdump가 없으면 그 조각을 뺀다) */
export function memoryInstalledText(t: TFunction, b: MemoryBreakdown): string {
  return t(b.kdump > 0 ? "home.memInstalledLine" : "home.memInstalledLineNoKdump", {
    installed: formatCapacity(b.installed),
    kdump: formatCapacity(b.kdump),
    other: formatCapacity(b.other),
  });
}

/** 할당 막대 옆 ⓘ: 누르면 장착 내역(터치·키보드로도 열린다) */
export function MemoryInstalled({ node, name }: { node?: Node; name: string }) {
  const { t } = useTranslation();
  const b = node ? memoryBreakdown(node.status) : null;
  if (!b) return null;
  const line = memoryInstalledText(t, b);
  return (
    <Popover>
      <PopoverTrigger asChild>
        <button
          type="button"
          aria-label={t("home.memInstalled", { node: name })}
          className="inline-flex size-5 shrink-0 items-center justify-center rounded-full text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Info aria-hidden className="size-3.5" />
        </button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-max max-w-80 gap-1 text-xs">
        <p className="font-medium tabular-nums">{line}</p>
        <p className="text-muted-foreground">
          {t("home.memInstalledNote", { usable: formatCapacity(b.usable) })}
        </p>
      </PopoverContent>
    </Popover>
  );
}
