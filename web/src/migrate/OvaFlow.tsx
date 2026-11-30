import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";

import { useList } from "@/api/live";
import { useOptionalPrincipal } from "@/auth/AuthProvider";
import { Field } from "@/components/Field";
import { Input } from "@/components/ui/input";
import { importNameError } from "@/imports/imports";
import { startOvaUpload } from "@/imports/ova";
import { formatBytes } from "@/lib/format";
import type { FlowProps } from "@/migrate/flow";
import { ImportTargetStep } from "@/migrate/ImportTargetStep";
import { StepForm } from "@/migrate/WizardSteps";
import { nameFromFile, type UploadState } from "@/storage/upload";

/**
 * OVA·OVF 원본: ① "파일 올리기" — 파일을 고르고 가져오기 이름을 정한다(이름은 파일 이름에서 제안). 올리기는 알림의 진행률로
 * 이어진다. ② "대상 맞추기" — 마법사 안에서 다 올리기를 기다렸다가 서버가 풀어 본 가져오기의 실행 폼을 보인다(계획 80 리뷰 1 —
 * 예전에는 목록으로 나가 알림의 "검토"로 이어 가야 했다).
 */
export function OvaFlow({ onBack, onStep }: FlowProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const imports = useList("vm-import");
  // 파일은 접속한 노드로 간다(whoami가 알린다, 이미지 올리기와 같다).
  const serving = useOptionalPrincipal()?.node;
  const here = serving?.name ?? "—";
  const [file, setFile] = useState<File | null>(null);
  const [name, setName] = useState("");
  const [errors, setErrors] = useState<Record<string, string>>({});
  // 올리기를 시작한 가져오기 이름(그다음은 대상 맞추기 단계)
  const [sent, setSent] = useState<string | null>(null);
  // 올리기 상태(알림과 같다 — 실패·취소면 마법사 안에서 다시 올린다, 리뷰 2 중요 1)
  const [upload, setUpload] = useState<UploadState | null>(null);
  useEffect(() => onStep(sent === null ? 1 : 2), [sent, onStep]);

  function choose(chosen: File | null) {
    setFile(chosen);
    if (chosen) {
      setName(nameFromFile(chosen.name));
    }
  }

  async function submit() {
    const found: Record<string, string> = {};
    if (!file) {
      found.file = "uploads.errors.file";
    }
    const nameError = importNameError(name, imports.data?.map((i) => i.name) ?? []);
    if (nameError) {
      found.name = nameError;
    }
    setErrors(found);
    if (Object.keys(found).length > 0) {
      return false;
    }
    // 진행률은 알림에 보인다. 다 올리면 이 마법사가 대상 맞추기를 잇는다(알림의 "검토"도 가져오기 화면을 연다).
    setUpload({ kind: "sending", percent: 0 });
    startOvaUpload(
      file!,
      name,
      t,
      (imp) => void navigate(`/imports/${encodeURIComponent(imp)}`),
      setUpload,
    );
  }

  if (sent !== null) {
    return (
      <ImportTargetStep
        name={sent}
        upload={upload}
        onRetry={() => {
          setSent(null);
          setUpload(null);
        }}
      />
    );
  }

  return (
    <StepForm
      title={t("imports.uploadTitle")}
      description={t("imports.uploadDescription", { node: here })}
      submitLabel={t("migrations.ova.submit")}
      onBack={onBack}
      onClose={() => setSent(name)}
      onSubmit={submit}
    >
      {!serving && (
        <p role="alert" className="text-sm text-destructive">
          {t("uploads.unknownNode")}
        </p>
      )}
      <Field
        id="ova-file"
        label={t("imports.file")}
        error={errors.file}
        help={file ? formatBytes(file.size) : t("help.imports.ovaFile")}
      >
        {(a11y) => (
          <Input
            id="ova-file"
            type="file"
            accept=".ova"
            onChange={(e) => choose(e.target.files?.[0] ?? null)}
            {...a11y}
          />
        )}
      </Field>
      <Field
        id="ova-name"
        label={t("common.name")}
        error={errors.name}
        help={t("help.imports.ovaName")}
      >
        {(a11y) => (
          <Input id="ova-name" value={name} onChange={(e) => setName(e.target.value)} {...a11y} />
        )}
      </Field>
    </StepForm>
  );
}
