// 역할별 메뉴 화면의 문구: 화면 조각과 함께 온다(맨 위 키 `roleMenus` 하나).
import i18n from "@/i18n";
import en from "@/roleMenus/i18n/en.json";
import ko from "@/roleMenus/i18n/ko.json";

i18n.addResourceBundle("en", "translation", en, false, false);
i18n.addResourceBundle("ko", "translation", ko, false, false);
