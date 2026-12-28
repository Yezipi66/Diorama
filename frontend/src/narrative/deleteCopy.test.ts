import { describe, expect, it } from "vitest";
import { kindsOf } from "../copyRules";
import { deleteConfirmCopy, deleteToast } from "./deleteCopy";

describe("删除确认与提示按撤回设置说话", () => {
  it("全撤时说明位置也撤回", () => {
    expect(deleteConfirmCopy("all")).toContain("位置");
    expect(deleteConfirmCopy("all")).toContain("以最后一次修改为准");
  });

  it("说明记忆与角色卡改动一并撤回", () => {
    for (const mode of ["all", "keep-place"] as const) {
      expect(deleteConfirmCopy(mode)).toContain("记忆");
      expect(deleteConfirmCopy(mode)).toContain("角色卡");
    }
    expect(deleteConfirmCopy("off")).toContain("记忆");
  });

  it("说明世界、地图、章节、设定集改动与待审提议一并撤回", () => {
    for (const mode of ["all", "keep-place"] as const) {
      for (const word of ["世界结算", "世界时钟", "幕", "地图", "章节", "设定集", "待审提议"]) {
        expect(deleteConfirmCopy(mode)).toContain(word);
      }
      expect(deleteConfirmCopy(mode)).toContain("晚到的后台结果直接作废");
    }
    expect(deleteConfirmCopy("off")).toContain("世界数据");
  });

  it("位置保持时点明位置不变", () => {
    expect(deleteConfirmCopy("keep-place")).toContain("位置保持不变");
  });

  it("关闭时只删发言", () => {
    expect(deleteConfirmCopy("off")).toContain("只删除所选发言");
  });

  it("提示区分撤回、没有记录、被覆盖与关闭", () => {
    const base = { deleted: 2, tail: true, state_restored: false, deferred_cleared: false };
    expect(deleteToast({ ...base, state_restored: true, retract_enabled: true })).toContain("已撤回");
    expect(deleteToast({ ...base, unjournaled: true, retract_enabled: true })).toContain("没有变化记录");
    expect(deleteToast({ ...base, retract_enabled: true })).toContain("覆盖");
    expect(deleteToast({ ...base, retract_enabled: false })).toContain("保持现在的样子");
  });

  it("文案过门禁", () => {
    const texts = [
      deleteConfirmCopy("all"),
      deleteConfirmCopy("keep-place"),
      deleteConfirmCopy("off"),
      deleteToast({ deleted: 1, tail: false, state_restored: true, deferred_cleared: false }),
      deleteToast({ deleted: 1, tail: false, state_restored: false, unjournaled: true, deferred_cleared: false }),
      deleteToast({ deleted: 1, tail: false, state_restored: false, deferred_cleared: false }),
    ];
    for (const t of texts) expect(kindsOf(t), t).toEqual([]);
  });
});
