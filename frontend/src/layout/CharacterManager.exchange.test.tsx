import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { CharacterManager } from "./CharacterManager";
import { invoke } from "@tauri-apps/api/core";
import type { CharacterSummaryDto } from "../api";

/** 前端测试不碰后端：把调后端的 API 全部换成哑函数。 */
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));
vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  const sample = (name: string): CharacterSummaryDto => ({
    character_id: `char_001`,
    name,
    species: "human",
    active: true,
  });
  return {
    ...actual,
    getStartupInfo: vi.fn(async () => ({
      cards_dir: "/tmp/cards",
      store: "/tmp/store",
      user_cards: [sample("旅人")],
      characters: [sample("苏晚")],
    })),
    createCharacter: vi.fn(),
    deleteCharacter: vi.fn(),
    getCharacterCard: vi.fn(),
    editCardField: vi.fn(),
    updateCharacterHealth: vi.fn(),
    updateCharacterPosition: vi.fn(),
    getPortraitHue: vi.fn(),
    retireColdStart: vi.fn(),
    getCharacterRuntimeState: vi.fn(),
    updateCharacterEmotionalState: vi.fn(),
    addCharacterToSession: vi.fn(),
    updateCharacterRelationship: vi.fn(),
    deleteCharacterRelationship: vi.fn(),
    updateCharacterInterior: vi.fn(),
  };
});

beforeEach(() => {
  // jsdom 没有实现 scrollIntoView（角色编辑区挂载会用）—— 补一个哑实现。
  window.HTMLElement.prototype.scrollIntoView = vi.fn();
});

function mountManager(selectedId: string | null = null) {
  render(
    <CharacterManager
      sessionId={null}
      selectedId={selectedId}
      onSelect={() => {}}
      onClose={() => {}}
    />,
  );
}

describe("角色包管理入口", () => {
  it("点左下角的「导入角色」进入「角色包管理」的「角色导入」tab", async () => {
    mountManager();
    // 界面打开时是角色管理页（library），不是角色包管理。
    await waitFor(() => {
      expect(screen.getByText("角色管理")).toBeTruthy();
    });
    expect(() => screen.getByText("角色包管理")).toThrowError();

    // 点左下角的「导入角色」。
    const importBtn = screen.getByText("导入角色");
    fireEvent.click(importBtn);

    await waitFor(() => {
      expect(screen.getByText("角色包管理")).toBeTruthy();
    });
    expect(screen.getByText("角色导入")).toBeTruthy();
    expect(screen.getByText("角色导出")).toBeTruthy();
  });

  it("从角色卡右上角点「导出角色」进入「角色包管理」的「角色导出」tab", async () => {
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getByText("角色管理")).toBeTruthy();
    });
    expect(screen.getByText("导出角色")).toBeTruthy();

    fireEvent.click(screen.getByText("导出角色"));

    await waitFor(() => {
      expect(screen.getByText("角色包管理")).toBeTruthy();
    });
    expect(screen.getByText("角色导出")).toBeTruthy();
  });

  it("角色包管理页点「← 角色管理」回到角色管理页", async () => {
    mountManager();
    await waitFor(() => {
      expect(screen.getByText("角色管理")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("导入角色"));
    await waitFor(() => {
      expect(screen.getByText("角色包管理")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("← 角色管理"));
    await waitFor(() => {
      expect(screen.getByText("角色管理")).toBeTruthy();
    });
    expect(screen.queryByText("角色包管理")).toBeNull();
    expect(screen.queryByText("角色导入")).toBeNull();
  });

  it("从角色卡右上角「导出角色」进来时，该角色默认勾选（无需重新在名单里找它）", async () => {
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getByText("导出角色")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("导出角色"));
    await waitFor(() => {
      expect(screen.getByText("角色包管理")).toBeTruthy();
    });
    expect(screen.getByText("角色导出")).toBeTruthy();

    // 导出页的角色列表里，"苏晚" 这行对应的 checkbox 已经是 checked
    const label = screen.getByText("苏晚");
    const checkbox = label.closest("label")?.querySelector("input") as HTMLInputElement | null;
    expect(checkbox).not.toBeNull();
    expect(checkbox?.checked).toBe(true);

    // 全选框不是 checked（只选了这一个角色，不是全选）
    const allRow = screen.getByText("全选（1 个角色）").closest("label");
    const allCheckbox = allRow ? (allRow.querySelector("input") as HTMLInputElement) : null;
    expect(allCheckbox).not.toBeNull();
    expect(allCheckbox?.checked).toBe(false);
  });
});

describe("角色包管理：导出 tab 的反馈", () => {
  beforeEach(() => {
    window.HTMLElement.prototype.scrollIntoView = vi.fn();
  });

  it("没选导出目录时 → 先显示“未选择导出目录”，且按钮不可点", async () => {
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getByText("角色管理")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("导出角色"));
    await waitFor(() => {
      expect(screen.getByText("角色包管理")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("角色导出"));

    // 还没选目录时，提示已经挂在那里。
    await waitFor(() => {
      expect(screen.getByText("未选择导出目录")).toBeTruthy();
    });

    // 按钮是灰的（不能导）。
    const btn = screen.getByText("导出选中（1）");
    expect(btn.getAttribute("disabled")).not.toBeNull();
  });

  it("选了导出目录后点【导出选中】 → 正确调 invoke export_character_chars（按选中 ID 和目录）", async () => {
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "open_char_folder_dialog") return Promise.resolve("/tmp/export-out");
      if (cmd === "export_character_chars")
        return Promise.resolve([
          { character_id: "char_001", name: "苏晚", ok: true, path: "/tmp/export-out/苏晚.char" },
        ]);
      return Promise.resolve(undefined);
    });
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getByText("角色管理")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("导出角色"));
    await waitFor(() => {
      expect(screen.getByText("角色包管理")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("角色导出"));
    fireEvent.click(screen.getByText("选择导出目录"));

    await waitFor(() => {
      expect(screen.getByText("导出选中（1）")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("导出选中（1）"));
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith("export_character_chars", {
        characterIds: ["char_001"],
        outDir: "/tmp/export-out",
      });
    });
  });

  it("【导出选中】的 invoke 失败时 → 显示失败原因", async () => {
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "open_char_folder_dialog") return Promise.resolve("/tmp/export-out");
      if (cmd === "export_character_chars")
        return Promise.reject(new Error("导出角色包失败: 目录不可写"));
      return Promise.resolve(undefined);
    });
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getByText("角色管理")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("导出角色"));
    await waitFor(() => {
      expect(screen.getByText("角色包管理")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("角色导出"));
    fireEvent.click(screen.getByText("选择导出目录"));

    await waitFor(() => {
      expect(screen.getByText("导出选中（1）")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("导出选中（1）"));
    await waitFor(() => {
      expect(screen.getByText("导出失败：导出角色包失败: 目录不可写")).toBeTruthy();
    });
  });

  it("两个 tab 都写明“包里不进不出运行时状态”（状态只属于某局对话，卡里没地方承接）", async () => {
    mountManager();
    await waitFor(() => {
      expect(screen.getByText("角色管理")).toBeTruthy();
    });

    // 左下角「导入角色」 → 角色包管理，角色导入 tab。
    fireEvent.click(screen.getByText("导入角色"));
    await waitFor(() => {
      expect(screen.getByText("角色包管理")).toBeTruthy();
    });

    // 角色包只包含角色卡 + 版本链，不含运行时状态。
    await waitFor(() => {
      expect(screen.getByText("角色包只包含角色卡 + 版本链，不含运行时状态。")).toBeTruthy();
    });

    // 点「角色导出」tab。
    fireEvent.click(screen.getByText("角色导出"));
    await waitFor(() => {
      expect(screen.getByText("角色导出")).toBeTruthy();
    });
    await waitFor(() => {
      expect(screen.getByText("角色包只包含角色卡 + 版本链，不含运行时状态。")).toBeTruthy();
    });
  });
});
