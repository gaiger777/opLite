import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ListPending } from "@/components/ListPending";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { fetchAllManifests, type Manifest } from "@/declarative/api";
import { docKey, managedBy } from "@/declarative/documents";
import { kindName } from "@/history/describe";

/** 볼 수 있는 모든 설정(고르기 목록) */
export function useLiveDocuments(enabled = true) {
  return useQuery({
    queryKey: ["manifests", "all"],
    queryFn: fetchAllManifests,
    enabled,
    retry: false,
    gcTime: 0,
    staleTime: Infinity,
  });
}

/**
 * 현재 설정에서 리소스 고르기(YAML 적용의 "현재 설정 불러오기"와 목록의 "YAML로 내보내기"가 함께 쓴다): 종류와 이름으로 거르고
 * 고른다. 다른 세트나 Terraform이 관리하는 것은 그렇다고 보인다. `taken`에 든 것(이미 편집기에 있음)은 고를 수 없다.
 */
export function LivePicker({
  chosen,
  onChange,
  taken = new Set(),
}: {
  chosen: ReadonlySet<string>;
  onChange(chosen: ReadonlySet<string>): void;
  taken?: ReadonlySet<string>;
}) {
  const { t } = useTranslation();
  const docs = useLiveDocuments();
  const [kind, setKind] = useState("");
  const [query, setQuery] = useState("");
  if (docs.data === undefined) {
    return <ListPending error={docs.error} />;
  }
  const kinds = [...new Set(docs.data.map((d) => d.kind))];
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const shown = docs.data.filter((d) => {
    const text = `${d.metadata.name} ${d.metadata.folder ?? ""}`.toLowerCase();
    return (!kind || d.kind === kind) && words.every((w) => text.includes(w));
  });
  const open = shown.filter((d) => !taken.has(docKey(d)));
  const all = open.length > 0 && open.every((d) => chosen.has(docKey(d)));
  const set = (list: readonly Manifest[], on: boolean) => {
    const next = new Set(chosen);
    for (const d of list) {
      if (on) {
        next.add(docKey(d));
      } else {
        next.delete(docKey(d));
      }
    }
    onChange(next);
  };
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        <NativeSelect
          aria-label={t("history.kind")}
          value={kind}
          onChange={(e) => setKind(e.target.value)}
        >
          <NativeSelectOption value="">{t("declarative.pick.allKinds")}</NativeSelectOption>
          {kinds.map((k) => (
            <NativeSelectOption key={k} value={k}>
              {kindName(k, t)}
            </NativeSelectOption>
          ))}
        </NativeSelect>
        <Input
          type="search"
          className="w-56"
          aria-label={t("declarative.pick.search")}
          placeholder={t("declarative.pick.search")}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        <span className="ml-auto flex items-center gap-2">
          <Checkbox
            id="pick-all"
            checked={all}
            disabled={open.length === 0}
            onCheckedChange={(v) => set(open, v === true)}
          />
          <Label htmlFor="pick-all" className="font-normal">
            {t("declarative.pick.all", { count: open.length })}
          </Label>
        </span>
      </div>
      <ul
        aria-label={t("declarative.pick.list")}
        className="min-h-40 flex-1 divide-y overflow-y-auto rounded-md border"
      >
        {shown.map((d) => {
          const key = docKey(d);
          const id = `pick-${key}`;
          const has = taken.has(key);
          const owner = managedBy(d);
          return (
            <li key={key} className="flex items-center gap-2.5 px-3 py-1.5 text-sm">
              <Checkbox
                id={id}
                checked={has || chosen.has(key)}
                disabled={has}
                onCheckedChange={(v) => set([d], v === true)}
              />
              <Label htmlFor={id} className="min-w-0 flex-1 flex-wrap gap-x-2 font-normal">
                <span className="text-muted-foreground">{kindName(d.kind, t)}</span>
                <span className="font-medium break-all">{d.metadata.name}</span>
                {d.metadata.folder && (
                  <span className="text-xs text-muted-foreground">{d.metadata.folder}</span>
                )}
              </Label>
              <span className="text-xs text-muted-foreground">
                {has
                  ? t("declarative.pick.taken")
                  : owner.set
                    ? t("declarative.pick.inSet", { name: owner.set })
                    : owner.terraform
                      ? t("configMenu.terraform")
                      : ""}
              </span>
            </li>
          );
        })}
        {shown.length === 0 && (
          <li className="px-3 py-6 text-center text-sm text-muted-foreground">
            {t("declarative.pick.none")}
          </li>
        )}
      </ul>
    </div>
  );
}
