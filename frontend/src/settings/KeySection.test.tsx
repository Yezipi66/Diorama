import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { KeySection, KEY_ROLES } from "./KeySection";
import { droppedSlots, slotsIn, unknownSlots } from "./slotsIn";
import type { AppSettingsDto } from "../api";

/**
 * 设置页第一节：密钥「留空 ≠ 清空」。
 *
 * 这条规格要消除的是一个**歧义**：一个空输入框到底表示「这次不改」还是
 * 「删掉它」。后端的规则是裁决过的（`resolve_submitted_key`：空串 = 保持原值，
 * 掩码 = 保持原值），所以界面上必须把「保持」与「清除」分成**两个动作**：
 *
 * - 留空 + 保存 → 保持原值（不写、不删）
 * - 点「清除」 → 明确的删除动作，要先确认
 *
 * **如果「清除」还是靠空输入框表达，这节就白做了** —— 用户无从知道自己
 * 刚才那一手是「没改」还是「删了」。
 */

function settings(overrides: Partial<AppSettingsDto> = {}): AppSettingsDto {
  return {
    chat_api_key: "••••••••",
    write_api_key: "••••••••",
    director_api_key: "",
    state_api_key: "",
    card_api_key: "",
    chat_key_set: true,
    write_key_set: true,
    director_key_set: false,
    state_key_set: false,
    card_key_set: false,
    chat_endpoint: "https://example.invalid/v1",
    chat_model: "m",
    write_endpoint: "https://example.invalid/v1",
    write_model: "m",
    director_endpoint: "https://example.invalid/v1",
    director_model: "m",
    state_endpoint: "https://example.invalid/v1",
    state_model: "m",
    card_endpoint: "",
    card_model: "",
    chat_timeout_secs: null,
    write_timeout_secs: null,
    director_timeout_secs: null,
    state_timeout_secs: null,
    card_timeout_secs: null,
    director_max_retries: 3,
    state_max_retries: 3,
    director_retry_delay_ms: 1000,
    state_retry_delay_ms: 1000,
    chat_thinking: false,
    no_reply_notice: "此刻没有可回应的角色。",
    semantic_recall_threshold: 0.5,
card_tool_enabled: true,
portrait_endpoint: "",
portrait_workflow: "",
    max_tool_iterations: 3,
    max_tool_calls_per_iteration: 3,
    hard_cap: 10,
    decay_factor: 0.5,
    divergence_threshold: 0.3,
    self_write_rounds: 50,
    role_anchor_unlock_turn: 5,
    history_window: 20,
    history_records_per_turn: 10,
    reply_order: "round-robin",
    unresolved_name: "佚名者",
    world_name: "",
    // issue #54：删对话时是否连记忆一起删。默认开 —— 弹窗会显示它。
    delete_memories_with_session: true,
    ...overrides,
  };
}

describe("密钥一节：留空 ≠ 清空", () => {
  it("说清「留空 = 保持原值」，并且给出另一个明确的清除动作", () => {
    render(
      <KeySection
        configDir="/home/surfacepro7/.config/diorama"
        settings={settings()}
        drafts={{ chat: "", write: "", director: "", state: "", card: "" }}
        onDraft={() => {}}
        onClearRequest={() => {}}
        onSave={() => {}}
        saving={false}
        error={null}
      />,
    );

    // 说明里必须同时有这两句话 —— 只说「留空 = 保持」而没有清除的出路，
    // 用户就只能靠猜。
    const text = document.body.textContent ?? "";
    expect(text).toContain("留空");
    expect(text).toContain("保持");
    expect(text).toContain("清除");
    // 前两句同义重复已合并；路径按辅助信息降级为小字。
    expect(text).toContain("输入框留空时点「保存密钥」，原有密钥保持不变。");
    expect(text).not.toContain("留空后保存，原来的密钥保持不变");
    expect(text).not.toContain("车卡");
    expect(screen.getByLabelText("角色卡")).toBeTruthy();
    // 路径来自 configDir 而不是写死：便携包在 <exe>/data，Windows 在
    // %LOCALAPPDATA%，写死 ~/.config 在那些场景会指错地方。
    const path = screen.getByText("/home/surfacepro7/.config/diorama/keys.toml");
    expect(path.parentElement?.className).toContain("text-[11px]");
  });

  it("每路各有一个「清除」按钮，且只有已设置的可以点", () => {
    render(
      <KeySection
        settings={settings()}
        drafts={{ chat: "", write: "", director: "", state: "", card: "" }}
        onDraft={() => {}}
        onClearRequest={() => {}}
        onSave={() => {}}
        saving={false}
        error={null}
      />,
    );

    const clears = screen.getAllByRole("button", { name: "清除" });
    expect(clears).toHaveLength(KEY_ROLES.length);

    // chat / write 已设置 → 可点；director / state / card 未设置 → 不可点
    //（点一个没配的密钥的「清除」是没有意义的）。
    // **不用 jest-dom 的 `toBeDisabled`** —— 仓库里没有引它的 setup，
    // 所以断言直接看 DOM 属性（`disabled` 在按钮上就是那个属性）。
    //
    // 这个字面量列表是刻意的：一路密钥加进来时，这里必须跟着改一次，否则
    // 「界面上的路数」和「后端认得的路数」可以悄悄不一致。
    const disabled = clears.map((b) => (b as HTMLButtonElement).disabled);
    expect(disabled).toEqual([false, false, true, true, true]);
  });

  it("点「清除」报的是**哪一路**，不是直接清除", () => {
    // 「清除」必须先经过确认（那是另一个组件的事），所以这一层只负责
    // 把「哪一路」报出去 —— 报错了路，清掉的就是别人的密钥。
    const onClearRequest = vi.fn();
    render(
      <KeySection
        settings={settings()}
        drafts={{ chat: "", write: "", director: "", state: "", card: "" }}
        onDraft={() => {}}
        onClearRequest={onClearRequest}
        onSave={() => {}}
        saving={false}
        error={null}
      />,
    );

    const clears = screen.getAllByRole("button", { name: "清除" });
    fireEvent.click(clears[1]);
    expect(onClearRequest).toHaveBeenCalledWith("write");
  });

  it("「已设置 / 未设置」读的是后端的布尔值，不靠解析掩码", () => {
    // 掩码是 `••••••••`，未设置是空串 —— 两者的区别**不该**由界面去猜。
    render(
      <KeySection
        settings={settings()}
        drafts={{ chat: "••••••••", write: "••••••••", director: "", state: "", card: "" }}
        onDraft={() => {}}
        onClearRequest={() => {}}
        onSave={() => {}}
        saving={false}
        error={null}
      />,
    );

    const state = (role: string) =>
      screen.getByTestId(`key-state-${role}`).textContent ?? "";
    expect(state("chat")).toBe("已设置");
    expect(state("write")).toBe("已设置");
    expect(state("director")).toBe("未设置");
    expect(state("state")).toBe("未设置");
  });

  it("输入框是密码类型，且值由外部的草稿驱动", () => {
    // 掩码不该以明文出现在 DOM 的 value 属性里 —— 一个 type="text" 的
    // 密钥框会把掩码原样摊在屏幕上。
    render(
      <KeySection
        settings={settings()}
        drafts={{ chat: "••••••••", write: "", director: "", state: "", card: "" }}
        onDraft={() => {}}
        onClearRequest={() => {}}
        onSave={() => {}}
        saving={false}
        error={null}
      />,
    );

    const input = screen.getByLabelText("对话") as HTMLInputElement;
    expect(input.type).toBe("password");
    expect(input.value).toBe("••••••••");
  });

  it("保存失败时原样显示后端的话", () => {
    // 「missing field `chat_model`」比「操作失败」有用得多。
    render(
      <KeySection
        settings={settings()}
        drafts={{ chat: "", write: "", director: "", state: "", card: "" }}
        onDraft={() => {}}
        onClearRequest={() => {}}
        onSave={() => {}}
        saving={false}
        error="missing field `chat_model`"
      />,
    );
    expect(screen.getByRole("alert").textContent ?? "").toContain(
      "missing field `chat_model`",
    );
  });
});

/**
 * 变量扫描（`{%name%}`）。
 *
 * **必须与后端 `crates/dio_llm/src/template.rs` 的 `slots_in` 一样** ——
 * 不一样的话，界面上说「你删掉了 x」而后端不这么认为（或者反过来），
 * 用户看到的是两套互相矛盾的警告。
 */
describe("提示词变量扫描", () => {
  it("按出现顺序找出 {%name%}", () => {
    expect(slotsIn("a {%max%} b {%vocab%} c {%max%}")).toEqual(["max", "vocab", "max"]);
  });

  it("没有配套的 %} 就此打住", () => {
    // 与后端一样：`{%` 没有 `%}` 就不算一个变量。
    expect(slotsIn("{%max%} then {%vocab")).toEqual(["max"]);
  });

  it("默认里有、改写里没了的变量被列出来", () => {
    expect(droppedSlots("最多 {%max%} 个，{%vocab%}", "最多 {%max%} 个")).toEqual(["vocab"]);
  });

  it("改写里多出来的（多半是拼错）被列出来", () => {
    expect(unknownSlots("{%max%} {%vocab%}", "{%max%} {%vocb%}")).toEqual(["vocb"]);
  });

  it("没改动的文本没有警告", () => {
    const same = "最多 {%max%} 个";
    expect(droppedSlots(same, same)).toEqual([]);
    expect(unknownSlots(same, same)).toEqual([]);
  });
});
