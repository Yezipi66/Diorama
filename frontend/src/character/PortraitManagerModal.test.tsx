import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { PortraitManagerModal } from "./PortraitManagerModal";
import { DEFAULT_AVATAR_CROP, type AvatarCrop, type RectCrop } from "./portrait";
import { deletePortraitVersion, listPortraitVersions, rollbackCardVersion, saveCharacterPortrait } from "../api";

/** 齿轮弹窗不碰后端：API 全部换成哑函数。 */
vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getCharacterPortraitRaw: vi.fn(async () => "data:image/png;base64,rawr"),
    getCharacterAvatar: vi.fn(async () => "data:image/png;base64,portr"),
    getCharacterAvatarSquare: vi.fn(async () => "data:image/png;base64,squar"),
    getCardHistory: vi.fn(async () => [
      {
        version: 3,
        parent: 2,
        content_hash: "h3",
        reason: "portrait: 更换立绘",
        source_turn_ids: [],
        recorded_at: 1_700_000_000_000,
        changes: [],
        is_head: true,
      },
      {
        version: 2,
        parent: 1,
        content_hash: "h2",
        reason: "portrait: 保存取景",
        source_turn_ids: [],
        recorded_at: 1_699_999_000_000,
        changes: [],
        is_head: false,
      },
    ]),
    listPortraitVersions: vi.fn(async () => []),
    deletePortraitVersion: vi.fn(async () => {}),
    rollbackCardVersion: vi.fn(async () => "已恢复 char_001_raw.png"),
    saveCharacterPortrait: vi.fn(async () => ({
      summary: { raw_ref: "char_001_raw.png", profile_image_ref: "char_001_portrait.png", avatar_ref: null, version: 4 },
      archived_into: 4,
    })),
  };
});

/** jsdom 不跑 Image.onload / canvas：解码与烤图都给个能落地的假实现。 */
vi.mock("./portrait", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./portrait")>();
  return {
    ...actual,
    importPortraitFile: vi.fn(async () => ({
      asset: {
        dataUrl: "data:image/png;base64,uploaded",
        naturalWidth: 300,
        naturalHeight: 400,
        avatar: { x: 0.2, y: 0.1, size: 0.4 },
      },
      error: null,
    })),
    renderAvatarSquare: vi.fn(async () => "data:image/png;base64,squarebaked"),
    bakePortraitCrop: vi.fn(async (_asset: unknown, crop: RectCrop | undefined) =>
      crop ? "data:image/png;base64,portraitslice" : "data:image/png;base64,uploaded",
    ),
  };
});

const loadedCrop: RectCrop = { x: 0.1, y: 0.2, w: 0.8, h: 0.7 };

function mount(props: Partial<Parameters<typeof PortraitManagerModal>[0]> = {}) {
  const onClose = vi.fn();
  const onChanged = vi.fn();
  const onDirtyChange = vi.fn();
  const saveRef = { current: null as (() => Promise<boolean>) | null };
  render(
    <PortraitManagerModal
      characterId="char_001"
      name="苏晚"
      isDraft={false}
      loadedPortraitCrop={loadedCrop}
      loadedAvatarCrop={DEFAULT_AVATAR_CROP as AvatarCrop}
      onClose={onClose}
      onChanged={onChanged}
      onDirtyChange={onDirtyChange}
      saveRef={saveRef}
      {...props}
    />,
  );
  return { onClose, onChanged, onDirtyChange, saveRef };
}

function fileInput(): HTMLInputElement {
  const input = document.querySelector('input[type="file"]') as HTMLInputElement | null;
  expect(input).not.toBeNull();
  return input!;
}

beforeEach(() => {
  vi.clearAllMocks();
});

describe("立绘管理弹窗的暂存模型", () => {
  it("上传只进内存：没有保存就一个字节都不写", async () => {
    const { onDirtyChange } = mount();
    await waitFor(() => expect(screen.getByText("立绘管理")).not.toBeNull());

    fireEvent.change(fileInput(), {
      target: { files: [new File(["x"], "a.png", { type: "image/png" })] },
    });

    await waitFor(() => expect(onDirtyChange).toHaveBeenLastCalledWith(true));
    expect(saveCharacterPortrait).not.toHaveBeenCalled();
    expect(screen.getByText("有未保存的暂存")).not.toBeNull();
    // 预览换成内存里那张，磁盘上的立绘没有被当作当前值。
    const img = screen.getByAltText("") as HTMLImageElement;
    expect(img.src).toContain("data:image/png;base64,uploaded".slice(0, 30));
  });

  it("保存才是一次改角色：三个槽 + 取景框 + reason 一起交给后端", async () => {
    mount();
    await waitFor(() => expect(screen.getByText("立绘管理")).not.toBeNull());

    fireEvent.change(fileInput(), {
      target: { files: [new File(["x"], "a.png", { type: "image/png" })] },
    });
    await waitFor(() => expect(screen.getByText("有未保存的暂存")).not.toBeNull());

    fireEvent.click(screen.getByText("保存"));

    await waitFor(() => expect(saveCharacterPortrait).toHaveBeenCalledTimes(1));
    const args = vi.mocked(saveCharacterPortrait).mock.calls[0];
    expect(args[0]).toBe("char_001");
    expect(args[1]).toBe("data:image/png;base64,uploaded");
    // 没裁剪 → 立绘就是原图那张；头像是按默认取景烘出来的方形。
    expect(args[2]).toBe("data:image/png;base64,uploaded");
    expect(args[3]).toBe("data:image/png;base64,squarebaked");
    // 新原图不带旧世代的裁剪框（0.8×0.7 属于上一张图）。
    expect(args[4]).toBeNull();
    expect(args[5]).toEqual({ x: 0.2, y: 0.1, size: 0.4 });
    expect(args[6]).toBe("portrait: 更换立绘");

    await waitFor(() => expect(screen.getByText("已保存为 v4，上一世代归档为 v4")).not.toBeNull());
    expect(screen.queryByText("有未保存的暂存")).toBeNull();
  });

  it("只改取景不传新图：原图槽不动，reason 是「保存取景」", async () => {
    mount();
    await waitFor(() => expect(screen.getByText("立绘管理")).not.toBeNull());

    // 头像框：开裁剪器 → 确定，烤出来的方形只进内存。
    fireEvent.click(screen.getByText("截取头像"));
    await waitFor(() => expect(screen.getByText("截取头像（1:1）")).not.toBeNull());
    fireEvent.click(screen.getByText("确定"));

    await waitFor(() => expect(screen.getByText("有未保存的暂存")).not.toBeNull());
    expect(saveCharacterPortrait).not.toHaveBeenCalled();

    fireEvent.click(screen.getByText("保存"));
    await waitFor(() => expect(saveCharacterPortrait).toHaveBeenCalledTimes(1));
    const args = vi.mocked(saveCharacterPortrait).mock.calls[0];
    expect(args[1]).toBeNull(); // 原图不动
    expect(args[2]).toBeNull(); // 立绘不动
    expect(args[3]).toBe("data:image/png;base64,squarebaked");
    expect(args[4]).toEqual(loadedCrop); // 沿用卡上现存的立绘框
    expect(args[6]).toBe("portrait: 保存取景");
  });

  it("关闭时还在暂存态：先问一次，放弃就什么都不写", async () => {
    const { onClose } = mount();
    await waitFor(() => expect(screen.getByText("立绘管理")).not.toBeNull());

    fireEvent.change(fileInput(), {
      target: { files: [new File(["x"], "a.png", { type: "image/png" })] },
    });
    await waitFor(() => expect(screen.getByText("有未保存的暂存")).not.toBeNull());

    fireEvent.click(screen.getByLabelText("关闭"));
    await waitFor(() => expect(screen.getByText("内存里有未保存的立绘暂存")).not.toBeNull());
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.click(screen.getByText("放弃并关闭"));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    expect(saveCharacterPortrait).not.toHaveBeenCalled();
  });

  it("版本审计用的是角色卡那套版本号：回滚带上 portrait 前缀的 reason", async () => {
    mount();
    await waitFor(() => expect(screen.getByText("版本审计")).not.toBeNull());

    // head（v3）不给回滚按钮，只有更早的版本可以回。
    expect(screen.getByText("portrait: 更换立绘（当前）")).not.toBeNull();
    fireEvent.click(screen.getByText("回滚"));
    await waitFor(() => expect(screen.getByText("回滚到 v2")).not.toBeNull());
    fireEvent.click(screen.getByText("回滚这一版"));

    await waitFor(() => expect(rollbackCardVersion).toHaveBeenCalledTimes(1));
    expect(vi.mocked(rollbackCardVersion).mock.calls[0]).toEqual([
      "char_001",
      2,
      "portrait: 回滚到 v2",
    ]);
    expect(listPortraitVersions).toHaveBeenCalled();
    expect(deletePortraitVersion).not.toHaveBeenCalled();
  });
});
