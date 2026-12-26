// 删除门禁：带「删除 / 移除」的按钮，点下去之前要先问一句。
//
// 背景（2026-12-26 所有者）：「删除端点的时候，这种删除操作你居然不会要二次
// 确认？这个是非常不好的习惯」。当时端点、关系、表情三处删除都是一点就删。
// 这个文件把「删除类按钮必须先确认」变成每次 npm test 都检查的事实。
//
// 判据：按钮文字或 aria-label / title 里有「删除」「移除」，它往上 14 行内的
// onClick 要经过确认 —— 调用名里带 ask / confirm / pending（各处确认弹窗的
// 写法），或者整个文件在 ALLOW 里写明理由。
//
// @ts-expect-error type error without @types/node package
import fs from "node:fs";
// @ts-expect-error type error without @types/node package
import path from "node:path";
import { describe, it, expect } from "vitest";

// @ts-expect-error type error without @types/node package
const SRC = path.resolve(process.cwd(), "src");

const LABEL = /(?:>\s*(?:删除|移除)[^<]{0,12}<|^\s*(?:删除|移除)[^<>{}=]{0,12}\s*$|(?:aria-label|title)=\{?[`"'][^`"']*(?:删除|移除))/;
const GUARDED = /ask|confirm|Confirm|pending|Pending|setMarked|toggleDelete|markDelete/;

// 不需要再问一次的「删除」。每条写清为什么。
const ALLOW: Array<{ file: string; contains: string; reason: string }> = [
  { file: "components/useConfirm.tsx", contains: "删除", reason: "确认框自己的按钮" },
  { file: "narrative/Composer.tsx", contains: "移除这张图", reason: "还没发出的附件，移除只影响输入框，随手可再加" },
  { file: "layout/SceneManager.tsx", contains: "撤销删除", reason: "只是标记，保存时另有确认框（删除节点）" },
  { file: "sessions/WorldCreationWizard.tsx", contains: "移除${intent.name}", reason: "向导里的角色建议，移除只是不采纳，随时能再生成" },
];

function walk(dir: string, out: string[] = []): string[] {
  for (const name of fs.readdirSync(dir)) {
    const full = path.join(dir, name);
    if (fs.statSync(full).isDirectory()) {
      if (name === "mock" || name === "node_modules") continue;
      walk(full, out);
    } else if (name.endsWith(".tsx") && !name.endsWith(".test.tsx")) {
      out.push(full);
    }
  }
  return out;
}

describe("删除类按钮先确认", () => {
  it("每个删除 / 移除按钮的点击都经过确认", () => {
    const bad: string[] = [];
    for (const file of walk(SRC)) {
      const rel = path.relative(SRC, file).split(path.sep).join("/");
      const lines: string[] = fs.readFileSync(file, "utf8").split("\n");
      lines.forEach((line, i) => {
        if (!LABEL.test(line)) return;
        if (/^\s*(\/\/|\*|\{\/\*)/.test(line)) return;
        if (ALLOW.some((a) => a.file === rel && line.includes(a.contains))) return;
        const from = Math.max(0, i - 14);
        const near = lines.slice(from, i + 8);
        //  确认框自己的「删除」按钮：它就是确认。
        if (near.slice(Math.max(0, i - from - 6), i - from + 1).some((l) => l.includes("AlertDialogAction"))) return;
        //  每个 onClick 连同其后三行（多行箭头函数）一起看。
        const clicks = near
          .map((l, k) => (l.includes("onClick=") ? near.slice(k, k + 4).join("\n") : null))
          .filter((c): c is string => c !== null);
        if (clicks.length === 0) return; // 不是按钮（说明文字、标题）
        if (!clicks.some((c) => GUARDED.test(c))) bad.push(`${rel}:${i + 1}  ${line.trim()}`);
      });
    }
    expect(bad, `这些删除按钮没有先确认：\n${bad.join("\n")}`).toEqual([]);
  });
});

// 所有者 2026-12-26：界面文案里不要拿真实角色当例子（「米迦勒」出现在语音
// 设置的占位里），也不要点名某一家服务（Aurivox 只是常用后端，兼容目标是通用
// OpenAI 兼容接口）。注释里提可以，界面上的字不行。
const NAMED = /米迦勒|Aurivox/;
describe("界面文案不点名", () => {
  it("组件的界面文字里没有真实角色名或某一家服务", () => {
    const bad: string[] = [];
    for (const file of walk(SRC)) {
      const rel = path.relative(SRC, file).split(path.sep).join("/");
      const lines: string[] = fs.readFileSync(file, "utf8").split("\n");
      let inBlock = false;
      lines.forEach((line, i) => {
        const t = line.trim();
        if (t.startsWith("/*") || t.startsWith("{/*")) inBlock = !t.includes("*/");
        else if (inBlock) {
          if (t.includes("*/")) inBlock = false;
          return;
        }
        if (/^(\/\/|\*|\{\/\*|\/\*)/.test(t)) return;
        const code = line.replace(/\/\/.*$/, "");
        if (NAMED.test(code)) bad.push(`${rel}:${i + 1}  ${t}`);
      });
    }
    expect(bad, `界面文字点了名：\n${bad.join("\n")}`).toEqual([]);
  });
});
