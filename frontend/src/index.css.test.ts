import { describe, it, expect } from "vitest";

// `node:fs` is how the CSS is read back as text: the values it declares are
// consumed by the browser at runtime, and jsdom neither applies the cascade
// nor parses `oklch()`. A `?raw` import cannot serve here — the Tailwind Vite
// plugin claims every `.css` import and hands back an empty string.
//
// Declaring the one function used (instead of installing @types/node, which
// the project does not otherwise depend on) keeps `tsc --noEmit` clean while
// vitest still resolves the real module.
declare function require(name: "node:fs"): { readFileSync(path: string, enc: string): string };

// Resolved from the vitest root (frontend/) rather than import.meta.url,
// which Vite's transform does not leave as a file: URL.
const css = require("node:fs").readFileSync("src/index.css", "utf-8");

const declared = (name: string) => {
  const m = new RegExp(`--${name}\\s*:\\s*([^;]+);`).exec(css);
  return m ? m[1].trim() : null;
};

describe("FORM-1 design tokens", () => {
  it("declares the four surface steps as a monotonic OKLCH ladder", () => {
    const steps = ["bg-canvas", "bg-rail", "bg-raised", "bg-overlay"].map(declared);
    expect(steps.length).toBe(4);
    const lightness = steps.map((v) => Number(/oklch\(([.\d]+)/.exec(v!)![1]));
    // 相邻差 ≥0.03：层级只靠明度，不靠阴影
    for (let i = 1; i < lightness.length; i++) {
      expect(lightness[i] - lightness[i - 1]).toBeGreaterThanOrEqual(0.03);
    }
  });

  it("declares four text rungs in descending lightness", () => {
    const weights = ["fg", "fg-muted", "fg-subtle", "fg-faint"].map(declared);
    const l = weights.map((v) => Number(/oklch\(([.\d]+)/.exec(v!)![1]));
    expect(l[0]).toBeGreaterThan(l[1]);
    expect(l[1]).toBeGreaterThan(l[2]);
    expect(l[2]).toBeGreaterThan(l[3]);
  });

  it("declares three edge steps at rising opacity", () => {
    const opacities = ["edge-hairline", "edge-border", "edge-strong"].map((n) => {
      const v = declared(n)!;
      const m = /(\d+)%/.exec(v);
      expect(m).toBeTruthy();
      return Number(m![1]);
    });
    expect(opacities[0]).toBeLessThan(opacities[1]);
    expect(opacities[1]).toBeLessThan(opacities[2]);
  });

  it("keeps exactly one accent colour for the MACHINE channel", () => {
    // 旧的角色色槽与 accent-dim 一律废除 —— 一个颜色只说一件事。
    expect(declared("accent")).toBe("oklch(.80 .11 82)");
    expect(declared("accent-dim")).toBeNull();
    expect(declared("bg")).toBeNull();
    expect(declared("bg-card")).toBeNull();
    expect(declared("bg-hover")).toBeNull();
    expect(declared("border")).toBeNull();
  });

  it("declares the five machine states plus life states", () => {
    for (const name of ["idle", "working", "degraded", "error", "inactive"]) {
      expect(declared(name)).toBeTruthy();
    }
    // 正常刻意缺席：健康是不需要被看见的状态
    expect(declared("life-healthy")).toBeNull();
  });

  it("maps the tokens into Tailwind v4 via @theme inline", () => {
    // `inline` 而非 `@theme`：所有值都是 var() 引用，utility 必须在运行时
    // 解析到 :root，否则换肤失效。
    expect(css).toContain("@theme inline");
    for (const t of ["canvas", "rail", "raised", "overlay", "fg-muted", "hairline", "accent"]) {
      expect(css).toContain(`--color-${t}:`);
    }
  });

  it("sets the narrative body in serif at no less than 15px", () => {
    const body = /\.message-text\s*\{([^}]*)\}/s.exec(css)![1];
    expect(body).toContain("serif");
    const size = /font-size:\s*([\d.]+)px/.exec(body)![1];
    expect(Number(size)).toBeGreaterThanOrEqual(15);
  });
});
