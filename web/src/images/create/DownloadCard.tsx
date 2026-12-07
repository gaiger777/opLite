// 이미지 받기 빠른 카드(만들기 개편 CX-9, 설계 §10 줄 41): 목록 위 제자리에 펼쳐진다. 풀은 여유가 가장 큰 풀(자동 칩), 볼륨 이름은
// 비우면 서버의 제안 이름. Enter 한 번이면 받는다. "템플릿도 만들기"를 켜면 템플릿 이름과 네트워크 두 칸이 더 보이고(2 vCPU·2 GiB·
// 이미지 크기 그대로), "자세히…"는 같은 값을 들고 작성기 서랍(`DownloadCreate` — VM 패널 묶음으로 CPU·메모리·디스크·첫 부팅)으로.
import { useTranslation } from "react-i18next";

import { Field } from "@/components/Field";
import { Checkbox } from "@/components/ui/checkbox";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { QuickCreate } from "@/composer/QuickCreate";
import { errorMessage } from "@/i18n/errors";
import {
  autoPool,
  downloadProblems,
  downloadRequest,
  type DownloadValues,
  initialDownload,
  poolOf,
  postDownload,
} from "@/images/create/download";
import { useDownloadWorld } from "@/images/create/world";
import { type CatalogEntry, defaultVolumeName } from "@/images/images";
import { formatBytes } from "@/lib/format";

/** 카드 안 칸의 격자(칸 위끝 맞춤) */
const FIELDS = "grid items-start gap-3 sm:grid-cols-2";

export function DownloadCard({
  entry,
  onClose,
  onMore,
}: {
  entry: CatalogEntry;
  onClose(): void;
  /** "자세히…": 같은 값으로 작성기 서랍 */
  onMore(values: DownloadValues): void;
}) {
  const { t } = useTranslation();
  const { world: w, ready, error } = useDownloadWorld(entry);
  const best = autoPool(w);
  const title = t("vmSideCreate.images.downloadTitle", { name: `${entry.title} (${entry.arch})` });
  if (!ready) {
    return error ? (
      <p role="alert" className="text-sm text-destructive">
        {errorMessage(t, error)}
      </p>
    ) : null;
  }
  return (
    <QuickCreate<DownloadValues>
      title={title}
      openLabel={title}
      submitLabel={t("vmSideCreate.images.downloadSubmit")}
      open
      onOpenChange={(o) => !o && onClose()}
      initial={() => initialDownload(w)}
      fields={(v, set) => (
        <div className={FIELDS}>
          <Field
            id="image-name"
            label={t("vmSideCreate.images.volumeName")}
            help={
              entry.min_size_bytes
                ? `${t("vmSideCreate.help.images.volumeName")} ${t("vmSideCreate.images.imageSize", { size: formatBytes(entry.min_size_bytes) })}`
                : t("vmSideCreate.help.images.volumeName")
            }
          >
            {(a11y) => (
              <Input
                id="image-name"
                autoComplete="off"
                placeholder={defaultVolumeName(entry)}
                value={v.name}
                onChange={(e) => set({ name: e.target.value })}
                {...a11y}
              />
            )}
          </Field>
          {w.canTemplate && (
            <div className="flex items-start gap-2 sm:pt-7">
              <Checkbox
                id="image-template"
                checked={v.template}
                onCheckedChange={(on) => set({ template: on === true })}
                aria-describedby="image-template-hint"
              />
              <div className="flex flex-col gap-0.5">
                <Label htmlFor="image-template">{t("vmSideCreate.images.makeTemplate")}</Label>
                <p id="image-template-hint" className="text-xs text-muted-foreground">
                  {t("vmSideCreate.help.images.makeTemplate")}
                </p>
              </div>
            </div>
          )}
          {v.template && (
            <>
              <Field
                id="image-tmpl-name"
                label={t("vmSideCreate.images.templateName")}
                help={t("vmSideCreate.help.images.templateName")}
              >
                {(a11y) => (
                  <Input
                    id="image-tmpl-name"
                    autoComplete="off"
                    value={v.tmplName}
                    onChange={(e) => set({ tmplName: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              <Field
                id="image-nic-0"
                label={t("vms.network")}
                help={t("vmSideCreate.images.templateHint")}
              >
                {(a11y) => (
                  <NativeSelect
                    id="image-nic-0"
                    className="w-full"
                    value={v.vm.nics[0] ?? ""}
                    onChange={(e) => set({ vm: { ...v.vm, nics: [e.target.value] } })}
                    {...a11y}
                  >
                    <NativeSelectOption value="">—</NativeSelectOption>
                    {w.networks.map((n) => (
                      <NativeSelectOption key={n.id} value={n.name}>
                        {n.name}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
            </>
          )}
        </div>
      )}
      chips={(v, set) => {
        const pool = poolOf(v, w);
        return [
          {
            id: "pool",
            label: t("volumes.pool"),
            value: pool || "—",
            why: v.pool === null && best ? t(`composer.why.${best.why}`) : undefined,
            field: (
              <Field
                id="image-pool"
                label={t("volumes.pool")}
                help={t("vmSideCreate.help.images.pool")}
              >
                {(a11y) => (
                  <NativeSelect
                    id="image-pool"
                    className="w-full"
                    value={pool}
                    onChange={(e) => set({ pool: e.target.value })}
                    {...a11y}
                  >
                    {pool === "" && <NativeSelectOption value="">—</NativeSelectOption>}
                    {w.pools.map((p) => (
                      <NativeSelectOption key={p.id} value={p.name}>
                        {p.name}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                )}
              </Field>
            ),
          },
        ];
      }}
      problem={(v) => {
        const first = downloadProblems(v, w)[0];
        return first ? t(first.key, first.values) : null;
      }}
      onMore={(v) => onMore(v)}
      onCreate={async (v) => {
        await postDownload(t, entry, downloadRequest(v, w));
        onClose();
      }}
    />
  );
}
