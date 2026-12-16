// 스토리지 만들기 조각의 문(만들기 개편 CX-3): 목록 화면은 이 파일을 `import()`로만 부른다 — 작성기·빠른 카드와 흐름 문구
// (`storageCreate.*` — `i18n/`)는 처음 열 때 받는다. 설계 §12의 맨 위 키 `create.<kind>`는 첫 화면 문구의 `create.pool`(만들기 메뉴 글)과
// 부딪혀 흐름 묶음 이름(`storageCreate`)을 맨 위 키로 둔다.
import { loadComposerStrings } from "@/composer/strings";
import i18n from "@/i18n";
import { loadPoolKindStrings } from "@/storage/kinds/strings";
import { loadSanStrings } from "@/storage/sanStrings";

export async function loadStorageCreateStrings(): Promise<void> {
  if (i18n.exists("storageCreate.pool.sentence", { lng: "en" })) {
    return;
  }
  const [en, ko] = await Promise.all([import("./i18n/en.json"), import("./i18n/ko.json")]);
  i18n.addResourceBundle("en", "translation", en.default, false, false);
  i18n.addResourceBundle("ko", "translation", ko.default, false, false);
}

const strings = () => Promise.all([loadComposerStrings(), loadStorageCreateStrings()]);

// 풀 작성기의 CHAP·추가 포털과 볼륨 카드의 공유 LVM 형식 설명은 SAN 문구(계획 91 `san` 묶음)를 함께 받는다.
export async function loadPoolCreate() {
  const [m] = await Promise.all([
    import("./PoolCreate"),
    strings(),
    loadSanStrings(),
    loadPoolKindStrings(),
  ]);
  return { default: m.PoolCreate };
}

export async function loadStoreCreate() {
  const [m] = await Promise.all([import("./StoreCreate"), strings()]);
  return { default: m.StoreCreate };
}

export async function loadVolumeCard() {
  const [m] = await Promise.all([import("./VolumeCard"), strings(), loadSanStrings()]);
  return { default: m.VolumeCard };
}

export async function loadImageCard() {
  const [m] = await Promise.all([import("./ImageCard"), strings()]);
  return { default: m.ImageCard };
}
