// IP 지도 고르기(계획 124 §6.1): 네트워크의 IPv4 범위를 칸으로 그리고(쓰는 주소·게이트웨이·망·브로드캐스트는 누를 수 없음)
// 빈 칸을 누르면 그 주소를 칸에 넣는다. 칸 위에 올리면 몇 번 주소인지(`.37 / 192.168.10.37`)와 쓰는 VM을 보인다. 여러 대면
// 고른 주소부터 차례로 쓸 빈 주소를 밝히고 모자라면 알린다. 클러스터가 아는 주소만 보인다(LAN의 다른 장비는 모름).
import { useQuery } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import { call, useApi } from "@/api/client";
import { ListPending } from "@/components/ListPending";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogTitle,
} from "@/components/ui/dialog";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { cn } from "@/lib/utils";
import { blocks, type Cell, cells, GRID_WIDEST, parseCidr, shortBy } from "@/sdn/ipMap";

const STATE_CLASS: Record<Cell["state"], string> = {
  free: "bg-card hover:bg-accent cursor-pointer",
  picked: "bg-[var(--brand)] text-white cursor-pointer",
  used: "bg-muted-foreground/60 text-white",
  gateway: "bg-[var(--warning)] text-white",
  network: "bg-muted text-muted-foreground",
  broadcast: "bg-muted text-muted-foreground",
};

export function IpMapPicker({
  network,
  cidr,
  gateway = null,
  value = null,
  count = 1,
  onPick,
  onClose,
}: {
  /** 네트워크 이름이나 id */
  network: string;
  /** 볼 범위(없으면 서버가 첫 서브넷) */
  cidr?: string | null;
  /** 칸이 아는 게이트웨이(LAN 고정 범위 — 서버는 서브넷 게이트웨이만 안다) */
  gateway?: string | null;
  /** 지금 칸의 주소(밝힘) */
  value?: string | null;
  /** 여러 대면 그 수만큼 밝힌다 */
  count?: number;
  onPick(ip: string): void;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const api = useApi();
  const wide = cidr ? (parseCidr(cidr)?.prefix ?? 32) < GRID_WIDEST : false;
  const options = useMemo(() => (cidr && wide ? blocks(cidr) : []), [cidr, wide]);
  const [block, setBlock] = useState<string | null>(null);
  const shown = wide ? (block ?? options[0] ?? null) : (cidr ?? null);
  const query = useQuery({
    queryKey: ["networks", network, "ip-map", shown],
    queryFn: () =>
      call(
        api.GET("/networks/{key}/ip-map", {
          params: { path: { key: network }, ...(shown && { query: { cidr: shown } }) },
        }),
      ),
    staleTime: 5_000,
  });
  const [pick, setPick] = useState<string | null>(value);
  const [hover, setHover] = useState<Cell | null>(null);
  const map = query.data;
  const list = useMemo(
    () => (map ? cells(map.cidr, map.used, map.gateway ?? gateway, pick, count) : []),
    [map, gateway, pick, count],
  );
  const short = pick && count > 1 ? shortBy(list, count) : 0;
  const info = hover ?? list.find((c) => c.ip === pick) ?? null;
  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent size="xl" className="max-h-[90dvh] overflow-y-auto">
        <DialogTitle>{t("ipMap.title", { network })}</DialogTitle>
        <DialogDescription>{map?.managed ? t("ipMap.managed") : t("ipMap.lan")}</DialogDescription>
        {wide && (
          <label className="flex items-center gap-2 text-sm">
            {t("ipMap.block")}
            <NativeSelect value={shown ?? ""} onChange={(e) => setBlock(e.target.value)}>
              {options.map((b) => (
                <NativeSelectOption key={b} value={b}>
                  {b}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </label>
        )}
        {!map ? (
          <ListPending error={query.error ?? undefined} />
        ) : (
          <>
            <p className="min-h-5 text-sm" aria-live="polite" data-testid="ip-map-info">
              {info
                ? t(`ipMap.state.${info.state}`, {
                    label: info.label,
                    ip: info.ip,
                    vm: info.vm ?? t("ipMap.hiddenVm"),
                  })
                : t("ipMap.hint", { cidr: map.cidr })}
            </p>
            <div
              role="grid"
              aria-label={t("ipMap.grid", { cidr: map.cidr })}
              className="grid gap-px"
              style={{
                gridTemplateColumns: `repeat(${list.length > 64 ? 32 : 16}, minmax(0, 1fr))`,
              }}
            >
              {list.map((c) => {
                const free = c.state === "free" || c.state === "picked";
                const text = `${c.label} / ${c.ip}`;
                return free ? (
                  <button
                    key={c.ip}
                    type="button"
                    role="gridcell"
                    aria-label={text}
                    aria-selected={c.state === "picked"}
                    className={cn(
                      "h-6 rounded-sm border text-[10px] tabular-nums",
                      STATE_CLASS[c.state],
                    )}
                    onMouseEnter={() => setHover(c)}
                    onMouseLeave={() => setHover(null)}
                    onFocus={() => setHover(c)}
                    onClick={() => setPick(c.ip)}
                  >
                    {c.label.slice(c.label.lastIndexOf(".") + 1)}
                  </button>
                ) : (
                  <span
                    key={c.ip}
                    role="gridcell"
                    aria-disabled
                    aria-label={`${text} · ${t(`ipMap.kind.${c.state}`)}`}
                    title={c.vm ? `${text} · ${c.vm}` : text}
                    className={cn(
                      "flex h-6 items-center justify-center rounded-sm text-[10px] tabular-nums",
                      STATE_CLASS[c.state],
                    )}
                    onMouseEnter={() => setHover(c)}
                    onMouseLeave={() => setHover(null)}
                  >
                    {c.label.slice(c.label.lastIndexOf(".") + 1)}
                  </span>
                );
              })}
            </div>
            <ul className="flex flex-wrap gap-3 text-xs text-muted-foreground">
              {(["free", "picked", "used", "gateway", "network"] as const).map((k) => (
                <li key={k} className="flex items-center gap-1">
                  <span className={cn("inline-block size-3 rounded-sm border", STATE_CLASS[k])} />
                  {t(`ipMap.kind.${k}`)}
                </li>
              ))}
            </ul>
            {count > 1 && pick && (
              <p className="text-sm" data-level={short > 0 ? "error" : undefined}>
                {short > 0
                  ? t("ipMap.short", { count, short })
                  : t("ipMap.many", { count, start: pick })}
              </p>
            )}
            <p className="text-xs" data-level="warn">
              {t("ipMap.known")}
            </p>
          </>
        )}
        <DialogFooter>
          <Button type="button" variant="outline" onClick={onClose}>
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            disabled={!pick || short > 0}
            onClick={() => {
              if (pick) {
                onPick(pick);
                onClose();
              }
            }}
          >
            {t("ipMap.use")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/**
 * IP 맵 단추: 누르면 고르기 창을 연다. `cidr`가 없으면(서브넷이 있는 네트워크) 서버가 첫 서브넷을 보이고, LAN은 칸의 주소로 정한
 * 범위가 있어야 한다(없으면 단추가 꺼지고 까닭을 띄움).
 */
export function IpMapButton({
  needsRange = false,
  ...props
}: Omit<Parameters<typeof IpMapPicker>[0], "onClose"> & {
  /** 범위를 꼭 줘야 하는 네트워크(서브넷 없는 LAN) */
  needsRange?: boolean;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const off = needsRange && !props.cidr;
  return (
    <>
      <Button
        type="button"
        variant="outline"
        size="sm"
        disabled={off || !props.network}
        title={off ? t("ipMap.needAddress") : undefined}
        onClick={() => setOpen(true)}
      >
        {t("ipMap.open")}
      </Button>
      {open && <IpMapPicker {...props} onClose={() => setOpen(false)} />}
    </>
  );
}
