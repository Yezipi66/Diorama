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
import { APPEARANCE_STORAGE_KEY } from "./appearancePrefs";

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
  // 外观偏好读 localStorage：不清掉，上一个用例写的档位会漏进来。
  window.localStorage.clear();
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

/** 角色卡 tab 切到卡里：立绘在左栏，但只有选中角色之后才有。 */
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

/** 左栏那一块立绘。 */
function listPortrait(): HTMLElement | null {
  return document.querySelector<HTMLElement>(
    '[data-slot="manager-list"] [data-slot="list-portrait"]',
  );
}

describe("角色管理的立绘展示", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("立绘固定在角色栏（左栏）顶部，不是详情区的背景", async () => {
    mountManager("char_001");
    await waitFor(
      () => {
        // 列表左栏 + 用户栏 + 身份段各一块是预期行为，至少 3 处同名。
        expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
      },
      { timeout: 2000 },
    );
    await selectCardTab();

    const block = listPortrait();
    expect(block).not.toBeNull();
    // 整幅显示、不裁剪：宽度跟着栏宽，贴底居中（人物站在列表上边沿）。
    expect(block!.style.backgroundImage).toContain("data:image/png;base64,photor");
    expect(block!.style.backgroundSize).toBe("contain");
    expect(block!.style.backgroundPosition).toBe("center bottom");

    // 详情区不再拿立绘当背景 —— 它现在只铺底色。
    const detail = document.querySelector('[data-slot="manager-detail"]') as HTMLElement;
    expect(detail).not.toBeNull();
    const strayPortraits = Array.from(detail!.querySelectorAll<HTMLElement>("div")).filter((el) =>
      el.style.backgroundImage.includes("base64,photor"),
    );
    expect(strayPortraits).toEqual([]);
  });

  it("高度读设置页「外观」的档位（默认标准 208px）", async () => {
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    expect(listPortrait()!.style.height).toBe("208px");
  });

  it("档位改成「完整」时左栏立绘跟着变高", async () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ listPortrait: true, listPortraitHeight: "tall" }),
    );
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    expect(listPortrait()!.style.height).toBe("300px");
  });

  it("外观里开了渐隐与不透明度，左栏那块真的带上遮罩，分隔线一起消失", async () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({
        listPortrait: true,
        listPortraitHeight: "standard",
        listPortraitFade: 30,
        listPortraitOpacity: 60,
      }),
    );
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    const block = listPortrait()!;
    // jsdom 不一定认识 mask-image，所以断在整条 style 上。
    expect(block.getAttribute("style")).toContain("linear-gradient");
    expect(block.style.opacity).toBe("0.6");
    // 开了渐隐还留着那条横线，就是画在淡化的人脚下的一道切口。
    expect(block.style.borderBottom).toBeFalsy();
  });

  it("没有开渐隐时（默认）不写遮罩，分隔线还在", async () => {
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    const block = listPortrait()!;
    expect(block.getAttribute("style")).not.toContain("linear-gradient");
    expect(block.style.opacity).toBe("1");
    expect(block.style.borderBottom).toContain("1px");
  });

  it("外观里关掉立绘时，左栏整块不渲染（不留空框）", async () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ listPortrait: false, listPortraitHeight: "standard" }),
    );
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    expect(listPortrait()).toBeNull();
  });

  it("右上角不再有立绘上传/缩放控件（已移除）", async () => {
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

    // 左栏立绘没有缩放 transform。
    expect(listPortrait()!.style.transform).toBe("");

    // 内容层不再为控件条留白。
    const content = document.querySelector(".relative.z-10") as HTMLElement | null;
    expect(content).not.toBeNull();
    expect(content!.style.paddingTop).toBe("");
  });
});
