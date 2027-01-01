// ISO·디스크 이미지 빠른 카드(만들기 개편 설계 §10 #7 — Q): 파일을 끌어 놓거나(올리기) URL 한 칸(받기) — 한 카드. 이름은 파일·URL에서,
// 풀은 쓸 수 있는 것 가운데 여유 가장 큰 것(올리기는 접속한 노드에서 쓸 수 있는 풀), 형식은 풀의 기본 — "자동" 칩. 올리기는 조각
// 업로드(이어 올리기·진행 서랍)와 옛 한 번 올리기, 받기는 `POST /volumes/download` — 본문·쿼리는 옛 서랍 그대로.
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { api, call } from "@/api/client";
import { useList } from "@/api/live";
import type { components } from "@/api/schema";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { Field } from "@/components/Field";
import { FilePicker } from "@/components/FilePicker";
import { ListPending } from "@/components/ListPending";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { QuickCreate, type QuickChip } from "@/composer/QuickCreate";
import { roomiestPool } from "@/composer/suggest";
import { isoPools, nameFromUrl, sha256Error, urlError } from "@/isos/isos";
import { formatBytes } from "@/lib/format";
import {
  chunkedSupported,
  type Fingerprint,
  fingerprintOf,
  loadServerUploads,
  resumableFor,
  sameTarget,
  startChunked,
  type UploadItem,
  useUploads,
} from "@/storage/chunked";
import { choosablePools, choosablePoolsOn, poolFormats } from "@/storage/pools";
import {
  type ImportFile,
  importFiles,
  importKey,
  POOL_IMPORT_FILES,
  poolFileBody,
  sourceFormatOfImport,
} from "@/storage/importFolder";
import { clusterHas } from "@/storage/san";
import { nameFromFile, sourceFormatOf, startUpload } from "@/storage/upload";
import { UploadProgress } from "@/storage/UploadProgress";
import { usePoolNodes } from "@/storage/usePoolNodes";
import { volumeNameError } from "@/storage/volumes";
import { looksLikeOsImage } from "@/images/library";
import { WhereNote } from "@/images/where";
import { Link } from "react-router";
import { setCenterOpen } from "@/tasks/center";
import { trackTask } from "@/tasks/tasks";

type Schemas = components["schemas"];

interface Values {
  file: File | null;
  url: string;
  /** 비면 파일·URL에서 */
  name: string | null;
  /** 비면 자동 */
  pool: string | null;
  sourceFormat: Schemas["SourceFormat"] | null;
  format: Schemas["ImageFormat"] | null;
  sha256: string;
  /** 풀 가져오기 폴더의 파일(`풀/파일`, 계획 97) */
  poolFile: string | null;
}

const EMPTY: Values = {
  file: null,
  url: "",
  poolFile: null,
  name: null,
  pool: null,
  sourceFormat: null,
  format: null,
  sha256: "",
};

/** 받기 본문(옛 `DownloadDialog` 그대로) */
export function downloadBody(
  v: { name: string; pool: string; url: string; sha256: string },
  iso: boolean,
  sourceFormat: Schemas["SourceFormat"],
  format: Schemas["ImageFormat"],
  /** 이미지 라이브러리의 이미지로(계획 116 — 디스크만) */
  image = false,
) {
  return {
    name: v.name,
    pool: v.pool,
    url: v.url.trim(),
    ...(v.sha256.trim() !== "" && { sha256: v.sha256.trim().toLowerCase() }),
    ...(iso ? { content: "iso" as const } : { source_format: sourceFormat, format }),
    ...(!iso && image && { image: true }),
  };
}

export function ImageCard({
  content,
  image = false,
  preferPool,
  open,
  onOpenChange,
  onCreated,
}: {
  content: Schemas["VolumeContent"];
  /** OS 이미지로 올린다(계획 116 — 이미지 화면): 볼륨에 이미지 표시를 붙이고 저장 위치를 알린다 */
  image?: boolean;
  /** 자동 풀의 첫 후보(이미지 저장소 — 쓸 수 있을 때만) */
  preferPool?: string;
  open: boolean;
  onOpenChange(open: boolean): void;
  /** 다른 화면 위에서 연 것(VM 만들기): 올리기·받기를 시작한 볼륨 이름을 받는다(볼륨은 끝나면 생긴다) */
  onCreated?(name: string): void;
}) {
  const { t } = useTranslation();
  const pools = useList("storage-pool");
  const volumes = useList("volume");
  const nodes = usePoolNodes();
  const iso = content === "iso";
  // 접속한 노드는 whoami가 알린다(노드를 읽지 못하면 없다).
  const serving = useOptionalPrincipal()?.node;
  const taken = (volumes.data ?? []).map((v) => v.name);
  const kinds = (list: Parameters<typeof isoPools>[0]) => (iso ? isoPools(list) : [...list]);
  // 올리기: 서버는 받은 노드에서 쓸 수 있는(준비된) 풀로만 가져온다. 받기: 풀을 쓸 수 있는 노드가 받는다.
  const forUpload = kinds(choosablePoolsOn(pools.data ?? [], nodes, serving?.id));
  const forDownload = kinds(choosablePools(pools.data ?? [], nodes));
  // 조각 업로드(계획 77-8): 접속한 노드가 알면 쓰고, 보낸 뒤 진행 서랍이 진행을 보인다(닫아도 계속).
  const chunked = chunkedSupported(nodes ?? undefined, serving?.id);
  const uploads = useUploads();
  const [started, setStarted] = useState<string | null>(null);
  const item = started ? uploads.find((x) => x.key === started) : undefined;
  const [fingerprint, setFingerprint] = useState<{ file: File; value: Fingerprint } | null>(null);
  useEffect(() => {
    if (chunked) {
      void loadServerUploads();
    }
  }, [chunked]);
  // 풀 가져오기 폴더(계획 97): 모든 노드가 알면 노드 상태의 목록을 고른다
  const folder: ImportFile[] =
    nodes && clusterHas(nodes, POOL_IMPORT_FILES) ? importFiles(pools.data ?? [], nodes, iso) : [];
  const folderFile = (v: Values) => folder.find((f) => importKey(f) === v.poolFile);
  const onTask = (task: Parameters<typeof trackTask>[0], up: UploadItem) =>
    trackTask(task, t("tasks.op.volume-import", { target: up.name }));

  /** 칸의 실제 값(자동 칸은 지금 목록에서 셈) */
  const resolved = (v: Values) => {
    const uploading = v.file !== null;
    const picked = folderFile(v);
    const usable = uploading ? forUpload : forDownload;
    const best = roomiestPool(usable, nodes ?? []);
    // 폴더 파일은 그 풀에 두면 복사 없이 옮긴다 — 자동이면 그 풀
    const home = picked && usable.some((p) => p.name === picked.pool) ? picked.pool : undefined;
    const preferred =
      preferPool && usable.some((p) => p.name === preferPool) ? preferPool : undefined;
    const pool = v.pool ?? home ?? preferred ?? best?.value.name ?? "";
    const formats = poolFormats(usable.find((p) => p.name === pool));
    const name =
      v.name ??
      (v.file
        ? nameFromFile(v.file.name)
        : picked
          ? nameFromFile(picked.name)
          : v.url.trim()
            ? nameFromUrl(v.url.trim())
            : "");
    // 폴더 파일의 형식을 노드가 알아보지 못했으면 사람이 고른다(그때까지 null)
    const detected = picked ? sourceFormatOfImport(picked.format) : undefined;
    const sourceFormat: Schemas["SourceFormat"] =
      v.sourceFormat ?? detected ?? (v.file ? sourceFormatOf(v.file.name) : "qcow2");
    const format = v.format && formats.includes(v.format) ? v.format : formats[0];
    const fp = v.file && fingerprint?.file === v.file ? fingerprint.value : null;
    const params = iso
      ? ({ name, pool, format: "raw", sourceFormat: "raw", content: "iso" } as const)
      : { name, pool, format, sourceFormat, ...(image && { image: true }) };
    const resumable = chunked && v.file && fp ? resumableFor(v.file, fp) : undefined;
    const resuming = resumable !== undefined && sameTarget(resumable, params);
    return {
      uploading,
      picked,
      home,
      preferred,
      unknownFormat: picked !== undefined && detected === null && v.sourceFormat === null,
      usable,
      best,
      pool,
      formats,
      name,
      sourceFormat,
      format,
      fp,
      params,
      resumable,
      resuming,
    };
  };

  /** 다른 화면 위에서 열었으면 그 화면으로 돌아간다(올리기는 진행 서랍을 보이므로 그대로 둔다). */
  const made = (name: string, uploading = false) => {
    onCreated?.(name);
    if (onCreated && !uploading) {
      onOpenChange(false);
    }
  };

  if (started) {
    // 진행 서랍(옛 올리기 서랍의 진행 꼴 그대로 — 닫아도 올리기는 계속)
    const close = () => {
      setStarted(null);
      onOpenChange(false);
    };
    return (
      <Sheet open onOpenChange={(o) => !o && close()}>
        <SheetContent size="lg" className="gap-0">
          <div className="flex shrink-0 flex-col gap-1 border-b px-5 py-4 pr-12">
            <SheetTitle className="text-base font-semibold">
              {iso ? t("uploads.isoTitle") : t("uploads.title")}
            </SheetTitle>
            <SheetDescription className="text-[13px]">{t("uploads.keepsGoing")}</SheetDescription>
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
            {item ? <UploadProgress item={item} onTask={onTask} /> : null}
          </div>
          <div className="flex shrink-0 items-center justify-end gap-2 border-t bg-popover px-5 py-3">
            <Button
              type="button"
              variant="outline"
              onClick={() => {
                close();
                setCenterOpen(true);
              }}
            >
              {t("uploads.showInCenter")}
            </Button>
            <Button type="button" onClick={close}>
              {t("uploads.close")}
            </Button>
          </div>
        </SheetContent>
      </Sheet>
    );
  }
  if (pools.isError && open) {
    return <ListPending error={pools.error} />;
  }

  return (
    <QuickCreate<Values>
      title={
        iso
          ? t("storageCreate.image.isoTitle")
          : image
            ? t("imageLib.uploadTitle")
            : t("storageCreate.image.diskTitle")
      }
      openLabel={
        iso
          ? t("storageCreate.image.isoTitle")
          : image
            ? t("imageLib.uploadTitle")
            : t("storageCreate.image.diskTitle")
      }
      open={open}
      onOpenChange={onOpenChange}
      initial={() => EMPTY}
      fields={(v, set) => {
        const r = resolved(v);
        const choose = (file: File | null) => {
          set({ file, url: "", name: null, sourceFormat: null, poolFile: null });
          if (!chunked || !file) {
            return;
          }
          // 전에 올리다 멈춘 파일이면 그 이름·풀·형식으로 채운다(지문을 센 뒤 — 그사이 다른 파일을 골랐으면 버린다).
          void fingerprintOf(file).then((value) => {
            setFingerprint({ file, value });
            const before = resumableFor(file, value);
            if (before) {
              set({
                name: before.name,
                pool: before.pool,
                sourceFormat: before.sourceFormat,
                ...(before.format && { format: before.format }),
              });
            }
          });
        };
        return (
          <>
            <Field
              id="image-file"
              label={t("uploads.file")}
              help={
                r.resumable
                  ? t(r.resuming ? "uploads.resumeNote" : "uploads.restartNote", {
                      sent: formatBytes(r.resumable.sent),
                      total: formatBytes(r.resumable.size),
                    })
                  : t("storageCreate.image.fileHint", { node: serving?.name ?? "—" })
              }
            >
              {(a11y) => (
                <FilePicker
                  id="image-file"
                  file={v.file}
                  clearable
                  {...(iso && { accept: ".iso" })}
                  onChange={choose}
                  {...a11y}
                />
              )}
            </Field>
            <div className="flex flex-col gap-3">
              <Field
                id="image-url"
                label={t("storageCreate.image.url")}
                help={t("storageCreate.help.downloads.url")}
              >
                {(a11y) => (
                  <Input
                    id="image-url"
                    type="url"
                    placeholder="https://"
                    value={v.url}
                    disabled={v.file !== null || r.picked !== undefined}
                    onChange={(e) => set({ url: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              {folder.length > 0 || (nodes && clusterHas(nodes, POOL_IMPORT_FILES)) ? (
                <Field
                  id="image-pool-file"
                  label={t("storageCreate.image.folder")}
                  help={t(
                    folder.length > 0
                      ? "storageCreate.image.folderHint"
                      : "storageCreate.image.folderEmpty",
                  )}
                >
                  {(a11y) => (
                    <NativeSelect
                      id="image-pool-file"
                      className="w-full"
                      value={v.poolFile ?? ""}
                      disabled={v.file !== null || folder.length === 0}
                      onChange={(e) =>
                        set({
                          poolFile: e.target.value || null,
                          url: "",
                          name: null,
                          pool: null,
                          sourceFormat: null,
                        })
                      }
                      {...a11y}
                    >
                      <NativeSelectOption value="">—</NativeSelectOption>
                      {folder.map((f) => (
                        <NativeSelectOption key={importKey(f)} value={importKey(f)}>
                          {`${importKey(f)} · ${formatBytes(f.size)}`}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  )}
                </Field>
              ) : null}
              <Field id="image-name" label={t("common.name")} help={t("help.uploads.name")}>
                {(a11y) => (
                  <Input
                    id="image-name"
                    value={r.name}
                    onChange={(e) => set({ name: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
              {!image && !iso && v.file && looksLikeOsImage(v.file.name) && (
                <p data-os-hint className="text-xs text-muted-foreground">
                  {t("storageCreate.image.osHint")}{" "}
                  <Link
                    to="/images?create=1"
                    className="text-brand underline-offset-4 hover:underline"
                  >
                    {t("storageCreate.image.osHintLink")}
                  </Link>
                </p>
              )}
              {image && (
                <WhereNote
                  pool={(pools.data ?? []).find((p) => p.name === r.pool)}
                  node={r.uploading ? serving?.name : undefined}
                />
              )}
            </div>
          </>
        );
      }}
      chips={(v, set) => {
        const r = resolved(v);
        const chips: QuickChip[] = [
          {
            id: "pool",
            label: t("volumes.pool"),
            value: r.pool || "—",
            why:
              v.pool === null && r.home
                ? t("storageCreate.image.why.home")
                : v.pool === null && r.preferred
                  ? t("imageLib.why.store")
                  : v.pool === null && r.best
                    ? t(`composer.why.${r.best.why}`)
                    : undefined,
            field: (
              <Field
                id="image-pool"
                label={t("volumes.pool")}
                help={
                  r.usable.length === 0 && pools.isSuccess && (serving || !r.uploading)
                    ? t(iso ? "uploads.noIsoPool" : "uploads.noPool")
                    : t(r.uploading ? "help.uploads.pool" : "storageCreate.help.downloads.pool")
                }
              >
                {(a11y) => (
                  <NativeSelect
                    id="image-pool"
                    className="w-full"
                    value={r.pool}
                    onChange={(e) => set({ pool: e.target.value })}
                    {...a11y}
                  >
                    {r.pool === "" && <NativeSelectOption value="">—</NativeSelectOption>}
                    {r.usable.map((p) => (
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
        if (!iso) {
          chips.push(
            {
              id: "source",
              label: t("uploads.sourceFormat"),
              value: r.unknownFormat ? "—" : r.sourceFormat,
              why:
                v.sourceFormat === null && !r.unknownFormat
                  ? t(
                      r.picked
                        ? "storageCreate.image.why.detected"
                        : "storageCreate.image.why.source",
                    )
                  : undefined,
              field: (
                <Field
                  id="image-source"
                  label={t("uploads.sourceFormat")}
                  help={t("help.uploads.sourceFormat")}
                >
                  {(a11y) => (
                    <NativeSelect
                      id="image-source"
                      className="w-full"
                      value={r.sourceFormat}
                      onChange={(e) =>
                        set({ sourceFormat: e.target.value as Schemas["SourceFormat"] })
                      }
                      {...a11y}
                    >
                      {(["qcow2", "raw", "vmdk"] as const).map((f) => (
                        <NativeSelectOption key={f} value={f}>
                          {f}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  )}
                </Field>
              ),
            },
            {
              id: "format",
              label: t("volumes.format"),
              value: r.format,
              why: v.format === null ? t("storageCreate.volume.why.format") : undefined,
              field: (
                <Field
                  id="image-format"
                  label={t("volumes.format")}
                  help={t("help.volumes.format")}
                  info="volumes.format"
                >
                  {(a11y) => (
                    <NativeSelect
                      id="image-format"
                      className="w-full"
                      value={r.format}
                      onChange={(e) => set({ format: e.target.value as Schemas["ImageFormat"] })}
                      {...a11y}
                    >
                      {r.formats.map((f) => (
                        <NativeSelectOption key={f} value={f}>
                          {f}
                        </NativeSelectOption>
                      ))}
                    </NativeSelect>
                  )}
                </Field>
              ),
            },
          );
        }
        if (!r.uploading && !r.picked) {
          chips.push({
            id: "sha256",
            label: t("storageCreate.downloads.sha256"),
            value: v.sha256.trim() || "—",
            field: (
              <Field
                id="image-sha256"
                label={t("storageCreate.downloads.sha256")}
                help={t("storageCreate.downloads.sha256Hint")}
              >
                {(a11y) => (
                  <Input
                    id="image-sha256"
                    className="font-mono"
                    value={v.sha256}
                    onChange={(e) => set({ sha256: e.target.value })}
                    {...a11y}
                  />
                )}
              </Field>
            ),
          });
        }
        return chips;
      }}
      problem={(v) => {
        const r = resolved(v);
        if (!v.file && !r.picked && v.url.trim() === "") {
          return t("storageCreate.image.source");
        }
        if (r.unknownFormat) {
          return t("storageCreate.image.folderFormat");
        }
        if (r.uploading && !serving) {
          return t("uploads.unknownNode");
        }
        if (r.uploading && r.resuming) {
          return null;
        }
        const problem =
          (!r.uploading && !r.picked && urlError(v.url.trim())) ||
          volumeNameError(r.name, taken) ||
          (r.pool === "" && "vmForm.errors.pool") ||
          (!r.uploading && !r.picked && sha256Error(v.sha256.trim()));
        return problem ? t(problem) : null;
      }}
      onCreate={async (v) => {
        const r = resolved(v);
        if (v.file) {
          if (chunked) {
            setStarted(
              startChunked(v.file, r.params, onTask, r.fp ?? (await fingerprintOf(v.file))),
            );
          } else {
            // 옛 한 번 올리기(섞인 판): 진행률은 알림에 보인다.
            startUpload(v.file, r.params, t);
          }
          made(r.name, chunked);
          return t("storageCreate.image.uploading", { name: r.name });
        }
        if (r.picked) {
          const task = await call(
            api.POST("/volumes/import/pool-file", {
              body: poolFileBody(
                { name: r.name, pool: r.pool, file: r.picked },
                iso,
                r.sourceFormat,
                r.format,
                image,
              ),
            }),
          );
          trackTask(task, t("tasks.op.volume-import-pool-file", { target: r.name }));
          made(r.name);
          return t("storageCreate.image.importing", { name: r.name });
        }
        const task = await call(
          api.POST("/volumes/download", {
            body: downloadBody(
              { ...v, name: r.name, pool: r.pool },
              iso,
              r.sourceFormat,
              r.format,
              image,
            ),
          }),
        );
        trackTask(task, t("tasks.op.volume-download", { target: r.name }));
        made(r.name);
        return t("storageCreate.image.downloading", { name: r.name });
      }}
    />
  );
}
