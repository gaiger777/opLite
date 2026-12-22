// 보안 점검의 "알려진 취약점" 칸(계획 143-5b): 가져온 권고 파일(가져온 때·항목 수)과 노드마다 걸린 구성 요소(지금 판·고친 판·
// 권고 id·심각도). 제목 줄 오른쪽에 "올리기 방법"(절차 글과 안내서 경로)과 "권고 파일 올리기"(파일과 서명 파일을 골라
// `POST /advisories`). 모두 루트 `cluster.admin`이므로 관리자에게만 그린다(화면이 거른다).
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";

import { api, call } from "@/api/client";
import type { components } from "@/api/schema";
import { Field } from "@/components/Field";
import { FilePicker } from "@/components/FilePicker";
import { FormDialog } from "@/components/FormDialog";
import { Section } from "@/components/Section";
import { StatusChip, type StatusTone } from "@/components/StatusChip";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";

type Severity = components["schemas"]["AdvisorySeverity"];

export const ADVISORIES_KEY = ["advisories"] as const;

const TONE: Record<Severity, StatusTone> = {
  critical: "danger",
  high: "danger",
  medium: "warning",
  low: "neutral",
};

/** 서명 파일(64바이트 그대로 또는 그 16진 글) → 16진 */
export function signatureHex(bytes: Uint8Array): string | null {
  if (bytes.length === 64) {
    return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
  }
  const text = new TextDecoder().decode(bytes).trim();
  return /^[0-9a-fA-F]{128}$/.test(text) ? text.toLowerCase() : null;
}

export function AdvisoriesCard() {
  const { t } = useTranslation();
  const [uploading, setUploading] = useState(false);
  const summary = useQuery({
    queryKey: [...ADVISORIES_KEY, "summary"],
    queryFn: () => call(api.GET("/advisories")),
  });
  const findings = useQuery({
    queryKey: [...ADVISORIES_KEY, "findings"],
    queryFn: () => call(api.GET("/advisories/findings")),
    refetchInterval: 60_000,
  });
  const s = summary.data;
  const items = findings.data?.items ?? [];
  const description =
    s?.imported_at == null
      ? t("securityBaseline.advisories.never")
      : t("securityBaseline.advisories.imported", {
          at: new Date(s.imported_at * 1000).toLocaleString(),
          count: s.count,
        });
  return (
    <Section
      title={t("securityBaseline.advisories.title")}
      description={summary.data ? description : undefined}
      actions={
        <>
          <HowTo />
          <Button size="sm" onClick={() => setUploading(true)}>
            {t("securityBaseline.advisories.upload")}
          </Button>
        </>
      }
    >
      {s && !s.key && (
        <p className="text-[13px] text-warning-fg">{t("securityBaseline.advisories.noKey")}</p>
      )}
      {s?.imported_at != null &&
        (items.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("securityBaseline.advisories.none")}</p>
        ) : (
          <table className="w-full text-sm">
            <thead>
              <tr className="border-b text-left text-xs text-muted-foreground">
                {(["node", "component", "current", "fixed", "id", "severity"] as const).map((c) => (
                  <th key={c} scope="col" className="py-2 pr-3 font-medium whitespace-nowrap">
                    {t(`securityBaseline.advisories.col.${c}`)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {items.map((f) => (
                <tr key={`${f.node}/${f.id}/${f.component}`} className="border-b align-top">
                  <td className="py-2 pr-3">
                    <Link
                      to={`/nodes/${encodeURIComponent(f.node)}`}
                      className="font-medium underline-offset-4 hover:underline"
                    >
                      {f.node}
                    </Link>
                  </td>
                  <td className="py-2 pr-3 whitespace-nowrap">{f.component}</td>
                  <td className="py-2 pr-3 font-mono text-xs">{f.current}</td>
                  <td className="py-2 pr-3 font-mono text-xs">{f.fixed ?? "—"}</td>
                  <td className="py-2 pr-3 whitespace-nowrap" title={f.summary || undefined}>
                    {f.id}
                  </td>
                  <td className="py-2">
                    <StatusChip tone={TONE[f.severity]}>
                      {t(`securityBaseline.advisories.severity.${f.severity}`)}
                    </StatusChip>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        ))}
      {uploading && <UploadDialog onClose={() => setUploading(false)} />}
    </Section>
  );
}

/** "올리기 방법": 서명된 파일을 받아 올리는 차례와 안내서 경로 */
function HowTo() {
  const { t } = useTranslation();
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button size="sm" variant="outline">
          {t("securityBaseline.advisories.howTo")}
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-80 text-[13px]">
        <p>{t("securityBaseline.advisories.howToText")}</p>
      </PopoverContent>
    </Popover>
  );
}

function UploadDialog({ onClose }: { onClose(): void }) {
  const { t } = useTranslation();
  const queries = useQueryClient();
  const [file, setFile] = useState<File | null>(null);
  const [sig, setSig] = useState<File | null>(null);
  const [badSig, setBadSig] = useState(false);
  return (
    <FormDialog
      title={t("securityBaseline.advisories.upload")}
      description={t("securityBaseline.advisories.uploadHint")}
      submitLabel={t("securityBaseline.advisories.uploadSubmit")}
      submitDisabled={!file || !sig}
      onClose={onClose}
      onSubmit={async () => {
        if (!file || !sig) {
          return false;
        }
        const signature = signatureHex(new Uint8Array(await sig.arrayBuffer()));
        setBadSig(signature === null);
        if (signature === null) {
          return false;
        }
        await call(api.POST("/advisories", { body: { json: await file.text(), signature } }));
        await queries.invalidateQueries({ queryKey: ADVISORIES_KEY });
      }}
    >
      <Field id="advisories-file" label={t("securityBaseline.advisories.file")}>
        {(a11y) => (
          <FilePicker
            id="advisories-file"
            accept=".json"
            file={file}
            onChange={setFile}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="advisories-sig"
        label={t("securityBaseline.advisories.signature")}
        error={badSig ? t("securityBaseline.advisories.badSignature") : undefined}
      >
        {(a11y) => (
          <FilePicker
            id="advisories-sig"
            accept=".sig"
            file={sig}
            onChange={(f) => {
              setSig(f);
              setBadSig(false);
            }}
            {...a11y}
          />
        )}
      </Field>
    </FormDialog>
  );
}
