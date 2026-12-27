// 样式门禁：组件里只用 index.css 定义的设计变量，不现场造颜色、字号、圆角。
//
// 背景（2026-12-20）：同一个「弱化灰」曾在组件里直接写了 80 多次
// color-mix(...)，字号散落 9 到 22px 十来种。值收进 index.css 的变量之后，
// 这个文件把「不准再写字面值」变成每次 npm test 都检查的事实，照
// copyguard.test.ts 的做法。
//
// 要新的颜色或字号：先在 index.css 里加变量（从已有 shadcn 变量派生，
// 写明用途），再在组件里引用。不要往 ALLOW 里加条目来绕过。
//
// @ts-expect-error type error without @types/node package
import fs from "node:fs";
// @ts-expect-error type error without @types/node package
import path from "node:path";
import { describe, it, expect } from "vitest";

// @ts-expect-error type error without @types/node package
const SRC = path.resolve(process.cwd(), "src");

const RULES: Array<{ id: string; re: RegExp; hint: string }> = [
  {
    id: "raw-color",
    re: /color-mix\(|\brgba?\(|\bhsla?\(|#[0-9a-fA-F]{6}\b|#[0-9a-fA-F]{3}\b(?=["'`;, )])/,
    hint: "用 index.css 的颜色变量（--subtle-foreground / --border-hairline / --scrim …）",
  },
  {
    id: "font-size",
    re: /fontSize:\s*\d|font-size:\s*\d|\btext-\[\d+(?:\.\d+)?px\]/,
    hint: "用字号档：var(--text-caption) 或 text-caption 之类",
  },
  {
    id: "radius",
    re: /borderRadius:\s*\d/,
    hint: "用 var(--radius-sm|md|lg|xl)",
  },
  {
    //  2026-12-21 内联样式迁移写出过 119 处 `text-text-xs`、`border-t1`：tailwind
    //  不认，字号整片丢掉，安卓再按段落长短自动放大，界面字号乱跳。
    id: "dead-utility",
    re: /\btext-text-[a-z]|\bborder-[tblrxy]1\b|\brounded-radius-|\bbg-bg-|\bfont-font-/,
    hint: "这些类名 tailwind 不生成：text-text-xs → text-xs，border-t1 → border-t",
  },
  {
    id: "alias",
    re: /\bborder-border\/\d+|\btext-muted-foreground\/\d+|\bbg-black\/\d+|\bhover:bg-muted\/\d+/,
    hint: "已有同义变量：border-border-hairline / text-subtle-foreground / bg-scrim / hover:bg-hover-surface",
  },
  {
    // 2026-12-28 UI 第二守则 #1：别给每行加彩色左边框。左侧标记用中性描边
    // （引用块 border-border）或底色区分（bg-muted/40），彩色强调条一律不加。
    id: "accent-left-bar",
    re: /\bborder-l-[24]\b(?=[^]*\bborder-(?:primary|destructive|warning|success|info)\b)/,
    hint: "别给每行加彩色左边框（UI 第二守则 #1）：用中性描边或底色区分",
  },
];

// 少数确实不是界面配色的字面值。每条写清为什么。
const ALLOW: Array<{ file: string; rule: string; reason: string; contains?: string }> = [
  { file: "layout/managerTokens.ts", rule: "raw-color", reason: "管理页共享样式表本身，按钮危险态的派生色定义在这里" },
  { file: "layout/CharacterManager.tsx", rule: "raw-color", contains: '"#', reason: "THEME_PRESETS：用户给角色挑的主题色数据，不是界面配色" },
  { file: "layout/appearancePrefs.ts", rule: "raw-color", contains: "linear-gradient(to left", reason: "立绘渐隐遮罩，rgba 表示的是透明度而不是颜色" },
  { file: "layout/CharacterManager.tsx", rule: "raw-color", contains: "hsl(${hue}", reason: "色相滑块算出来的角色主题色，同样是用户数据" },
  { file: "narrative/AttachmentStrip.tsx", rule: "alias", contains: "bg-black/80", reason: "看大图的灯箱，比普通弹窗遮罩更暗" },
];

function walk(dir: string, out: string[] = []): string[] {
  for (const name of fs.readdirSync(dir)) {
    const full = path.join(dir, name);
    if (fs.statSync(full).isDirectory()) walk(full, out);
    else if (/\.(ts|tsx)$/.test(name) && !/\.test\.(ts|tsx)$/.test(name)) out.push(full);
  }
  return out;
}

function isComment(line: string): boolean {
  const t = line.trim();
  return t.startsWith("//") || t.startsWith("*") || t.startsWith("/*");
}

describe("styleguard", () => {
  it("组件里没有现场写的颜色、字号、圆角字面值", () => {
    const hits: string[] = [];
    for (const file of walk(SRC)) {
      const rel = path.relative(SRC, file).split(path.sep).join("/");
      const lines: string[] = fs.readFileSync(file, "utf8").split("\n");
      lines.forEach((line, i) => {
        if (isComment(line)) return;
        for (const r of RULES) {
          if (!r.re.test(line)) continue;
          const allowed = ALLOW.some(
            (a) => a.file === rel && a.rule === r.id && (!a.contains || line.includes(a.contains)),
          );
          if (!allowed) hits.push(`${rel}:${i + 1} [${r.id}] ${line.trim().slice(0, 100)} → ${r.hint}`);
        }
      });
    }
    expect(hits).toEqual([]);
  });
});
