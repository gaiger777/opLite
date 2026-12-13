import { useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { Search } from "lucide-react";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import type { FolderKind } from "@/api/types";
import { FormDialog } from "@/components/FormDialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { moveItems } from "@/folders/folders";
import {
  afterMove,
  announceMove,
  type MoveItem,
  MovePreviewBox,
  quotaOver,
} from "@/folders/MoveDialog";
import { useInventorySearch, useMovePreview } from "@/inventory/api";
import { KIND_ICON } from "@/inventory/ContentsPane";
import {
  type Chip,
  CHIPS,
  chipsOf,
  itemKind,
  memberKind,
  type SearchItem,
} from "@/inventory/model";

/** 옮길 수 없는 까닭(서버 `NotMovable.code`) → 문구 키 */
function reasonKey(code: string) {
  switch (code) {
    case "already_here":
      return "inventory.add.already";
    case "wrong_kind":
      return "inventory.add.wrongKind";
    case "forbidden":
      return "inventory.add.forbidden";
    default:
      return "inventory.add.cannot";
  }
}

/**
 * 자원 추가(설계 §5 흐름 1): 서버 찾기(이름, 종류 칩, 지금 폴더 거르기)로 고르고, 줄마다 옮길 수 있나(서버 판정 `movable_to`),
 * 아래에 미리 보기(할당량 전·후, 권한을 잃는 사람), "n개 옮기기". 브라우저는 전체 목록을 받지 않는다.
 */
export function AddResourcesDialog({
  folder,
  name,
  kind,
  onClose,
}: {
  /** 대상 폴더 id */
  folder: string;
  name: string;
  kind: FolderKind | null;
  onClose(): void;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const chips = chipsOf(kind);
  const [chip, setChip] = useState<Chip | null>(null);
  const [where, setWhere] = useState<"any" | "top">("any");
  const [text, setText] = useState("");
  const [q, setQ] = useState("");
  useEffect(() => {
    const timer = setTimeout(() => setQ(text.trim()), 250);
    return () => clearTimeout(timer);
  }, [text]);
  const kinds = chip ? CHIPS[chip] : chips.flatMap((c) => CHIPS[c]);
  const search = useInventorySearch(q, {
    kinds,
    movableTo: folder,
    topOnly: where === "top",
    limit: 50,
  });
  const [chosen, setChosen] = useState<ReadonlyMap<string, MoveItem>>(new Map());
  const items = [...chosen.values()];
  const preview = useMovePreview(folder, items);
  const over = quotaOver(preview.data);
  const rows = search.data ?? [];

  const toItem = (r: SearchItem): MoveItem => ({
    kind: memberKind(r),
    key: r.name,
    id: r.id,
    name: r.name,
    folder: r.folder ?? null,
  });
  const toggle = (r: SearchItem, on: boolean) =>
    setChosen((prev) => {
      const next = new Map(prev);
      if (on) {
        next.set(r.id, toItem(r));
      } else {
        next.delete(r.id);
      }
      return next;
    });

  async function submit() {
    const results = await moveItems(
      folder,
      items.map(({ kind, key }) => ({ kind, key })),
    );
    await afterMove(queryClient, items);
    announceMove(t, name, results);
  }

  const chipButton = (value: Chip | null, label: string) => (
    <Button
      key={value ?? "all"}
      type="button"
      size="xs"
      variant="outline"
      aria-pressed={chip === value}
      className={cn("rounded-full", chip === value && "bg-brand-soft text-brand-fg")}
      onClick={() => setChip(value)}
    >
      {label}
    </Button>
  );

  return (
    <FormDialog
      title={t("inventory.add.title", { name })}
      description={t("inventory.add.description", { name })}
      submitLabel={
        items.length > 0 ? t("inventory.move.submit", { count: items.length }) : t("folders.move")
      }
      submitDisabled={items.length === 0 || over || preview.isFetching}
      className="sm:max-w-3xl"
      onClose={onClose}
      onSubmit={submit}
    >
      <div className="flex flex-wrap items-center gap-2">
        <div className="relative min-w-48 flex-1">
          <Search
            className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
            aria-hidden
          />
          <Input
            type="search"
            aria-label={t("inventory.add.search")}
            placeholder={t("inventory.add.search")}
            value={text}
            onChange={(e) => setText(e.target.value)}
            className="pl-8"
          />
        </div>
        <div role="group" aria-label={t("inventory.kindFilter")} className="flex flex-wrap gap-1">
          {chips.length > 1 && chipButton(null, t("inventory.all"))}
          {chips.map((c) => chipButton(c, t(`inventory.chip.${c}`)))}
        </div>
        <div role="group" aria-label={t("inventory.add.where")} className="flex flex-wrap gap-1">
          {(["any", "top"] as const).map((w) => (
            <Button
              key={w}
              type="button"
              size="xs"
              variant="outline"
              aria-pressed={where === w}
              className={cn("rounded-full", where === w && "bg-brand-soft text-brand-fg")}
              onClick={() => setWhere(w)}
            >
              {t(`inventory.add.whereOf.${w}`)}
            </Button>
          ))}
        </div>
      </div>
      <div className="max-h-[40svh] overflow-y-auto rounded-lg border">
        <table className="w-full text-sm" aria-label={t("inventory.add.results")}>
          <thead className="sticky top-0 bg-muted text-left text-xs text-muted-foreground">
            <tr>
              <th className="w-10 px-3 py-2">
                <span className="sr-only">{t("inventory.add.choose")}</span>
              </th>
              <th className="px-2 py-2 font-medium">{t("common.name")}</th>
              <th className="px-2 py-2 font-medium">{t("inventory.kind")}</th>
              <th className="hidden px-2 py-2 font-medium sm:table-cell">
                {t("inventory.add.current")}
              </th>
              <th className="px-2 py-2 font-medium">{t("inventory.add.movable")}</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 && (
              <tr>
                <td colSpan={5} className="px-3 py-6 text-center text-muted-foreground">
                  {search.isPending ? t("common.loading") : t("inventory.noMatch")}
                </td>
              </tr>
            )}
            {rows.map((r) => {
              const k = itemKind(r);
              const Icon = KIND_ICON[k];
              const able = r.movable === true;
              const reason =
                typeof r.movable === "object" && r.movable ? t(reasonKey(r.movable.code)) : null;
              const id = `add-${r.id}`;
              return (
                <tr key={r.id} className={cn("border-t", chosen.has(r.id) && "bg-brand-soft/60")}>
                  <td className="px-3 py-1.5">
                    <Checkbox
                      id={id}
                      checked={chosen.has(r.id)}
                      disabled={!able}
                      aria-label={t("inventory.add.chooseNamed", { name: r.name })}
                      onCheckedChange={(v) => toggle(r, v === true)}
                    />
                  </td>
                  <td className="max-w-48 px-2 py-1.5">
                    <label htmlFor={id} className="flex min-w-0 items-center gap-2 font-medium">
                      <Icon className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                      <span className="truncate">{r.name}</span>
                    </label>
                  </td>
                  <td className="px-2 py-1.5 whitespace-nowrap">{t(`inventory.itemKind.${k}`)}</td>
                  <td className="hidden max-w-40 truncate px-2 py-1.5 text-muted-foreground sm:table-cell">
                    {r.folder ? r.folder_path : t("inventory.shared")}
                  </td>
                  <td className="px-2 py-1.5">
                    <span
                      className={cn(
                        "inline-flex rounded-md px-1.5 py-0.5 text-xs font-medium whitespace-nowrap",
                        able ? "bg-success-soft text-success-fg" : "bg-muted text-muted-foreground",
                      )}
                      title={reason ?? undefined}
                    >
                      {able ? t("inventory.add.can") : reason}
                    </span>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      <MovePreviewBox preview={preview.data} items={items} pending={preview.isFetching} />
      {over && (
        <p role="alert" className="text-sm text-danger-fg">
          {t("inventory.move.blocked")}
        </p>
      )}
    </FormDialog>
  );
}
