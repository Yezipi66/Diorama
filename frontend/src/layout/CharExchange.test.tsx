import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { CharExchange } from "./CharExchange";
import type {
  CharExportRow,
  CharImportRow,
  CharPackageEntry,
  CharacterSummaryDto,
} from "../api";

/**
 * 角色包管理页的守卫。
 *
 * 测的是**整条链**：选目录 → 列出包 → 勾选 → 批量导入 → 逐行回执 → 通知父级刷新。
 * 每条断言都对应一个用户能看见的后果，不钉 DOM 结构、不钉内部调用次数：
 * 换布局、改类名、把状态挪进 reducer，这些测试都应当照旧通过。
 */

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    openCharFolderDialog: vi.fn(),
    listCharPackages: vi.fn(),
    importCharacterChars: vi.fn(),
    exportCharacterChars: vi.fn(),
  };
});

import {
  openCharFolderDialog,
  listCharPackages,
  importCharacterChars,
  exportCharacterChars,
} from "../api";

const characters: CharacterSummaryDto[] = [
  { character_id: "char_00000001", name: "苏晚", species: "human", active: true },
  { character_id: "char_00000002", name: "鬼差", species: "ghost", active: true },
];

const inbox = "/tmp/inbox";

const goodPackages: CharPackageEntry[] = [
  {
    path: `${inbox}/苏晚.char`,
    file_name: "苏晚.char",
    size_bytes: 2048,
    character_name: "苏晚",
    versions: 3,
    error: null,
  },
  {
    path: `${inbox}/鬼差.char`,
    file_name: "鬼差.char",
    size_bytes: 1024,
    character_name: "鬼差",
    versions: 1,
    error: null,
  },
  {
    path: `${inbox}/坏包.char`,
    file_name: "坏包.char",
    size_bytes: 12,
    character_name: null,
    versions: null,
    error: { code: "missing_entry", detail: "card.json" },
  },
];

function mount(onCastChanged = vi.fn()) {
  render(<CharExchange characters={characters} onCastChanged={onCastChanged} />);
  return { onCastChanged };
}

/** 选目录 → 后端返回给定包清单。 */
async function pickImportFolder(rows: CharPackageEntry[], dir = inbox) {
  vi.mocked(openCharFolderDialog).mockResolvedValueOnce(dir);
  vi.mocked(listCharPackages).mockResolvedValueOnce(rows);
  fireEvent.click(screen.getByRole("button", { name: /选择文件夹/ }));
  await waitFor(() => expect(vi.mocked(listCharPackages)).toHaveBeenCalled());
}

/** 回执行以 ✓ / ✗ 开头；按符号定位，不依赖行内 span 的结构。 */
function receiptLine(symbol: "✓" | "✗", ...fragments: string[]): HTMLElement {
  const line = Array.from(document.querySelectorAll<HTMLElement>("div")).find((node) => {
    const text = (node.textContent ?? "").replace(/\s+/g, " ").trim();
    return text.startsWith(symbol) && fragments.every((f) => text.includes(f));
  });
  expect(line, `没有找到「${symbol} ${fragments.join(" / ")}」这一行回执`).toBeTruthy();
  return line!;
}

function checkboxNamed(pattern: RegExp): HTMLInputElement {
  return screen.getByRole("checkbox", { name: pattern }) as HTMLInputElement;
}

beforeEach(() => {
  vi.clearAllMocks();
});

describe("导入链", () => {
  it("读不出的包默认不选、也不能选，且说明为什么", async () => {
    mount();
    await pickImportFolder(goodPackages);

    // 可读的两个默认勾上，坏包不勾且禁用 —— 否则用户会以为它也会被导入。
    expect(checkboxNamed(/苏晚/).checked).toBe(true);
    expect(checkboxNamed(/鬼差/).checked).toBe(true);
    expect(checkboxNamed(/坏包/).checked).toBe(false);
    expect(checkboxNamed(/坏包/).disabled).toBe(true);

    // 全选只覆盖可读的，并当面把「2 可读 / 1 读不出」说清。
    expect(document.body.textContent).toContain("2 个可读，1 个读不出");

    // 原因要能被用户读懂：中文、点名具体对象，且不是后端 Display 的英文散文。
    // 具体措辞由文案层（charExchangeText.test.ts）负责，这里只管链条成立。
    const line = document.body.textContent ?? "";
    expect(line).toContain("card.json");
    expect(line).toMatch(/[\u4e00-\u9fa5]/);
    expect(line).not.toMatch(/cannot read|permission denied/);
  });

  it("只把勾选的包送去导入", async () => {
    mount();
    await pickImportFolder(goodPackages);
    vi.mocked(importCharacterChars).mockResolvedValueOnce([
      { path: `${inbox}/鬼差.char`, ok: true, character_id: "char_00000009", name: "鬼差", versions: 1, note: "clean", error: null },
    ]);

    fireEvent.click(checkboxNamed(/苏晚/));
    fireEvent.click(screen.getByRole("button", { name: /导入选中/ }));

    await waitFor(() =>
      expect(vi.mocked(importCharacterChars)).toHaveBeenCalledWith([`${inbox}/鬼差.char`]),
    );
    // 没勾的那个不该被顺手带走。
    expect(vi.mocked(importCharacterChars).mock.calls[0][0]).not.toContain(`${inbox}/苏晚.char`);
  });

  it("批量里部分失败：成功与失败各自可辨，计数对得上，并通知父级刷新", async () => {
    const { onCastChanged } = mount();
    await pickImportFolder(goodPackages);

    const rows: CharImportRow[] = [
      { path: `${inbox}/苏晚.char`, ok: true, character_id: "char_00000008", name: "苏晚", versions: 3, note: "same_name", error: null },
      { path: `${inbox}/鬼差.char`, ok: false, character_id: null, name: null, versions: null, note: null, error: { code: "nameless", detail: null } },
    ];
    vi.mocked(importCharacterChars).mockResolvedValueOnce(rows);

    fireEvent.click(screen.getByRole("button", { name: /导入选中/ }));
    await waitFor(() => expect(document.body.textContent).toContain("成功 1 个，共 2 个"));

    const okLine = receiptLine("✓", "苏晚", "char_00000008", "3 个版本");
    expect(okLine.textContent).toContain("同名");
    expect(okLine.textContent).not.toContain("same_name");
    const failLine = receiptLine("✗", "鬼差");
    expect(failLine.textContent).toContain("角色名");
    expect(failLine.textContent).not.toContain("nameless");

    // 有一个成功才通知父级：否则父级会为一次空导入白刷新。
    expect(onCastChanged).toHaveBeenCalledTimes(1);
  });

  it("一份都没导入成功时，不通知父级刷新", async () => {
    const { onCastChanged } = mount();
    await pickImportFolder(goodPackages.slice(0, 1));

    vi.mocked(importCharacterChars).mockResolvedValueOnce([
      { path: `${inbox}/苏晚.char`, ok: false, character_id: null, name: null, versions: null, note: null, error: { code: "unreadable", detail: null } },
    ]);

    fireEvent.click(screen.getByRole("button", { name: /导入选中/ }));
    await waitFor(() => expect(document.body.textContent).toContain("成功 0 个，共 1 个"));

    expect(onCastChanged).not.toHaveBeenCalled();
  });

  it("整批请求失败时把原因说出来，不静默", async () => {
    const { onCastChanged } = mount();
    await pickImportFolder(goodPackages.slice(0, 1));
    vi.mocked(importCharacterChars).mockRejectedValueOnce({ reason: "存储被占用" });

    fireEvent.click(screen.getByRole("button", { name: /导入选中/ }));

    await waitFor(() => {
      expect(document.body.textContent).toContain("批量导入失败");
      expect(document.body.textContent).toContain("存储被占用");
    });
    expect(onCastChanged).not.toHaveBeenCalled();
  });

  it("重新选目录时点取消：已有清单与回执都不被清掉", async () => {
    mount();
    await pickImportFolder(goodPackages.slice(0, 1));
    vi.mocked(importCharacterChars).mockResolvedValueOnce([
      { path: `${inbox}/苏晚.char`, ok: true, character_id: "char_00000008", name: "苏晚", versions: 3, note: "clean", error: null },
    ]);
    fireEvent.click(screen.getByRole("button", { name: /导入选中/ }));
    await waitFor(() => expect(document.body.textContent).toContain("成功 1 个，共 1 个"));

    // 再点一次目录按钮，用户在系统对话框里点了取消。
    vi.mocked(openCharFolderDialog).mockResolvedValueOnce(null);
    fireEvent.click(screen.getByRole("button", { name: new RegExp(inbox) }));

    await waitFor(() => expect(vi.mocked(openCharFolderDialog)).toHaveBeenCalledTimes(2));
    expect(vi.mocked(listCharPackages)).toHaveBeenCalledTimes(1);
    expect(checkboxNamed(/苏晚/).checked).toBe(true);
    expect(document.body.textContent).toContain("成功 1 个，共 1 个");
  });
});

describe("导出链", () => {
  async function openExportTab() {
    fireEvent.click(screen.getByRole("button", { name: "角色导出" }));
    await waitFor(() => expect(checkboxNamed(/char_00000001/)).toBeTruthy());
  }

  it("缺目录或缺选中时按钮不可点，并说明缺的是哪一样", async () => {
    mount();
    await openExportTab();

    const exportButton = () =>
      screen.getByRole("button", { name: /导出选中/ }) as HTMLButtonElement;
    expect(exportButton().disabled).toBe(true);
    expect(document.body.textContent).toContain("未选择导出目录");

    fireEvent.click(checkboxNamed(/char_00000001/));
    // 选了人但还没选目录：仍不可点。
    expect(exportButton().disabled).toBe(true);
  });

  it("取消选择导出目录：已勾选的角色不被清掉", async () => {
    mount();
    await openExportTab();
    fireEvent.click(checkboxNamed(/char_00000001/));

    vi.mocked(openCharFolderDialog).mockResolvedValueOnce(null);
    fireEvent.click(screen.getByRole("button", { name: /选择导出目录/ }));

    await waitFor(() => expect(vi.mocked(openCharFolderDialog)).toHaveBeenCalled());
    expect(checkboxNamed(/char_00000001/).checked).toBe(true);
    expect((screen.getByRole("button", { name: /导出选中/ }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("只导出勾选的角色，回执逐行说明写到了哪 / 为什么失败", async () => {
    mount();
    await openExportTab();
    fireEvent.click(checkboxNamed(/char_00000001/));

    vi.mocked(openCharFolderDialog).mockResolvedValueOnce("/tmp/out");
    fireEvent.click(screen.getByRole("button", { name: /选择导出目录/ }));
    await waitFor(() => expect(document.body.textContent).toContain("/tmp/out"));

    const rows: CharExportRow[] = [
      { character_id: "char_00000001", name: "苏晚", ok: true, path: "/tmp/out/苏晚.char", versions: 3, error: null },
      { character_id: "char_00000002", name: "鬼差", ok: false, path: null, versions: null, error: { code: "unwritable", detail: "鬼差.char" } },
    ];
    vi.mocked(exportCharacterChars).mockResolvedValueOnce(rows);

    fireEvent.click(screen.getByRole("button", { name: /导出选中/ }));

    await waitFor(() =>
      expect(vi.mocked(exportCharacterChars)).toHaveBeenCalledWith(["char_00000001"], "/tmp/out"),
    );
    await waitFor(() => expect(document.body.textContent).toContain("成功 1 个，共 2 个"));

    expect(receiptLine("✓", "苏晚", "/tmp/out/苏晚.char").textContent).toContain("3 个版本");
    const failLine = receiptLine("✗", "鬼差", "鬼差.char");
    expect(failLine.textContent).not.toContain("unwritable");
  });
});
