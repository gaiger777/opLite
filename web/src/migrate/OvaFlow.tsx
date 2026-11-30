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
import { StepForm } from "@/migrate/WizardSteps";
import { nameFromFile } from "@/storage/upload";

/**
 * OVA·OVF 원본의 "파일 올리기" 단계: 파일을 고르고 가져오기 이름을 정한다(이름은 파일 이름에서 제안). 올리기는 알림의
 * 진행률로 이어지고 화면은 이전·가져오기 목록으로 간다. 서버가 OVA를 풀어 본 뒤 대상 맞추기·확인은 가져오기 화면(알림의
 * "검토")에서 한다.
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
  useEffect(() => onStep(1), [onStep]);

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
    // 진행률은 알림에 보인다. 다 올리면 알림의 "검토"가 가져오기 화면을 연다.
    startOvaUpload(file!, name, t, (imp) => void navigate(`/imports/${encodeURIComponent(imp)}`));
  }

  return (
    <StepForm
      title={t("imports.uploadTitle")}
      description={t("imports.uploadDescription", { node: here })}
      submitLabel={t("uploads.submit")}
      onBack={onBack}
      onClose={() => void navigate("/migrations?source=import")}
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
      <p className="text-xs text-muted-foreground">{t("migrations.ova.next")}</p>
    </StepForm>
  );
}
