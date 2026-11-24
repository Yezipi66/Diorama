import { describe, it, expect, beforeEach, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { SessionInstanceDialog } from "./SessionInstanceDialog";
import { INSTANCE_DETACHED_HINT, INSTANCE_IN_SYNC_HINT } from "./instanceLabels";
import type { CharacterCardData } from "./types";
import {
  editSessionCardInstanceField,
  getSessionCardInstance,
  rebaseSessionCardInstance,
  type SessionCardInstanceDto,
} from "../api";

/** 实例弹窗不碰后端：API 全部换成哑函数。 */
vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    getSessionCardInstance: vi.fn(async () => dto()),
    getCardHistory: vi.fn(async () => [
      {
        version: 2,
        parent: 1,
        content_hash: "h2",
        reason: "用户在前端手动编辑。",
        source_turn_ids: [],
        recorded_at: 1_700_000_000_000,
        changes: [],
        is_head: false,
      },
      {
        version: 3,
        parent: 2,
        content_hash: "h3",
        reason: "portrait: 更换立绘",
        source_turn_ids: [],
        recorded_at: 1_700_000_001_000,
        changes: [],
        is_head: true,
      },
    ]),
    editSessionCardInstanceField: vi.fn(async () => dto()),
    rebaseSessionCardInstance: vi.fn(async () => dto()),
  };
});

function card(overrides: Partial<CharacterCardData> = {}): CharacterCardData {
  return {
    schema_version: "v2",
    character_id: "char_001",
    core: {
      name: "苏晚",
      species: "human",
      core_identity: "渡口摆渡人",
      core_personality: ["沉静", "护短"],
      core_principles: ["不欺暗室"],
      role_anchors: ["摆渡人"],
      long_term_goals: ["守住渡口"],
      gender: "female",
    },
    adaptive_interface: {},
    extensions: {},
    ...overrides,
  };
}

function dto(overrides: Partial<SessionCardInstanceDto> = {}): SessionCardInstanceDto {
  return {
    character_id: "char_001",
    base_version: 3,
    tag: "v3",
    card: card(),
    warnings: [],
    ...overrides,
  };
}

function mount() {
  const onClose = vi.fn();
  render(<SessionInstanceDialog characterId="char_001" onClose={onClose} />);
  return { onClose };
}

beforeEach(() => {
  // 每个测试从同一套默认返回起步：mockResolvedValue / mockRejectedValue 是
  // **持久**的，不清掉会让上一个测试的返回漏到下一个。
  vi.clearAllMocks();
  vi.mocked(getSessionCardInstance).mockResolvedValue(dto());
  vi.mocked(editSessionCardInstanceField).mockResolvedValue(dto());
  vi.mocked(rebaseSessionCardInstance).mockResolvedValue(dto());
});

describe("本世界的角色卡弹窗", () => {
  it("读到的实例：tag 与字段值都来自这一局，不是链头", async () => {
    mount();
    await waitFor(() =>
      expect(screen.getByTestId("session-instance-tag").textContent).toBe("与 v3 一致"),
    );
    expect(screen.getByText(INSTANCE_IN_SYNC_HINT)).not.toBeNull();
    expect(screen.getByDisplayValue("苏晚")).not.toBeNull();
    expect(screen.getByDisplayValue("渡口摆渡人")).not.toBeNull();
    expect(screen.getByDisplayValue("沉静; 护短")).not.toBeNull();
  });

  it("detached 把 base 版本一起说出来 —— 否则用户不知道它基于哪一代", async () => {
    vi.mocked(getSessionCardInstance).mockResolvedValue(dto({ tag: "detached" }));
    mount();
    await waitFor(() =>
      expect(screen.getByTestId("session-instance-tag").textContent).toBe("已偏离 · 基于 v3"),
    );
    expect(screen.getByText(INSTANCE_DETACHED_HINT)).not.toBeNull();
  });

  it("没有实例时如实说明，不显示一张空卡", async () => {
    vi.mocked(getSessionCardInstance).mockRejectedValue(
      new Error("该角色在本会话还没有卡实例（先发起对话）"),
    );
    mount();
    await waitFor(() =>
      expect(screen.getByText("该角色在本会话还没有卡实例（先发起对话）")).not.toBeNull(),
    );
    expect(screen.queryByTestId("session-instance-tag")).toBeNull();
  });

  it("保存一个字段：只改这一局，并把返回的警告显示出来", async () => {
    vi.mocked(editSessionCardInstanceField).mockResolvedValue(
      dto({
        tag: "detached",
        card: card({
          core: { ...card().core, core_identity: "渡口最后的摆渡人" },
        }),
        warnings: [{ field: "core.core_identity", message: "旧记忆里的身份对不上了" }],
      }),
    );
    mount();
    await waitFor(() =>
      expect(screen.getByTestId("session-instance-tag").textContent).toBe("与 v3 一致"),
    );

    fireEvent.change(screen.getByDisplayValue("渡口摆渡人"), {
      target: { value: "渡口最后的摆渡人" },
    });
    fireEvent.click(screen.getByLabelText("保存核心身份"));

    await waitFor(() =>
      expect(editSessionCardInstanceField).toHaveBeenCalledWith(
        "char_001",
        "core.core_identity",
        "渡口最后的摆渡人",
      ),
    );
    // 返回的实例把 tag 与卡体都刷新了，警告挂在字段上显示。
    await waitFor(() =>
      expect(screen.getByTestId("session-instance-tag").textContent).toBe("已偏离 · 基于 v3"),
    );
    expect(screen.getByText("核心身份：旧记忆里的身份对不上了")).not.toBeNull();
    expect(screen.getByDisplayValue("渡口最后的摆渡人")).not.toBeNull();
  });

  it("没改动的字段不给保存 —— 后端会拒绝 no-op，按钮不该存在来被点错", async () => {
    mount();
    await waitFor(() =>
      expect(screen.getByTestId("session-instance-tag").textContent).toBe("与 v3 一致"),
    );
    expect((screen.getByLabelText("保存核心身份") as HTMLButtonElement).disabled).toBe(true);
  });

  it("变基：选版本 → rebase → 用返回的实例刷新 tag", async () => {
    vi.mocked(rebaseSessionCardInstance).mockResolvedValue(
      dto({
        tag: "v2",
        base_version: 2,
        card: card({ core: { ...card().core, name: "苏晚（旧）" } }),
      }),
    );
    mount();
    await waitFor(() =>
      expect(screen.getByTestId("session-instance-tag").textContent).toBe("与 v3 一致"),
    );

    fireEvent.change(screen.getByRole("combobox"), { target: { value: "2" } });
    fireEvent.click(screen.getByText("对齐到此版本"));

    await waitFor(() => expect(rebaseSessionCardInstance).toHaveBeenCalledWith("char_001", 2));
    await waitFor(() =>
      expect(screen.getByTestId("session-instance-tag").textContent).toBe("与 v2 一致"),
    );
    expect(screen.getByDisplayValue("苏晚（旧）")).not.toBeNull();
  });

  it("变基失败时把后端的拒绝原因显示出来", async () => {
    vi.mocked(rebaseSessionCardInstance).mockRejectedValue(
      new Error("变基被拒绝: 角色 char_001 没有版本 v9（现有版本：v1, v2, v3）"),
    );
    mount();
    await waitFor(() =>
      expect(screen.getByTestId("session-instance-tag").textContent).toBe("与 v3 一致"),
    );

    fireEvent.change(screen.getByRole("combobox"), { target: { value: "3" } });
    fireEvent.click(screen.getByText("对齐到此版本"));

    await waitFor(() =>
      expect(screen.getByText(/变基被拒绝: 角色 char_001 没有版本 v9/)).not.toBeNull(),
    );
    // 失败的变基不动这一局。
    expect(screen.getByTestId("session-instance-tag").textContent).toBe("与 v3 一致");
  });
});
