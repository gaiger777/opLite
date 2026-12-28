import { useTranslation } from "react-i18next";

import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import type { ProxyErrors, ProxyForm } from "@/lb/proxy/proxy";
import type { FolderOptions } from "@/networks/create/common";

/** 프록시의 수·크기·폴더(부하 분산기 작성기의 "나누는 방식" 칸) */
export function ProxyFields({
  form,
  set,
  errors,
  folders,
}: {
  form: ProxyForm;
  set(change: Partial<ProxyForm>): void;
  errors: ProxyErrors;
  folders: FolderOptions;
}) {
  const { t } = useTranslation();
  const number = (key: "count" | "vcpus" | "memory", help?: string) => (
    <Field
      id={`lb-proxy-${key}`}
      label={t(`lbProxy.${key}`)}
      error={errors[key]}
      help={help && t(help)}
    >
      {(a11y) => (
        <Input
          id={`lb-proxy-${key}`}
          inputMode="numeric"
          value={form[key]}
          onChange={(e) => set({ [key]: e.target.value })}
          {...a11y}
        />
      )}
    </Field>
  );
  const known = form.folder === "" || folders.inside.some((f) => f.id === form.folder);
  return (
    <>
      {number("count", "lbProxy.countHint")}
      {number("vcpus")}
      {number("memory", "lbProxy.memoryHint")}
      {(folders.any || form.folder !== "") && (
        <Field id="lb-proxy-folder" label={t("lbProxy.folder")} help={t("lbProxy.folderHint")}>
          {(a11y) => (
            <NativeSelect
              id="lb-proxy-folder"
              className="w-full"
              value={form.folder}
              onChange={(e) => set({ folder: e.target.value })}
              {...a11y}
            >
              {(folders.root || form.folder === "") && (
                <NativeSelectOption value="">{t("folders.root")}</NativeSelectOption>
              )}
              {!known && (
                <NativeSelectOption value={form.folder}>
                  {t("lbProxy.hiddenFolder")}
                </NativeSelectOption>
              )}
              {folders.inside.map((f) => (
                <NativeSelectOption key={f.id} value={f.id}>
                  {f.path}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      <ul className="flex list-disc flex-col gap-1 pl-4 text-xs text-muted-foreground">
        <li>{t("lbProxy.sourceNote")}</li>
        <li>{t("lbProxy.failNote")}</li>
      </ul>
    </>
  );
}
