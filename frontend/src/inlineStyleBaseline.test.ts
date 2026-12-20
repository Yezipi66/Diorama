// 内联样式基线：token 已收进变量之后，剩余的 `style={{…}}` 只减不增。
//
// 背景（2026-12-20）：481 处静态内联样式已迁成 utility class（style-codemod），
// 剩下的 285 处分两类 —— **动态值**（位置、裁剪、主题色等运行时值，本来就该
// 内联）与**尚未迁移的静态值**（codemod 映射不到的复合属性，逐批人工迁）。
// 这个基线把「各文件不许比现在更多」变成每次 npm test 都检查的事实；
// 迁移一批就同步调低一批的数字。照 copyguard.test.ts 的「存量只减不增」模式。
//
// @ts-expect-error type error without @types/node package
import fs from "node:fs";
// @ts-expect-error type error without @types/node package
import path from "node:path";
import { describe, it, expect } from "vitest";

// @ts-expect-error type error without @types/node package
const SRC = path.resolve(process.cwd(), "src");

/** 各文件当前的内联 style 出现次数（2026-12-21 v3 批次后校准）。只许往下改。 */
const BASELINE: Record<string, number> = {
  "layout/CharacterManager.tsx": 73,
  "layout/SceneManager.tsx": 28,
  "character/CardProposalPanel.tsx": 26,
  "layout/CharExchange.tsx": 23,
  "character/PortraitManagerModal.tsx": 18,
  "world/MemoryPanel.tsx": 14,
  "layout/LorebookManager.tsx": 14,
  "layout/CropEditor.tsx": 11,
  "character/CardFieldRow.tsx": 8,
  "world/WorldManager.tsx": 8,
  "world/StoryBook.tsx": 5,
  "layout/ThreeColumn.tsx": 4,
  "sessions/WorldCreationWizard.tsx": 3,
};

function countFile(file: string): number {
  // 基线循环传相对键、新大户循环传绝对路径 —— resolve 两者都正确。
  const full = path.resolve(SRC, file);
  const lines: string[] = fs.readFileSync(full, "utf8").split("\n");
  return lines.reduce((n: number, line: string) => n + (line.match(/style=\{\{/g)?.length ?? 0), 0);
}

function walk(dir: string, out: string[] = []): string[] {
  for (const name of fs.readdirSync(dir)) {
    const full = path.join(dir, name);
    if (fs.statSync(full).isDirectory()) walk(full, out);
    else if (/\.(ts|tsx)$/.test(name) && !/\.test\.(ts|tsx)$/.test(name)) out.push(full);
  }
  return out;
}

describe("内联样式基线", () => {
  it("基线里的每个文件都还存在（改名要同步改基线）", () => {
    const stale = Object.keys(BASELINE).filter((f) => !fs.existsSync(path.join(SRC, f)));
    expect(stale).toEqual([]);
  });

  it("各文件的内联 style 只减不增", () => {
    const regressed: string[] = [];
    for (const [file, limit] of Object.entries(BASELINE)) {
      if (!fs.existsSync(path.join(SRC, file))) continue;
      const n = countFile(file);
      if (n > limit) regressed.push(`${file}: ${n} > 基线 ${limit}`);
    }
    expect(regressed).toEqual([]);
  });

  it("基线之外没有新的内联大户（超过 3 处就要入册）", () => {
    const newcomers: string[] = [];
    for (const file of walk(SRC)) {
      const rel = path.relative(SRC, file).split(path.sep).join("/");
      if (rel in BASELINE) continue;
      const n = countFile(file);
      if (n > 3) newcomers.push(`${rel}: ${n}`);
    }
    expect(newcomers).toEqual([]);
  });
});
