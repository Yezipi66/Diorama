import { describe, it, expect } from "vitest";
import { charFailureText, charImportNoteText } from "./charExchangeText";

/**
 * 回执文案的契约：后端只给码，中文句子必须在这里凑齐。
 * 这些断言同时是「界面不许出现英文句子」的守卫 —— 后端 Display 是英文散文，
 * 一旦有人把它当文案塞回来，这里的未知码用例会露出来。
 */
describe("角色包回执文案", () => {
  it("失败码译成中文，并带上可展示的具体对象", () => {
    expect(charFailureText({ code: "missing_entry", detail: "card.json" })).toBe(
      "包内缺少必需文件：card.json",
    );
    expect(charFailureText({ code: "malformed", detail: "history.json" })).toBe(
      "包内文件格式不正确：history.json",
    );
    expect(charFailureText({ code: "unknown_baseline", detail: "v3" })).toBe(
      "指定的基线版本 v3 不在包内",
    );
    expect(charFailureText({ code: "unwritable", detail: "苏晚.char" })).toBe(
      "写入文件失败：苏晚.char",
    );
  });

  it("没有具体对象时只说结果，不留下空的冒号", () => {
    expect(charFailureText({ code: "unreadable", detail: null })).toBe("不是可读取的 .char 包");
    expect(charFailureText({ code: "nameless", detail: null })).toBe("角色卡没有填写角色名");
    expect(charFailureText({ code: "history", detail: null })).toBe("版本记录读取或写入失败");
  });

  it("每个已知失败码都有中文句子（不落到兜底）", () => {
    const codes = [
      "unreadable",
      "unsafe_entry",
      "missing_entry",
      "entry_unreadable",
      "malformed",
      "nameless",
      "unknown_baseline",
      "mint",
      "card_load",
      "history",
      "unwritable",
    ];
    for (const code of codes) {
      const text = charFailureText({ code, detail: null });
      expect(text, code).not.toBe("角色包处理失败");
      // 除了扩展名 `.char`，句子必须是中文：后端英文散文不该出现在界面。
      expect(text.replace(/\.char/g, ""), code).not.toMatch(/[A-Za-z]/);
    }
  });

  it("未知码说结果，不把码摊给用户", () => {
    expect(charFailureText({ code: "brand_new_code", detail: "x" })).toBe("角色包处理失败");
  });

  it("导入说明码译成中文；未知说明码不显示", () => {
    expect(charImportNoteText("clean")).toBe("正常导入");
    expect(charImportNoteText("same_name")).toBe("同名角色已并存导入（未覆盖原有）");
    expect(charImportNoteText("some_future_note")).toBeNull();
  });
});
