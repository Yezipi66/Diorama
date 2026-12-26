import { beforeEach, describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import { SceneManager } from "./SceneManager";
import {
  createSceneNode,
  deleteSceneNode,
  getSceneTree,
  listSessions,
  moveCharacterTo,
  renamePlace,
  sendMessage,
  setPlaceOpenToParent,
  type SessionSummaryDto,
} from "../api";
import type { SceneTreeDto } from "../types/SceneTreeDto";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    createSceneNode: vi.fn(),
    deleteSceneNode: vi.fn(),
    getSceneTree: vi.fn(),
    listSessions: vi.fn(),
    renamePlace: vi.fn(),
    moveCharacterTo: vi.fn(),
    sendMessage: vi.fn(),
    setPlaceOpenToParent: vi.fn(),
  };
});

const SESSIONS: SessionSummaryDto[] = [
  {
    session_id: "world_a",
    title: "世界1",
    turn_count: 12,
    last_user_message_at: 1_700_000_000_000,
    last_reply_at: 1_700_000_000_000,
  },
  {
    session_id: "world_b",
    title: "世界2",
    turn_count: 3,
    last_user_message_at: 1_700_000_100_000,
    last_reply_at: 1_700_000_100_000,
  },
];

const TREE: SceneTreeDto = {
  current_path: ["城"],
  nodes: [
    {
      node_id: "城",
      level: 1,
      name: "城",
      parent_id: null,
      character_ids: ["char_00000001"],
      pending_long_term: [],
    },
    {
      node_id: "城/钟楼",
      level: 2,
      name: "钟楼",
      parent_id: "城",
      character_ids: ["char_00000001"],
      pending_long_term: [],
    },
    {
      node_id: "城/钟楼/夜",
      level: 3,
      name: "夜",
      parent_id: "城/钟楼",
      character_ids: ["char_00000001"],
      pending_long_term: [],
    },
    {
      node_id: "城/钟楼/夜/顶层",
      level: 4,
      name: "顶层",
      parent_id: "城/钟楼/夜",
      character_ids: ["char_00000001"],
      pending_long_term: [],
    },
  ],
};

const RENAMED: SceneTreeDto = {
  ...TREE,
  nodes: TREE.nodes.map((node) =>
    node.node_id === "城/钟楼" ? { ...node, node_id: "城/钟楼广场", name: "钟楼广场" } : node,
  ),
};

beforeEach(() => {
  vi.mocked(listSessions).mockResolvedValue(SESSIONS);
  vi.mocked(getSceneTree).mockResolvedValue(TREE);
  vi.mocked(renamePlace).mockReset();
});

describe("场景管理页", () => {
  it("处有「与上层互通」开关，勾选即保存到选中的世界；别的层没有", async () => {
    vi.mocked(setPlaceOpenToParent).mockResolvedValue("已与上层互通");
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);
    const scene = await waitFor(() => {
      const found = container.querySelector('[data-id="城/钟楼/夜"]');
      expect(found).not.toBeNull();
      return found as HTMLElement;
    });
    fireEvent.click(scene);
    expect(screen.queryByTestId("scene-open-to-parent")).toBeNull();

    fireEvent.click(container.querySelector('[data-id="城/钟楼/夜/顶层"]') as HTMLElement);
    const box = screen.getByTestId("scene-open-to-parent") as HTMLInputElement;
    expect(box.checked).toBe(false);
    fireEvent.click(box);
    await waitFor(() => {
      expect(setPlaceOpenToParent).toHaveBeenCalledWith("城/钟楼/夜/顶层", true, "world_a");
    });
  });

  it("选中节点后改名，保存时提交层级、整条路径、新名字与所在世界", async () => {
    vi.mocked(renamePlace).mockResolvedValue("场景节点已改名：钟楼 → 钟楼广场（同步改写 6 行）");
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);

    const row = await waitFor(() => {
      const found = container.querySelector('[data-id="城/钟楼"]');
      expect(found).not.toBeNull();
      return found as HTMLElement;
    });
    fireEvent.click(row);

    const input = screen.getByTestId("scene-name-input") as HTMLInputElement;
    expect(input.value).toBe("钟楼");
    // 没改动时保存不可用。
    expect(screen.getByTestId("scene-save")).toBeDisabled();

    fireEvent.change(input, { target: { value: "钟楼广场" } });
    expect(screen.getByTestId("scene-save")).toBeEnabled();
    // 保存前换回新树，保存后的重读拿到改名结果。
    vi.mocked(getSceneTree).mockResolvedValue(RENAMED);
    fireEvent.click(screen.getByTestId("scene-save"));

    await waitFor(() => {
      // 改名落在**选中的世界**上（默认第一个），不是碰巧在跑的那个。
      expect(renamePlace).toHaveBeenCalledWith(2, "城/钟楼", "钟楼广场", "world_a");
    });
    // 重读之后选中节点跟到新名字，输入框里就是它。
    await waitFor(() => {
      expect((screen.getByTestId("scene-name-input") as HTMLInputElement).value).toBe("钟楼广场");
    });
  });

  it("左列点另一行，右栏换那个世界的树（取数带上会话 id）", async () => {
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城/钟楼"]')).not.toBeNull();
    });
    expect(vi.mocked(getSceneTree)).toHaveBeenCalledWith("world_a");

    // 点「世界2」那一行。
    fireEvent.click(screen.getAllByTestId("session-list-row")[1]);
    await waitFor(() => {
      expect(vi.mocked(getSceneTree)).toHaveBeenCalledWith("world_b");
    });
  });

  it("页标题用统一的页标题样式（字号与颜色压过正文）", () => {
    const { container } = render(<SceneManager onClose={() => {}} />);
    const title = container.querySelector(".cm-page-title");
    expect(title).not.toBeNull();
    expect(title!.textContent).toBe("场景");
  });

  it("一个世界都没有时落在空态里，不当成错误", async () => {
    vi.mocked(listSessions).mockResolvedValue([]);
    render(<SceneManager onClose={() => {}} />);
    const hits = await screen.findAllByText("还没有任何世界。");
    expect(hits.length).toBeGreaterThan(0);
    expect(screen.queryByRole("alert")).toBeNull();
    // 没有选中的世界，不发取数请求。
    expect(vi.mocked(getSceneTree)).not.toHaveBeenCalled();
  });

  it("读失败时重试按钮在空态里，不占一条横幅", async () => {
    vi.mocked(getSceneTree).mockRejectedValue("读取失败：数据库被锁");
    render(<SceneManager onClose={() => {}} />);
    await screen.findByRole("alert");
    // 重试是空态的一部分，与错误说明在一起。
    expect(screen.getByRole("button", { name: "重新读取" })).toBeInTheDocument();
  });

  it("改名未保存就切世界：先问；取消则留在原世界", async () => {
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城/钟楼"]')).not.toBeNull();
    });
    fireEvent.click(container.querySelector('[data-id="城/钟楼"]')!);
    fireEvent.change(screen.getByTestId("scene-name-input"), {
      target: { value: "钟楼广场" },
    });

    // 切另一行世界 → 先弹确认，不直接换。
    fireEvent.click(screen.getAllByTestId("session-list-row")[1]);
    expect(screen.getByTestId("scene-unsaved-dialog")).toBeInTheDocument();
    expect(vi.mocked(getSceneTree)).not.toHaveBeenCalledWith("world_b");

    // 取消：留在原世界，草稿还在。
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    expect(screen.queryByTestId("scene-unsaved-dialog")).toBeNull();
    expect(vi.mocked(getSceneTree)).not.toHaveBeenCalledWith("world_b");
    expect((screen.getByTestId("scene-name-input") as HTMLInputElement).value).toBe("钟楼广场");
  });

  it("返回时同样先问；不保存继续 = 丢弃草稿直接退出", async () => {
    const onClose = vi.fn();
    const { container } = render(<SceneManager names={{}} onClose={onClose} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城/钟楼"]')).not.toBeNull();
    });
    fireEvent.click(container.querySelector('[data-id="城/钟楼"]')!);
    fireEvent.change(screen.getByTestId("scene-name-input"), {
      target: { value: "钟楼广场" },
    });

    fireEvent.click(screen.getByRole("button", { name: /返回/ }));
    expect(screen.getByTestId("scene-unsaved-dialog")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "不保存继续" }));

    expect(onClose).toHaveBeenCalledTimes(1);
    expect(vi.mocked(renamePlace)).not.toHaveBeenCalled();
  });

  it("保存并继续：先落盘再执行被拦下的动作", async () => {
    vi.mocked(renamePlace).mockResolvedValue("ok");
    const onClose = vi.fn();
    const { container } = render(<SceneManager names={{}} onClose={onClose} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城/钟楼"]')).not.toBeNull();
    });
    fireEvent.click(container.querySelector('[data-id="城/钟楼"]')!);
    fireEvent.change(screen.getByTestId("scene-name-input"), {
      target: { value: "钟楼广场" },
    });

    fireEvent.click(screen.getByRole("button", { name: /返回/ }));
    fireEvent.click(screen.getByTestId("scene-save-continue"));

    await waitFor(() => {
      expect(vi.mocked(renamePlace)).toHaveBeenCalledWith(2, "城/钟楼", "钟楼广场", "world_a");
    });
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  });

  it("支线加号：新建先挂内存（虚线幽灵行），保存才落盘；第 4 层没有加号", async () => {
    vi.mocked(createSceneNode).mockResolvedValue("已新建节点：城/钟楼/广场");
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城/钟楼"]')).not.toBeNull();
    });

    // 第 4 层（处）之下不再长枝。
    expect(
      container.querySelector('[data-testid="scene-add-child"][data-id="城/钟楼/夜/顶层"]'),
    ).toBeNull();

    fireEvent.click(
      container.querySelector('[data-testid="scene-add-child"][data-id="城/钟楼"]')!,
    );
    const input = screen.getByTestId("scene-add-input") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "广场" } });
    fireEvent.click(screen.getByTestId("scene-add-confirm"));

    // 只挂内存：幽灵行出现，后端还没被调用。
    expect(screen.getByTestId("scene-pending-add").textContent).toContain("广场");
    expect(vi.mocked(createSceneNode)).not.toHaveBeenCalled();

    // 保存才落盘。
    expect(screen.getByTestId("scene-save")).toBeEnabled();
    fireEvent.click(screen.getByTestId("scene-save"));
    await waitFor(() => {
      expect(vi.mocked(createSceneNode)).toHaveBeenCalledWith("城/钟楼", "广场", "world_a");
    });
  });

  it("表单里敲了名字但没点创建：也算未保存，保存时一并落盘", async () => {
    vi.mocked(createSceneNode).mockResolvedValue("已新建节点：城/钟楼/广场");
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城/钟楼"]')).not.toBeNull();
    });

    fireEvent.click(
      container.querySelector('[data-testid="scene-add-child"][data-id="城/钟楼"]')!,
    );
    fireEvent.change(screen.getByTestId("scene-add-input"), { target: { value: "广场" } });
    // 没点创建：页头已经是「未保存」。
    expect(screen.getByTestId("scene-save")).toBeEnabled();

    fireEvent.click(screen.getByTestId("scene-save"));
    await waitFor(() => {
      expect(vi.mocked(createSceneNode)).toHaveBeenCalledWith("城/钟楼", "广场", "world_a");
    });
  });

  it("表单里敲了名字、直接返回：同样先问（不再是静默丢弃）", async () => {
    const onClose = vi.fn();
    const { container } = render(<SceneManager names={{}} onClose={onClose} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城/钟楼"]')).not.toBeNull();
    });

    fireEvent.click(
      container.querySelector('[data-testid="scene-add-child"][data-id="城/钟楼"]')!,
    );
    fireEvent.change(screen.getByTestId("scene-add-input"), { target: { value: "广场" } });

    fireEvent.click(screen.getByRole("button", { name: /返回/ }));
    expect(screen.getByTestId("scene-unsaved-dialog")).toBeInTheDocument();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("删除确认框用角色库同一套按钮（cm-btn 三态）", async () => {
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城/钟楼"]')).not.toBeNull();
    });
    fireEvent.click(
      container.querySelector('[data-testid="scene-node-delete"][data-id="城/钟楼"]')!,
    );
    const confirm = screen.getByTestId("scene-delete-confirm");
    expect(confirm.className).toContain("cm-btn-danger-solid");
    expect(screen.getByRole("button", { name: "取消" }).className).toContain("cm-btn");
  });

  it("放弃修改：内存里的待新建与标记删除一并丢掉，后端不被调用", async () => {
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城/钟楼"]')).not.toBeNull();
    });

    fireEvent.click(
      container.querySelector('[data-testid="scene-add-child"][data-id="城/钟楼"]')!,
    );
    fireEvent.change(screen.getByTestId("scene-add-input"), { target: { value: "广场" } });
    fireEvent.click(screen.getByTestId("scene-add-confirm"));
    expect(screen.getByTestId("scene-pending-add")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "放弃修改" }));
    await waitFor(() => {
      expect(screen.queryByTestId("scene-pending-add")).toBeNull();
    });
    expect(vi.mocked(createSceneNode)).not.toHaveBeenCalled();
    expect(vi.mocked(deleteSceneNode)).not.toHaveBeenCalled();
  });

  it("删除：二次确认后只做标记，保存才落盘", async () => {
    vi.mocked(deleteSceneNode).mockResolvedValue("已删除节点：城/钟楼");
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城/钟楼"]')).not.toBeNull();
    });

    fireEvent.click(
      container.querySelector('[data-testid="scene-node-delete"][data-id="城/钟楼"]')!,
    );
    expect(screen.getByTestId("scene-delete-dialog")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("scene-delete-confirm"));
    // 标记：行变删除线，后端还没被调用。
    expect(
      container
        .querySelector('[data-testid="scene-tree-node"][data-id="城/钟楼"]')!
        .getAttribute("data-pending-delete"),
    ).toBe("true");
    expect(vi.mocked(deleteSceneNode)).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId("scene-save"));
    await waitFor(() => {
      expect(vi.mocked(deleteSceneNode)).toHaveBeenCalledWith("城/钟楼", "world_a");
    });
  });

  it("空树给出空态，不显示保存", async () => {
    vi.mocked(getSceneTree).mockResolvedValue({ nodes: [], current_path: [] });
    render(<SceneManager onClose={() => {}} />);
    const empty = await screen.findAllByText(/该世界还没有场景节点/);
    expect(empty.length).toBeGreaterThan(0);
    expect(screen.getByTestId("scene-save")).toBeDisabled();
  });

  it("空树里可以新建一个界，保存后按顶层路径落盘", async () => {
    vi.mocked(getSceneTree).mockResolvedValue({ nodes: [], current_path: [] });
    render(<SceneManager onClose={() => {}} />);
    await screen.findAllByText(/该世界还没有场景节点/);

    fireEvent.click(screen.getByTestId("scene-add-first-realm"));
    fireEvent.change(screen.getByTestId("scene-add-realm-input"), {
      target: { value: "仙界" },
    });
    fireEvent.click(screen.getByRole("button", { name: "创建" }));

    // 只挂内存（虚线幽灵行），保存前不落盘。
    expect(vi.mocked(createSceneNode)).not.toHaveBeenCalled();
    expect(screen.getByText("仙界")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("scene-save"));
    await waitFor(() =>
      expect(vi.mocked(createSceneNode)).toHaveBeenCalledWith("", "仙界", "world_a"),
    );
  });

  it("多个界各是一个顶层节点", async () => {
    vi.mocked(getSceneTree).mockResolvedValue({
      current_path: [],
      nodes: [
        {
          node_id: "仙界",
          level: 1,
          name: "仙界",
          parent_id: null,
          character_ids: [],
          pending_long_term: [],
        },
        {
          node_id: "人界",
          level: 1,
          name: "人界",
          parent_id: null,
          character_ids: [],
          pending_long_term: [],
        },
      ],
    });
    render(<SceneManager onClose={() => {}} />);
    // 两个界就是两个顶层节点，`findBy` 会因为命中多个而报错。
    await screen.findAllByTestId("scene-tree-node");

    expect(
      document.querySelectorAll('[data-testid="scene-tree-node"][data-id="仙界"]').length,
    ).toBe(1);
    expect(
      document.querySelectorAll('[data-testid="scene-tree-node"][data-id="人界"]').length,
    ).toBe(1);
  });

  it("待新建节点下面还能接着建，不必先保存；保存时先父后子", async () => {
    vi.mocked(createSceneNode).mockReset().mockResolvedValue("ok");
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);
    await waitFor(() => {
      expect(container.querySelector('[data-id="城"]')).not.toBeNull();
    });
    fireEvent.click(container.querySelector('[data-testid="scene-add-child"][data-id="城"]')!);
    fireEvent.change(screen.getByTestId("scene-add-input"), { target: { value: "港口" } });
    fireEvent.click(screen.getByTestId("scene-add-confirm"));
    //  幽灵节点自己也有加号：路径就是它保存后的路径。
    fireEvent.click(container.querySelector('[data-testid="scene-add-child"][data-id="城/港口"]')!);
    fireEvent.change(screen.getByTestId("scene-add-input"), { target: { value: "码头" } });
    fireEvent.click(screen.getByTestId("scene-add-confirm"));
    expect(screen.getAllByTestId("scene-pending-add")).toHaveLength(2);
    expect(createSceneNode).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId("scene-save"));
    await waitFor(() => expect(createSceneNode).toHaveBeenCalledTimes(2));
    expect(vi.mocked(createSceneNode).mock.calls).toEqual([
      ["城", "港口", "world_a"],
      ["城/港口", "码头", "world_a"],
    ]);
  });

  it("改了名再选别的节点不拦，几处改名一次保存、由深到浅落盘", async () => {
    vi.mocked(renamePlace).mockResolvedValue("ok");
    const { container } = render(<SceneManager names={{}} onClose={() => {}} />);
    const pick = async (id: string) => {
      const row = await waitFor(() => {
        const found = container.querySelector(`[data-testid="scene-tree-node"][data-id="${id}"]`);
        expect(found).not.toBeNull();
        return found as HTMLElement;
      });
      fireEvent.click(row);
    };
    await pick("城/钟楼");
    fireEvent.change(screen.getByTestId("scene-name-input"), { target: { value: "钟塔" } });
    await pick("城/钟楼/夜");
    //  没有弹「未保存」确认框，草稿记在一边。
    expect(screen.queryByText("检测到有未保存的改动")).toBeNull();
    fireEvent.change(screen.getByTestId("scene-name-input"), { target: { value: "黄昏" } });

    fireEvent.click(screen.getByTestId("scene-save"));
    await waitFor(() => expect(renamePlace).toHaveBeenCalledTimes(2));
    expect(vi.mocked(renamePlace).mock.calls).toEqual([
      [3, "城/钟楼/夜", "黄昏", "world_a"],
      [2, "城/钟楼", "钟塔", "world_a"],
    ]);
  });

  it("移动角色：正在跑的世界走 /move，别的世界直接写库", async () => {
    vi.mocked(sendMessage).mockReset().mockResolvedValue("");
    vi.mocked(moveCharacterTo).mockReset().mockResolvedValue();
    const { container } = render(
      <SceneManager names={{ char_00000001: "米迦勒" }} sessionId="world_a" onClose={() => {}} />,
    );
    const row = await waitFor(() => {
      const found = container.querySelector('[data-testid="scene-tree-node"][data-id="城/钟楼/夜/顶层"]');
      expect(found).not.toBeNull();
      return found as HTMLElement;
    });
    fireEvent.click(row);
    expect(screen.getByTestId("scene-move-confirm")).toBeDisabled();
    fireEvent.click(screen.getByText("米迦勒"));
    fireEvent.change(screen.getByTestId("scene-move-target"), { target: { value: "城/钟楼/夜" } });
    fireEvent.click(screen.getByTestId("scene-move-confirm"));
    await waitFor(() => {
      expect(sendMessage).toHaveBeenCalledWith("/move char_00000001 城:钟楼:夜");
    });
    expect(moveCharacterTo).not.toHaveBeenCalled();
  });
});
