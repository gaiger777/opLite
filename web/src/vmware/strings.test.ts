import { createInstance } from "i18next";

import { loadExportStrings } from "@/exports/strings";
import { loadMigrateStrings } from "@/migrate/strings";
import { loadVmwareStrings } from "@/vmware/strings";

// 첫 화면 묶음의 i18n에는 VMware·내보내기 문구가 없다 — 그 경로(또는 내보내기 대화상자)를 열 때 두 언어를 받아 더한다.
const fresh = vi.hoisted(() => ({ i18n: null as unknown as import("i18next").i18n }));
vi.mock("@/i18n", async () => {
  const en = (await import("@/i18n/en.json")).default;
  const ko = (await import("@/i18n/ko.json")).default;
  fresh.i18n = createInstance();
  await fresh.i18n.init({
    resources: { en: { translation: en }, ko: { translation: ko } },
    lng: "ko",
    fallbackLng: "en",
  });
  return { default: fresh.i18n };
});

it("adds the migration, VMware and export strings of both languages when their views load", async () => {
  expect(fresh.i18n.exists("vmware.sources.title")).toBe(false);
  expect(fresh.i18n.exists("migrations.wizard.title")).toBe(false);
  expect(fresh.i18n.exists("vmExports.dialog.title")).toBe(false);
  // 보기 이름과 VM 메뉴 항목은 첫 화면 묶음에 있다
  expect(fresh.i18n.t("nav.menu.migrate")).toBe("이전·가져오기");
  expect(fresh.i18n.t("vms.action.export")).toBe("OVA로 내보내기…");
  // 이전·가져오기 화면을 열면 VMware 문구도 함께 받는다(원본 단계가 쓴다).
  await loadMigrateStrings();
  await loadExportStrings();
  expect(fresh.i18n.t("migrations.wizard.title")).toBe("새 이전");
  expect(fresh.i18n.getFixedT("en")("migrations.wizard.title")).toBe("New migration");
  expect(fresh.i18n.t("vmware.wizard.step.policy")).toBe("방식·일정");
  expect(fresh.i18n.getFixedT("en")("vmware.wizard.step.policy")).toBe("Mode and schedule");
  expect(fresh.i18n.t("vmExports.dialog.submit")).toBe("내보내기");
  // 서버 오류 코드와 다듬은 문구(계획 72 리뷰 2)
  expect(fresh.i18n.t("vmware.errors.password_required")).toBe(
    "호스트·포트·사용자를 변경하면 비밀번호를 다시 입력하세요.",
  );
  expect(fresh.i18n.getFixedT("en")("vmware.errors.password_required")).toBe(
    "Enter the password again when you change the host, port or user.",
  );
  expect(fresh.i18n.t("vmware.wizard.errors.tooMany")).toBe(
    "계획 하나에 VM은 200대까지입니다. 여러 계획으로 분할하세요.",
  );
  // 원래 문구는 그대로
  expect(fresh.i18n.t("nav.migrationSources")).toBe("원본 연결");
  await loadMigrateStrings();
  await loadVmwareStrings();
});
