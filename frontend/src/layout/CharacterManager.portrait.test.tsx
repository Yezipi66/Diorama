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
    getCharacterAvatar: vi.fn(async () => null),
    getCharacterAvatarSquare: vi.fn(async () => ""),
    saveCharacterPortrait: vi.fn(async () => ({ raw_ref: null, profile_image_ref: null, avatar_ref: null })),
    listPortraitVersions: vi.fn(async () => []),
    deletePortraitVersion: vi.fn(async () => {}),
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
  // 铺满容器的立绘层：`absolute inset-0` + 压在图片自身上的遮罩（opacity < 1）。
  // 具体压到几成是观感旋钮，断言只钉「遮罩在图片本身、且确实压暗了」这条不变量。
  // jsdom 不把 `inset` 简写展开成 0px，所以改按 background-image 定位。
  const candidates = Array.from(root!.querySelectorAll("div")).filter(
    (el) =>
      el.style.position === "absolute" &&
      el.style.backgroundImage.includes("base64,photor") &&
      Number(el.style.opacity) < 1,
  );
  expect(candidates.length).toBe(1);
  return candidates[0] as HTMLElement;
}

describe("角色管理的立绘展示", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("选中角色后，立绘铺满右详情区，上面压一层同框的 canvas 渐变", async () => {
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
    // 立绘居右、竖向不压缩：无裁剪用 contain 完全展示、贴右边缘。
    expect(layer.style.backgroundSize).toBe("contain");
    expect(layer.style.backgroundPosition).toBe("right center");
    // 遮罩压在图片本身，不再单占一层。
    expect(Number(layer.style.opacity)).toBeLessThan(1);
    // 上面一层 bg：canvas 平色渐变，最左完全不透明 → 最右透明度 100%（人物透出）。
    // 它的长宽由现场测量决定，量不到时退回整栏 —— jsdom 不跑布局，这里只验声明。
    const veil = layer.nextElementSibling as HTMLElement | null;
    expect(veil).not.toBeNull();
    expect(veil!.style.position).toBe("absolute");
    expect(veil!.style.background).toContain("linear-gradient(90deg");
  });

  it("右上角不再有立绘上传/缩放控件（已移除），立绘层无缩放、内容层不留白", async () => {
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    // 旧右上角控件条（Tailwind `absolute top-3 right-3 z-20`）已移除。
    const controls = Array.from(document.querySelectorAll("div")).find(
      (el) =>
        el.className.split(/\s+/).includes("top-3") &&
        el.className.split(/\s+/).includes("right-3") &&
        el.className.split(/\s+/).includes("z-20"),
    );
    expect(controls).toBeUndefined();

    // 立绘层不再有缩放 transform。
    const layer = assertPortraitArea();
    expect(layer.style.transform).toBe("");

    // 内容层不再为控件条留白。
    const content = document.querySelector(".relative.z-10") as HTMLElement | null;
    expect(content).not.toBeNull();
    expect(content!.style.paddingTop).toBe("");
  });
});
