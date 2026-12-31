import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { compareVersions } from "@/lib/version";
import {
  between,
  builtInNotes,
  mergeNotes,
  parseNotes,
  PARTS,
  type Part,
  type ReleaseNote,
} from "@/releases/notes";
import { Pill } from "@/settings/parts";

const TONE: Record<Part, "success" | "brand" | "neutral" | "warning"> = {
  added: "success",
  changed: "brand",
  fixed: "neutral",
  removed: "warning",
};

/** 업데이트 파일들의 노트(`texts`)와 이 웹에 든 노트를 합친 것(화면 언어, 새 버전부터) */
export function useReleaseNotes(texts: string[]): ReleaseNote[] {
  const { i18n } = useTranslation();
  const lang = i18n.language.startsWith("ko") ? "ko" : "en";
  const builtIn = useQuery({
    queryKey: ["release-notes"],
    queryFn: builtInNotes,
    staleTime: Infinity,
  }).data;
  return mergeNotes(...texts.map((t) => parseNotes(t, lang)), parseNotes(builtIn ?? "", lang));
}

/** 업데이트 파일 한 줄 밑의 요약: 한 문장과 종류별 개수 */
export function ReleaseSummary({ note }: { note: ReleaseNote }) {
  const { t } = useTranslation();
  const counts = PARTS.filter((p) => note.parts[p].length > 0).map((p) =>
    t("settingsUi.release.count", {
      part: t(`settingsUi.release.part.${p}`),
      count: note.parts[p].length,
    }),
  );
  return (
    <p className="text-xs text-muted-foreground">
      {note.summary} <span className="whitespace-nowrap">({counts.join(" · ")})</span>
    </p>
  );
}

/**
 * `version`의 릴리스 노트를 여는 버튼. 도는 버전(`running`)보다 높으면 업그레이드로 적용되는 버전들을, 낮으면 롤백으로 되돌아가는
 * 버전들을, 같으면 그 버전과 앞 버전들을 보인다.
 */
export function ReleaseNotesButton({
  version,
  running,
  notes,
}: {
  version: string;
  running: string | undefined;
  notes: ReleaseNote[];
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const order = running === undefined ? 0 : compareVersions(version, running);
  const mode = order > 0 ? "upgrade" : order < 0 ? "rollback" : "current";
  const shown =
    mode === "current"
      ? notes.filter((n) => compareVersions(n.version, version) <= 0)
      : between(notes, version, running!);
  // 롤백은 떠나는 버전부터 보이므로 고른 버전의 노트가 있는지는 업그레이드·지금 버전에서만 본다.
  const missing =
    shown.length === 0 || (mode !== "rollback" && !shown.some((n) => n.version === version));
  return (
    <>
      <Button
        type="button"
        variant="outline"
        size="sm"
        aria-label={t("settingsUi.release.openFor", { version })}
        onClick={() => setOpen(true)}
      >
        {t("settingsUi.release.open")}
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent size="lg" className="max-h-[85svh] grid-rows-[auto_minmax(0,1fr)]">
          <DialogHeader>
            <DialogTitle>{t(`settingsUi.release.title.${mode}`, { version, running })}</DialogTitle>
            <DialogDescription>
              {t(`settingsUi.release.lead.${mode}`, { version, running })}
            </DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3 overflow-y-auto pr-1">
            {missing && (
              <p className="rounded-md border border-dashed p-3 text-[13px] text-muted-foreground">
                {t("settingsUi.release.none")}
              </p>
            )}
            {shown.map((n, i) => (
              <Release key={n.version} note={n} open={mode !== "current" || i === 0} />
            ))}
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}

function Release({ note, open }: { note: ReleaseNote; open: boolean }) {
  const { t } = useTranslation();
  return (
    <details open={open} className="rounded-lg border px-4 py-3">
      <summary className="cursor-pointer text-[13px] outline-none focus-visible:ring-2 focus-visible:ring-ring">
        <span className="font-semibold">Orbivisor {note.version}</span>{" "}
        <span className="text-xs text-muted-foreground">{note.date}</span>
      </summary>
      <p className="mt-2 text-[13px]">{note.summary}</p>
      {PARTS.filter((p) => note.parts[p].length > 0).map((p) => (
        <section key={p} className="mt-3 flex flex-col items-start gap-1.5">
          <h3>
            <Pill tone={TONE[p]}>{t(`settingsUi.release.part.${p}`)}</Pill>
          </h3>
          <ul className="flex flex-col gap-1.5 text-[13px]">
            {note.parts[p].map((item) => (
              <li key={item.title}>
                <span className="font-medium">{item.title}</span>
                <span className="block text-muted-foreground">{item.text}</span>
              </li>
            ))}
          </ul>
        </section>
      ))}
    </details>
  );
}
