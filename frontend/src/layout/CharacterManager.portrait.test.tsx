import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { CharacterManager } from "./CharacterManager";
import type { CharacterCardData } from "../character/types";

/** 前端测试不碰后端：把调后端的 API 全部换成哑函数。 */
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

/** 立绘只读：跳过 jsdom 里永远不会触发的 Image.onload。 */
vi.mock("../character/portrait", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../character/portrait")>();
  return {
    ...actual,
    loadPortraitFromCards: vi.fn(
      async () =>
        ({
          dataUrl: "data:image/png;base64,photor",
          naturalWidth: 300,
          naturalHeight: 400,
          avatar: { x: 0.35, y: 0.05, size: 0.3 },
        } as unknown as PortraitAsset),
    ),
    loadPortrait: vi.fn(async () => null),
  };
});

import type { PortraitAsset } from "../character/portrait";

const card: CharacterCardData = {
  version: 1,
  character_id: "char_001",
  schema_version: "2",
  core: {
    name: "苏晚",
    species: "human",
    core_identity: "苏晚",
    core_personality: [],
    core_principles: [],
    role_anchors: [],
    gender: "female",
  },
  adaptive_interface: {},
  extensions: {
    profile_image_ref: "char/char_001/portrait.png",
    feature: { avatar: { path: "char/char_001/avatar.png" }, theme: { color: "auto" } },
  },
} as unknown as CharacterCardData;

const startupInfo = {
  cards_dir: "/tmp/cards",
  store: "/tmp/store",
  user_cards: [{ character_id: "char_001", name: "苏晚", species: "human", active: true }],
  characters: [{ character_id: "char_001", name: "苏晚", species: "human", active: true }],
  clubs: [],
  characters_set: [],
};

vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getStartupInfo: vi.fn(async () => startupInfo),
    getCharacterCard: vi.fn(async () => card),
    getPortraitHue: vi.fn(async () => ({ hue: null })),
    readCardImage: vi.fn(async () => "photor"),
    createCharacter: vi.fn(),
    deleteCharacter: vi.fn(),
    editCardField: vi.fn(),
    updateCharacterHealth: vi.fn(),
    updateCharacterPosition: vi.fn(),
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

function mountManager(selectedId: string) {
  render(
    <CharacterManager
      sessionId={null}
      selectedId={selectedId}
      onSelect={() => {}}
      onClose={() => {}}
    />,
  );
}

/** 角色卡 tab 切到卡里：立绘只在角色卡里展示。 */
async function selectCardTab() {
  const tabs = Array.from(document.querySelectorAll("div"))
    .filter((el) => el.textContent === "角色卡")
    .map((el) => el as HTMLElement);
  expect(tabs.length).toBe(1);
  fireEvent.click(tabs[0]);
  await waitFor(
    () => {
      expect(screen.queryByText("角色卡")).not.toBeNull();
    },
    { timeout: 3000 },
  );
}

function assertPortraitArea() {
  const root = document.querySelector(".cm-root");
  expect(root).not.toBeNull();
  // 铺满容器的立绘层：`absolute inset-0` + opacity .75。
  // jsdom 不把 `inset` 简写展开成 0px，所以改按 background-image 定位。
  const candidates = Array.from(root!.querySelectorAll("div")).filter(
    (el) =>
      el.style.opacity === "0.75" &&
      el.style.position === "absolute" &&
      el.style.backgroundImage.includes("base64,photor"),
  );
  expect(candidates.length).toBe(1);
  return candidates[0] as HTMLElement;
}

describe("角色管理的立绘展示", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("选中角色后，立绘铺满右详情区，暗色蒙版压在上面", async () => {
    mountManager("char_001");
    await waitFor(
      () => {
        // 列表左栏 + 用户栏 + 身份段各一块是预期行为，至少 3 处同名。
        expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
      },
      { timeout: 2000 },
    );
    await selectCardTab();

    const layer = assertPortraitArea();
    // 铺满容器，behind the content layer。
    expect(layer.style.position).toBe("absolute");
    expect(layer.style.backgroundImage).toContain("data:image/png;base64,photor");
    expect(layer.style.backgroundSize).toBe("cover");
    expect(layer.style.backgroundPosition).toBe("center top");
    expect(layer.style.opacity).toBe("0.75");
    // 蒙版是 90° 水平渐变：位于立绘层正上方。
    const next = layer.nextElementSibling;
    expect(next).not.toBeNull();
    expect(next!.style.background).toContain("linear-gradient(90deg, oklch");
  });

  it("右上角有立绘上传按钮和缩放控件（50% ~ 200%，步进 10%），内容层压在立绘之上", async () => {
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    // 位于右上角的控件条（Tailwind `absolute top-3 right-3 z-20`）。
    const controls = Array.from(document.querySelectorAll("div")).find(
      (el) =>
        el.className.split(/\s+/).includes("top-3") &&
        el.className.split(/\s+/).includes("right-3") &&
        el.className.split(/\s+/).includes("z-20"),
    ) as HTMLElement | undefined;
    expect(controls).not.toBeUndefined();

    // 上传统一：点“立绘”按钮。
    const upload = Array.from(controls!.querySelectorAll("button")).find(
      (b) => (b as HTMLElement).title === "上传/更换立绘（png/jpg/webp）",
    );
    expect(upload).not.toBeUndefined();

    // 缩放控件：- 100% +。
    const mins = Array.from(controls!.querySelectorAll("button")).filter(
      (b) => (b as HTMLElement).textContent === "−",
    );
    expect(mins.length).toBe(1);
    const pluses = Array.from(controls!.querySelectorAll("button")).filter(
      (b) => (b as HTMLElement).textContent === "+",
    );
    expect(pluses.length).toBe(1);

    const span = controls!.querySelector("span") as HTMLElement;
    expect(span.textContent).toBe("100%");

    fireEvent.click(pluses[0] as HTMLButtonElement);
    expect(span.textContent).toBe("110%");

    fireEvent.click(mins[0] as HTMLButtonElement);
    expect(span.textContent).toBe("100%");

    fireEvent.click(mins[0] as HTMLButtonElement);
    expect(span.textContent).toBe("90%");

    // 撑到允许的下界：0.5 → 50%。
    for (let i = 0; i < 40; i++) fireEvent.click(mins[0] as HTMLButtonElement);
    expect(span.textContent).toBe("50%");

    for (let i = 0; i < 100; i++) fireEvent.click(pluses[0] as HTMLButtonElement);
    expect(span.textContent).toBe("200%");

    // 内容层在立绘上方：padding-top 给控件条留位。
    const content = document.querySelector(".relative.z-10") as HTMLElement | null;
    expect(content).not.toBeNull();
    expect(content!.style.paddingTop).toBe("38px");
  });
});
