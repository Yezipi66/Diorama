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

/** 角色卡 tab 切到卡里：中间是表单，立绘铺在右侧详情区。 */
async function selectCardTab() {
  const tabs = Array.from(document.querySelectorAll('[role="tab"]'))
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


/** 详情区那一层立绘。 */
function detailPortrait(): HTMLElement | null {
  return document.querySelector<HTMLElement>('[data-slot="detail-portrait"]');
}

const hasPortrait = (): boolean =>
  document
    .querySelector('[data-slot="manager-detail"]')
    ?.getAttribute("data-has-portrait") === "true";

/**
 * 从整条 style 里取出遮罩，并把颜色写法归一。
 *
 * jsdom 会把 `rgba(0,0,0,1)` 序列化成 `rgb(0, 0, 0)`、把全透明写成
 * `rgba(0, 0, 0, 0)`，空格也不固定；直接断原文会被序列化差异打红。
 */
function maskStyle(layer: HTMLElement): string {
  const style = layer.getAttribute("style") ?? "";
  return style
    .replace(/rgba\(0, 0, 0, 0\)/g, "rgba(0,0,0,0)")
    .replace(/rgb\(0, 0, 0\)/g, "rgba(0,0,0,1)");
}

describe("角色管理的立绘展示", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("选中角色后立绘铺在右侧详情区，左栏不再有立绘块", async () => {
    mountManager("char_001");
    await waitFor(
      () => {
        expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
      },
      { timeout: 2000 },
    );
    await selectCardTab();

    const layer = detailPortrait();
    expect(layer).not.toBeNull();
    // 整幅显示、贴右下角：人物站在详情区底边。
    expect(layer!.style.backgroundImage).toContain("data:image/png;base64,photor");
    expect(layer!.style.backgroundSize).toBe("auto 100%");
    expect(layer!.style.backgroundPosition).toBe("right top");

    // 左栏只放列表，不放立绘。
    expect(document.querySelector('[data-slot="list-portrait"]')).toBeNull();
  });

  it("立绘只铺字段区，不压 tab 与导出按钮", async () => {
    mountManager("char_001");
    await waitFor(
      () => {
        expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
      },
      { timeout: 2000 },
    );
    await selectCardTab();

    // 立绘的定位容器是它父节点：那块里只能有字段内容。
    const scope = detailPortrait()!.parentElement!;
    const tab = Array.from(document.querySelectorAll("div")).find(
      (el) => el.textContent === "角色卡",
    ) as HTMLElement;
    expect(scope.contains(tab)).toBe(false);
    // 头部那行有「导出角色」，压在画上会看不清字。
    const exportBtn = screen.getByTitle(/导出为 \.char/);
    expect(scope.contains(exportBtn)).toBe(false);
  });

  it("默认就带横向渐隐，整张不透明", async () => {
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    const layer = detailPortrait()!;
    // 从右往左渐隐：立绘贴右下角，左侧露出面板底色给正文。
    expect(maskStyle(layer)).toContain(
      "linear-gradient(to left, rgba(0,0,0,1) 55%, rgba(0,0,0,0) 100%)",
    );
    expect(layer.style.opacity).toBe("1");
  });

  it("外观里调过之后，渐隐起点与不透明度写进那一层", async () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ detailPortrait: true, detailPortraitFade: 20, detailPortraitOpacity: 60 }),
    );
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    const layer = detailPortrait()!;
    expect(maskStyle(layer)).toContain(
      "linear-gradient(to left, rgba(0,0,0,1) 20%, rgba(0,0,0,0) 100%)",
    );
    expect(layer.style.opacity).toBe("0.6");
  });

  it("渐隐起点拉到 100% 时不再写遮罩", async () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ detailPortrait: true, detailPortraitFade: 100 }),
    );
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    expect(detailPortrait()!.getAttribute("style")).not.toContain("linear-gradient");
  });

  it("外观里关掉立绘时整层不渲染，也不给面板加底色", async () => {
    window.localStorage.setItem(
      APPEARANCE_STORAGE_KEY,
      JSON.stringify({ detailPortrait: false }),
    );
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    expect(detailPortrait()).toBeNull();
    expect(hasPortrait()).toBe(false);
  });

  it("没有立绘的角色什么都不铺", async () => {
    const { loadPortraitFromCards } = await import("../character/portrait");
    vi.mocked(loadPortraitFromCards).mockResolvedValueOnce(null);

    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    expect(detailPortrait()).toBeNull();
    // 面板也不该补底色 —— 底下没有图可压。
    expect(hasPortrait()).toBe(false);
  });

  it("立绘层不吃点击，字段照常可点", async () => {
    mountManager("char_001");
    await waitFor(() => {
      expect(screen.getAllByText("苏晚").length).toBeGreaterThanOrEqual(3);
    }, { timeout: 2000 });
    await selectCardTab();

    const layer = detailPortrait()!;
    expect(layer.className).toContain("pointer-events-none");
    expect(layer.getAttribute("aria-hidden")).toBe("true");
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

    // 立绘层没有缩放 transform。
    expect(detailPortrait()!.style.transform).toBe("");
  });
});
