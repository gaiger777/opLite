// 패치 파일 탭: 인터넷이 없는 곳에서 올리는 파일 셋(무엇을 점검하고 무엇을 설치하는가), OS 패치 파일로 점검하고 패치하는 순서,
// 노드가 쓸 원본
import { Download } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { toast } from "sonner";
import { useQueryClient } from "@tanstack/react-query";

import { api, call } from "@/api/client";
import { SETTINGS_KEY } from "@/api/live";
import type { Volume } from "@/api/types";
import { CopyButton } from "@/components/CopyButton";
import { useRows } from "@/components/Pager";
import { Section } from "@/components/Section";
import { Stamp } from "@/components/Stamp";
import { StatusChip } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table";
import { errorMessage } from "@/i18n/errors";
import { formatBytes, uuidTime } from "@/lib/format";
import { containerImage, isPatchFile, osLabel } from "@/patches/model";

const STEPS = ["step1", "step2", "step3", "step4", "step5"] as const;
/** 올리는 파일. `to`는 다른 화면에서 올리는 파일의 그 화면 */
const KINDS = [
  { key: "os" },
  { key: "product", to: "/settings/updates" },
  { key: "advisories", to: "/patches?tab=components" },
] as const;
const scriptName = (os: string) => `orbivisor-patch-${os}.sh`;

function Command({ text }: { text: string }) {
  const { t } = useTranslation();
  return (
    <div className="flex items-center gap-1">
      <code className="min-w-0 flex-1 rounded bg-muted px-2 py-1 text-xs break-all">{text}</code>
      <CopyButton text={text} label={t("patches.files.step2Copy")} />
    </div>
  );
}

export function FilesTab({
  oses,
  isos,
  source,
  write,
}: {
  /** 노드와 게스트의 OS 이름표 */
  oses: readonly string[];
  isos: readonly Volume[];
  /** 노드가 쓰는 패치 파일의 볼륨 id(없으면 저장소) */
  source: string | undefined;
  write: boolean;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [all, setAll] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const files = isos
    .filter((v) => all || isPatchFile(v) || v.id === source)
    .sort((a, b) => b.id.localeCompare(a.id));

  async function use(name: string) {
    setSaving(true);
    setError(null);
    try {
      await call(api.PATCH("/settings", { body: { os_patches: { source: name } } }));
      toast.success(t("patches.files.changed"));
      await queryClient.invalidateQueries({ queryKey: SETTINGS_KEY });
    } catch (err) {
      setError(errorMessage(t, err));
    } finally {
      setSaving(false);
    }
  }
  const pick = (id: string | undefined, name: string, label: string) =>
    id === source ? (
      <StatusChip tone="success">{t("patches.files.using")}</StatusChip>
    ) : (
      write && (
        <Button
          size="sm"
          variant="outline"
          disabled={saving}
          aria-label={t("patches.files.useNamed", { name: label })}
          onClick={() => void use(name)}
        >
          {t("patches.files.use")}
        </Button>
      )
    );

  const images = oses.flatMap((os) => {
    const image = containerImage(os);
    return image ? [[os, image] as const] : [];
  });

  const { rows, pager } = useRows("patch-files", files);

  return (
    <div className="flex flex-col gap-6">
      <Section title={t("patches.files.which")} description={t("patches.files.whichText")}>
        <ul aria-label={t("patches.files.which")} className="grid gap-3 lg:grid-cols-3">
          {KINDS.map((kind) => {
            const text = (part: string) => t(`patches.files.kind.${kind.key}.${part}`);
            return (
              <li
                key={kind.key}
                className="flex flex-col gap-3 rounded-lg border bg-card p-4 text-[13px]"
              >
                <div className="flex flex-col gap-1">
                  <h3 className="text-sm font-medium">{text("title")}</h3>
                  <code className="text-xs break-all text-muted-foreground">{text("file")}</code>
                </div>
                <dl className="flex flex-col gap-2 break-keep">
                  {(["checks", "installs", "get", "where"] as const).map((part) => (
                    <div key={part}>
                      <dt className="text-xs text-muted-foreground">
                        {t(`patches.files.${part}`)}
                      </dt>
                      <dd>
                        {part === "where" && "to" in kind && write ? (
                          <Link to={kind.to} className="underline underline-offset-4">
                            {text(part)}
                          </Link>
                        ) : (
                          text(part)
                        )}
                      </dd>
                    </div>
                  ))}
                </dl>
              </li>
            );
          })}
        </ul>
      </Section>
      <Section title={t("patches.files.how")} description={t("patches.files.howText")}>
        <ol className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
          {STEPS.map((step, i) => (
            <li key={step} className="flex flex-col gap-2 rounded-lg border bg-card p-4 text-sm">
              <h3 className="flex items-center gap-2 font-medium">
                <span
                  aria-hidden
                  className="flex size-6 shrink-0 items-center justify-center rounded-full bg-brand-soft text-xs font-semibold text-brand-fg"
                >
                  {i + 1}
                </span>
                {t(`patches.files.${step}`)}
              </h3>
              <p className="text-[13px] break-keep text-muted-foreground">
                {t(`patches.files.${step}Text`)}
              </p>
              {step === "step1" &&
                (oses.length === 0 ? (
                  <p className="text-xs text-muted-foreground">{t("patches.files.step1None")}</p>
                ) : (
                  write &&
                  oses.map((os) => (
                    <Button key={os} asChild size="sm" variant="outline" className="self-start">
                      <a
                        href={`/api/v1/os-patches/script?os=${encodeURIComponent(os)}`}
                        download={scriptName(os)}
                      >
                        <Download aria-hidden />
                        {osLabel(os)}
                      </a>
                    </Button>
                  ))
                ))}
              {step === "step2" &&
                oses.map((os) => <Command key={os} text={`sudo sh ${scriptName(os)}`} />)}
              {step === "step2" && images.length > 0 && (
                <>
                  <p className="text-[13px] break-keep text-muted-foreground">
                    {t("patches.files.step2Container")}
                  </p>
                  {images.map(([os, image]) => (
                    <Command
                      key={os}
                      text={`podman run --rm -v "$PWD":/out:z -w /out ${image} sh ${scriptName(os)}`}
                    />
                  ))}
                </>
              )}
            </li>
          ))}
        </ol>
      </Section>
      <Section title={t("patches.files.source")} description={t("patches.files.sourceText")}>
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {error}
          </p>
        )}
        <Table aria-label={t("patches.files.source")}>
          <TableHeader>
            <TableRow>
              <TableHead>{t("patches.files.name")}</TableHead>
              <TableHead className="text-right max-sm:hidden">{t("patches.files.size")}</TableHead>
              <TableHead className="max-sm:hidden">{t("patches.files.added")}</TableHead>
              <TableHead>{t("common.state")}</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            <TableRow>
              <TableCell className="whitespace-normal">
                <span className="font-medium">{t("patches.files.repositories")}</span>
                <p className="text-xs text-muted-foreground">
                  {t("patches.files.repositoriesText")}
                </p>
              </TableCell>
              <TableCell className="text-right max-sm:hidden">—</TableCell>
              <TableCell className="max-sm:hidden">—</TableCell>
              <TableCell>{pick(undefined, "", t("patches.files.repositories"))}</TableCell>
            </TableRow>
            {rows.map((v) => (
              <TableRow key={v.id}>
                <TableCell className="font-medium break-all whitespace-normal">{v.name}</TableCell>
                <TableCell className="text-right tabular-nums max-sm:hidden">
                  {v.spec.size_bytes > 0 ? formatBytes(v.spec.size_bytes) : "—"}
                </TableCell>
                <TableCell className="max-sm:hidden">
                  <Stamp time={uuidTime(v.id)} />
                </TableCell>
                <TableCell>{pick(v.id, v.name, v.name)}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
        {pager}
        {files.length === 0 && (
          <p className="text-sm text-muted-foreground">{t("patches.files.none")}</p>
        )}
        {isos.some((v) => !isPatchFile(v)) && (
          <Label className="flex items-center gap-2 text-[13px] font-normal">
            <Checkbox checked={all} onCheckedChange={(on) => setAll(on === true)} />
            {t("patches.files.showAll")}
          </Label>
        )}
      </Section>
    </div>
  );
}
