import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, fireEvent, within } from "@testing-library/react";
import { SettingsDialog } from "./SettingsDialog";

// Radix Select 在 jsdom 下要这几样：它用 pointer capture 判断「点在外面」。
// 不补的话展开菜单那一步会抛错，测到的就不是组件行为。
if (!Element.prototype.hasPointerCapture) {
  Element.prototype.hasPointerCapture = () => false;
  Element.prototype.setPointerCapture = () => {};
  Element.prototype.releasePointerCapture = () => {};
}
if (!Element.prototype.scrollIntoView) {
  Element.prototype.scrollIntoView = () => {};
}

const getSettings = vi.fn();
const saveSettings = vi.fn();
const listPromptTemplates = vi.fn();
const getSemanticModelStatus = vi.fn();
const listEndpoints = vi.fn();
const saveLlmRouting = vi.fn();
const probeEndpointModels = vi.fn();

vi.mock("../api", () => ({
  getSettings: () => getSettings(),
  listPromptTemplates: () => listPromptTemplates(),
  saveSettings: (value: unknown) => saveSettings(value),
  clearApiKey: () => Promise.resolve(),
  // 「连接与模型」页：一条端点，供草稿存活用例在它上面敲字。
  listEndpoints: () => listEndpoints(),
  saveLlmRouting: (payload: unknown) => saveLlmRouting(payload),
  probeEndpointModels: (...args: unknown[]) => probeEndpointModels(...args),
  // 设置页用它的 config_dir 显示「设置保存在哪」。
  getStartupInfo: () =>
    Promise.resolve({
      cards_dir: "/home/user/.local/share/diorama/cards",
      store: "/home/user/.local/share/diorama/memory.db",
      config_dir: "/home/user/.config/diorama",
      user_cards: [],
      characters: [],
    }),
  getSemanticModelStatus: () => getSemanticModelStatus(),
  downloadSemanticModel: () => Promise.resolve(),
  deleteSemanticModel: () => Promise.resolve(),
}));

const BASE = {
  chat_api_key: "",
  write_api_key: "",
  director_api_key: "",
  state_api_key: "",
  card_api_key: "",
  history_window: 20,
  history_records_per_turn: 10,
  delete_memories_with_session: false,
  director_max_retries: 3,
  director_retry_delay_ms: 500,
  state_max_retries: 3,
  state_retry_delay_ms: 500,
  max_tool_calls_per_iteration: 4,
  max_tool_iterations: 3,
  hard_cap: 8,
  decay_factor: 0.7,
  reply_order: "natural",
  divergence_threshold: 10,
  self_write_rounds: 50,
  no_reply_notice: "此刻没有可回应的角色。",
  semantic_recall_threshold: 0.5,
card_tool_enabled: true,
portrait_endpoint: "",
portrait_workflow: "",
  portrait_model: "",
  portrait_timeout_secs: null,
  portrait_kind: "",
  role_anchor_unlock_turn: 50,
};

const ENDPOINTS = [
  {
    id: "ep1",
    name: "A 网关",
    base_url: "https://a.example/v1",
    api_key: "",
    models: ["gpt-4.1"],
  },
  {
    id: "ep2",
    name: "本地 ComfyUI",
    base_url: "http://127.0.0.1:8188",
    api_key: "",
    models: ["sdxl.safetensors"],
    kind: "comfyui",
  },
];

beforeEach(() => {
  listEndpoints.mockReset();
  listEndpoints.mockResolvedValue(ENDPOINTS);
  saveLlmRouting.mockReset();
  saveLlmRouting.mockResolvedValue(undefined);
  probeEndpointModels.mockReset();
  probeEndpointModels.mockResolvedValue([]);
  getSettings.mockReset();
  getSettings.mockResolvedValue({ ...BASE });
  saveSettings.mockReset();
  saveSettings.mockResolvedValue(undefined);
  listPromptTemplates.mockReset();
  listPromptTemplates.mockResolvedValue([]);
  getSemanticModelStatus.mockReset();
  getSemanticModelStatus.mockResolvedValue({
    platform: "desktop",
    supported: true,
    active: false,
    model: { installed: false, path: null, files: [], bytes: 0 },
    runtime: { installed: false, variant: null, path: null, bytes: 0 },
  });
});

async function openPage(label: string) {
  render(<SettingsDialog open onOpenChange={() => {}} />);
  await screen.findByRole("button", { name: "连接与模型" });
  fireEvent.click(screen.getByRole("button", { name: label }));
}

/** 七页同时挂载，保存按钮按所在页取，避免拿到隐藏页的同名按钮。 */
function pageSave(page: string) {
  return within(screen.getByTestId(`settings-page-${page}`)).getByTestId("number-fields-save");
}

describe(
  "系统页数值控件接线",
  //  每条用例都渲染整张设置页；每通道采样控件并入后整页更重，
  //  5 秒默认余量在本机开发机上已贴线，放宽到 15 秒。
  { timeout: 15_000 },
  () => {
  it("生效时机只在标题下说一次，底部只说各节分别保存", async () => {
    render(<SettingsDialog open onOpenChange={() => {}} />);
    await screen.findByRole("button", { name: "连接与模型" });
    // 外观是唯一不写配置文件、不需要保存按钮的一节，底部那句话把例外点出来。
    expect(screen.getByText("各节分别保存；外观改动立即生效。")).toBeTruthy();
    // 路径来自后端 config_dir，不是写死的 ~/.config/diorama：
    // 便携包在 <exe>/data，Windows 在 %LOCALAPPDATA%，写死哪一个都会说错。
    const description = screen.getByText(/模型连接、密钥、提示词与调度参数保存在/).textContent ?? "";
    expect(description).toContain("/home/user/.config/diorama");
    expect(description).toContain("从下一次新建世界或切换世界起生效");
  });

  it("全部提示词收在「提示词模板」页，按通道分组", async () => {
    listPromptTemplates.mockResolvedValue([
      {
        id: "chat_role_contract",
        lane: "chat",
        title: "对话角色约束",
        active: "对话默认",
        source: "builtin",
        builtin: "对话默认",
        issues: [],
      },
      {
        id: "director_system",
        lane: "director",
        title: "导演选角",
        active: "导演默认",
        source: "builtin",
        builtin: "导演默认",
        issues: [],
      },
    ]);

    await openPage("对话");
    // 通道页只放日常参数，不再有提示词编辑框。
    for (const page of ["chat", "director", "state", "write", "card"]) {
      expect(within(screen.getByTestId(`settings-page-${page}`)).queryByLabelText(/的提示词$/)).toBeNull();
    }

    fireEvent.click(screen.getByRole("button", { name: "提示词模板" }));
    const advanced = screen.getByTestId("settings-page-advanced");
    // 按通道分组折叠，组里只有本通道的模板。
    const chatGroup = within(advanced).getByTestId("prompt-group-chat");
    expect(within(chatGroup).getByLabelText("编辑「对话角色约束」的提示词")).toBeTruthy();
    expect(within(chatGroup).queryByLabelText("编辑「导演选角」的提示词")).toBeNull();
    const directorGroup = within(advanced).getByTestId("prompt-group-director");
    expect(within(directorGroup).getByLabelText("编辑「导演选角」的提示词")).toBeTruthy();
    // 没有模板的通道不出组。
    expect(within(advanced).queryByTestId("prompt-group-state")).toBeNull();
  });

  it("导演页展示已生效的重试与调度旋钮", async () => {
    await openPage("导演");
    expect(screen.getByTestId("field-director-retries")).toBeTruthy();
    expect(screen.getByTestId("field-director-delay")).toBeTruthy();
    expect(screen.getByTestId("field-hard-cap")).toBeTruthy();
    expect(screen.getByTestId("field-decay-factor")).toBeTruthy();
  });

  it("导演页的发言者选择策略只有两种真正不同的取值", async () => {
    await openPage("导演");
    // 走 shadcn Select：展开菜单后数可见项，而不是读原生 option。
    fireEvent.pointerDown(screen.getByTestId("field-reply-order"), {
      button: 0,
      ctrlKey: false,
      pointerType: "mouse",
    });
    const items = await screen.findAllByRole("option");
    expect(items.map((o) => o.textContent)).toEqual(["按名单顺序", "优先发言少者"]);
  });

  it("切换发言者选择策略后整包回传，只覆盖该字段", async () => {
    await openPage("导演");
    fireEvent.pointerDown(screen.getByTestId("field-reply-order"), {
      button: 0,
      ctrlKey: false,
      pointerType: "mouse",
    });
    fireEvent.click(await screen.findByRole("option", { name: "优先发言少者" }));
    const save = pageSave("director");
    await waitFor(() => expect(save.hasAttribute("disabled")).toBe(false));
    fireEvent.click(save);
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    const payload = saveSettings.mock.calls[0][0];
    expect(payload.reply_order).toBe("auto");
    expect(payload.hard_cap).toBe(8);
    expect(payload.history_window).toBe(20);
  });

  it("状态页展示刚接线的重试旋钮", async () => {
    await openPage("状态");
    expect(screen.getByTestId("field-state-retries")).toBeTruthy();
    expect(screen.getByTestId("field-state-delay")).toBeTruthy();
  });

  it("写入页展示自动写入间隔，并随整包回传", async () => {
    await openPage("写入");
    const input = screen.getByTestId("field-self-write-rounds");
    expect((input as HTMLInputElement).value).toBe("50");
    fireEvent.change(input, { target: { value: "12" } });
    fireEvent.click(pageSave("write"));
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    expect(saveSettings.mock.calls[0][0].self_write_rounds).toBe(12);
    expect(saveSettings.mock.calls[0][0].history_window).toBe(20);
  });

  it("对话页的无人回应提示可清空，空串随整包回传", async () => {
    await openPage("对话");
    const input = screen.getByTestId("field-no-reply-notice");
    expect((input as HTMLInputElement).value).toBe("此刻没有可回应的角色。");
    fireEvent.change(input, { target: { value: "" } });
    fireEvent.click(screen.getByTestId("notice-save"));
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    expect(saveSettings.mock.calls[0][0].no_reply_notice).toBe("");
    expect(saveSettings.mock.calls[0][0].history_window).toBe(20);
  });

  it("角色与立绘页：生成开关、立绘一路与工作流一起保存", async () => {
    await openPage("角色与立绘");
    const page = within(screen.getByTestId("settings-page-card"));
    const toggle = page.getByTestId("field-card-tool-enabled");
    expect((toggle as HTMLInputElement).checked).toBe(true);
    fireEvent.click(toggle);

    // 立绘端点只列图像可用的端点（三种类型都算），未绑定时没有工作流框。
    const select = (await waitFor(() => {
      const el = page.getByTestId("field-portrait-endpoint") as HTMLSelectElement;
      expect(el.options.length).toBe(3);
      return el;
    })) as HTMLSelectElement;
    expect(page.queryByTestId("field-portrait-workflow")).toBeNull();

    fireEvent.change(select, { target: { value: "ep2" } });
    // ComfyUI 端点：模型可留空，出现工作流文件框。
    fireEvent.change(page.getByTestId("field-portrait-model"), {
      target: { value: "sdxl.safetensors" },
    });
    fireEvent.change(page.getByTestId("field-portrait-timeout"), { target: { value: "300" } });
    fireEvent.change(page.getByTestId("field-portrait-workflow"), {
      target: { value: "/workflows/portrait.json" },
    });
    fireEvent.click(page.getByTestId("card-settings-save"));

    await waitFor(() => expect(saveLlmRouting).toHaveBeenCalledTimes(1));
    expect(saveSettings).toHaveBeenCalledTimes(1);
    const payload = saveSettings.mock.calls[0][0];
    expect(payload.card_tool_enabled).toBe(false);
    expect(payload.portrait_workflow).toBe("/workflows/portrait.json");
    expect(payload.no_reply_notice).toBe("此刻没有可回应的角色。");

    const routing = saveLlmRouting.mock.calls[0][0];
    // 只交立绘一路，不交对话思考：别的路与开关保持原样。
    expect(routing.lanes).toEqual([
      { lane: "portrait", endpoint_id: "ep2", model: "sdxl.safetensors", timeout_secs: 300 },
    ]);
    expect(routing.chat_thinking).toBeUndefined();
    expect(routing.endpoints.map((e: { id: string; kind: string; api_key: string }) => [e.id, e.kind, e.api_key])).toEqual([
      ["ep1", "openai", ""],
      ["ep2", "comfyui", ""],
    ]);
  });

  it("角色与立绘页：已保存的立绘地址对回端点，只改开关时不碰立绘一路", async () => {
    getSettings.mockResolvedValue({
      ...BASE,
      portrait_endpoint: "http://127.0.0.1:8188",
      portrait_kind: "comfyui",
      portrait_workflow: "/w.json",
    });
    await openPage("角色与立绘");
    const page = within(screen.getByTestId("settings-page-card"));
    await waitFor(() =>
      expect((page.getByTestId("field-portrait-endpoint") as HTMLSelectElement).value).toBe("ep2"),
    );
    expect((page.getByTestId("field-portrait-workflow") as HTMLInputElement).value).toBe("/w.json");
    expect((page.getByTestId("field-portrait-model") as HTMLInputElement).placeholder).toBe(
      "checkpoint 文件名，可留空",
    );
    fireEvent.click(page.getByTestId("field-card-tool-enabled"));
    fireEvent.click(page.getByTestId("card-settings-save"));
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    expect(saveLlmRouting).not.toHaveBeenCalled();
  });

  it("角色与立绘页：OpenAI 兼容端点未填模型时不能保存", async () => {
    await openPage("角色与立绘");
    const page = within(screen.getByTestId("settings-page-card"));
    const select = await waitFor(() => {
      const el = page.getByTestId("field-portrait-endpoint") as HTMLSelectElement;
      expect(el.options.length).toBe(3);
      return el;
    });
    fireEvent.change(select, { target: { value: "ep1" } });
    await waitFor(() => expect(page.getByText("OpenAI 兼容图像接口需填写模型名。")).toBeTruthy());
    expect(page.getByTestId("card-settings-save").hasAttribute("disabled")).toBe(true);
  });

  it("连接引用按钮定位到连接配置锚点", async () => {
    const scrollIntoView = vi.fn();
    const original = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = scrollIntoView;
    try {
      await openPage("角色与立绘");
      fireEvent.click(screen.getByRole("button", { name: "查看连接与模型" }));
      await waitFor(() => expect(scrollIntoView).toHaveBeenCalled());
      expect(document.querySelector('[data-slot="settings-connections"]')).not.toBeNull();
      expect(
        document.querySelector('[data-settings-page="overview"]')?.getAttribute("aria-current"),
      ).toBe("page");
    } finally {
      Element.prototype.scrollIntoView = original;
    }
  });

  it("对话页展示工具预算旋钮", async () => {
    await openPage("对话");
    expect(screen.getByTestId("field-max-tool-calls")).toBeTruthy();
    expect(screen.getByTestId("field-max-tool-iterations")).toBeTruthy();
  });

  it("保存状态重试次数时整包回传，只覆盖本页字段", async () => {
    await openPage("状态");
    const input = screen.getByTestId("field-state-retries");
    fireEvent.change(input, { target: { value: "7" } });
    const save = pageSave("state");
    await waitFor(() => expect(save.hasAttribute("disabled")).toBe(false));
    fireEvent.click(save);
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    const payload = saveSettings.mock.calls[0][0];
    expect(payload.state_max_retries).toBe(7);
    expect(payload.state_retry_delay_ms).toBe(500);
    // 未展示的字段必须原样交回，否则一次保存会抹掉它们。
    expect(payload.director_max_retries).toBe(3);
    expect(payload.history_window).toBe(20);
    expect(payload.chat_api_key).toBe("");
  });

  it("导演接口切到决策模型后整包回传", async () => {
    await openPage("导演");
    fireEvent.pointerDown(screen.getByTestId("field-director-api-kind"), {
      button: 0,
      ctrlKey: false,
      pointerType: "mouse",
    });
    fireEvent.click(await screen.findByRole("option", { name: "决策模型" }));
    //  接口类型已拆成自己的区块（owner 2026-12-24 的入口整改），保存按钮
    //  也跟着这一区块走；门槛仍在「高级 · 决策模型门槛」里。
    const save = within(screen.getByTestId("settings-page-director")).getByTestId(
      "director-kind-fields-save",
    );
    await waitFor(() => expect(save.hasAttribute("disabled")).toBe(false));
    fireEvent.click(save);
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    const payload = saveSettings.mock.calls[0][0];
    expect(payload.director_api_kind).toBe("decision");
    expect(payload.hard_cap).toBe(8);
  });
  it("决策门槛超过 1 时禁用保存", async () => {
    await openPage("导演");
    const page = screen.getByTestId("settings-page-director");
    fireEvent.change(within(page).getByTestId("field-director-named-threshold"), {
      target: { value: "1.5" },
    });
    const save = within(page).getByTestId("decider-fields-save");
    await waitFor(() => expect(save.hasAttribute("disabled")).toBe(true));
  });
  it("非法数值禁用保存", async () => {
    await openPage("导演");
    fireEvent.change(screen.getByTestId("field-decay-factor"), {
      target: { value: "abc" },
    });
    const save = pageSave("director");
    await waitFor(() => expect(save.hasAttribute("disabled")).toBe(true));
  });

  it("语义召回页说明召回方式并展示实测门槛", async () => {
    await openPage("语义召回模型");
    const page = screen.getByTestId("settings-page-semantic-model");
    const text = page.textContent ?? "";
    expect(text).toContain("L2 归一化");
    expect(text).toContain("余弦相似度");
    expect(text).toContain("最多 5 条进入对话");
    expect(text).toContain("正确召回 15 条，误召回 0 条");
    expect((screen.getByTestId("field-semantic-recall-threshold") as HTMLInputElement).value).toBe("0.5");
  });

  it("修改召回门槛后整包回传，其它字段原样保留", async () => {
    await openPage("语义召回模型");
    fireEvent.change(screen.getByTestId("field-semantic-recall-threshold"), {
      target: { value: "0.62" },
    });
    fireEvent.click(pageSave("semantic-model"));
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    const payload = saveSettings.mock.calls[0][0];
    expect(payload.semantic_recall_threshold).toBe(0.62);
    expect(payload.history_window).toBe(20);
    expect(payload.no_reply_notice).toBe("此刻没有可回应的角色。");
  });

  it("召回门槛低于实测下界时禁用保存", async () => {
    await openPage("语义召回模型");
    fireEvent.change(screen.getByTestId("field-semantic-recall-threshold"), {
      target: { value: "0.1" },
    });
    const save = pageSave("semantic-model");
    await waitFor(() => expect(save.hasAttribute("disabled")).toBe(true));
  });
});

describe(
  "设置页草稿的生命周期",
  { timeout: 15_000 },
  () => {
  const openDialog = async () => {
    render(<SettingsDialog open onOpenChange={() => {}} />);
    await screen.findByRole("button", { name: "连接与模型" });
  };

  it("导航往返后，各页输入到一半的值仍在", async () => {
    await openDialog();
    fireEvent.click(screen.getByRole("button", { name: "展开端点 1" }));
    fireEvent.change(screen.getByLabelText("端点 1 名称"), { target: { value: "改过的名字" } });
    fireEvent.click(screen.getByRole("button", { name: "导演" }));
    fireEvent.change(screen.getByTestId("field-director-retries"), {
      target: { value: "9" },
    });
    fireEvent.click(screen.getByRole("button", { name: "对话" }));
    fireEvent.change(screen.getByTestId("context-multiplier-input"), {
      target: { value: "7" },
    });

    fireEvent.click(screen.getByRole("button", { name: "连接与模型" }));
    expect((screen.getByLabelText("端点 1 名称") as HTMLInputElement).value).toBe("改过的名字");
    fireEvent.click(screen.getByRole("button", { name: "导演" }));
    expect((screen.getByTestId("field-director-retries") as HTMLInputElement).value).toBe("9");
    fireEvent.click(screen.getByRole("button", { name: "对话" }));
    expect((screen.getByTestId("context-multiplier-input") as HTMLInputElement).value).toBe("7");
  });

  it("一页保存后，其它页未提交的草稿不被重置", async () => {
    await openDialog();
    fireEvent.click(screen.getByRole("button", { name: "展开端点 1" }));
    fireEvent.change(screen.getByLabelText("端点 1 名称"), { target: { value: "改过的名字" } });
    fireEvent.click(screen.getByRole("button", { name: "导演" }));
    fireEvent.change(screen.getByTestId("field-director-retries"), {
      target: { value: "9" },
    });
    fireEvent.click(screen.getByRole("button", { name: "写入" }));
    fireEvent.change(screen.getByTestId("field-divergence"), {
      target: { value: "17" },
    });
    // 在状态页保存，走完整的 reload() 链路。
    fireEvent.click(screen.getByRole("button", { name: "状态" }));
    fireEvent.change(screen.getByTestId("field-state-retries"), {
      target: { value: "6" },
    });
    fireEvent.click(pageSave("state"));
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));

    fireEvent.click(screen.getByRole("button", { name: "连接与模型" }));
    expect((screen.getByLabelText("端点 1 名称") as HTMLInputElement).value).toBe("改过的名字");
    fireEvent.click(screen.getByRole("button", { name: "导演" }));
    expect((screen.getByTestId("field-director-retries") as HTMLInputElement).value).toBe("9");
    fireEvent.click(screen.getByRole("button", { name: "写入" }));
    expect((screen.getByTestId("field-divergence") as HTMLInputElement).value).toBe("17");
  });

  it("关闭再打开时草稿按设计归零", async () => {
    const onOpenChange = vi.fn();
    const view = render(<SettingsDialog open onOpenChange={onOpenChange} />);
    await screen.findByRole("button", { name: "连接与模型" });
    await screen.findByTestId("endpoint-card-0");
    fireEvent.click(screen.getByRole("button", { name: "展开端点 1" }));
    // eslint-disable-next-line no-console
    await screen.findByLabelText("端点 1 名称");
    fireEvent.change(screen.getByLabelText("端点 1 名称"), { target: { value: "改过的名字" } });

    view.rerender(<SettingsDialog open={false} onOpenChange={onOpenChange} />);
    view.rerender(<SettingsDialog open onOpenChange={onOpenChange} />);
    await screen.findByRole("button", { name: "连接与模型" });
    // 端点卡重开时回到收起态：先展开再读盘上值。
    await screen.findByTestId("endpoint-card-0");
    fireEvent.click(screen.getByRole("button", { name: "展开端点 1" }));
    await screen.findByLabelText("端点 1 名称");
    expect((screen.getByLabelText("端点 1 名称") as HTMLInputElement).value).toBe("A 网关");
  });
});

describe("设置页弹窗尺寸", () => {
  it("宽度不被 DialogContent 默认的 sm:max-w-lg 压住", async () => {
    // 回归：DialogContent 自带 `sm:max-w-lg`（512px），设置页只传 `max-w-none`
    // 覆盖不了不同断点的类，结果整页被卡在 512px，比角色库 / 世界设定窄一半。
    // 修法是补 `sm:max-w-none`；这里锁住「不能再出现不带 sm: 前缀的 max-w-lg」。
    render(<SettingsDialog open onOpenChange={() => {}} />);
    const dialog = await screen.findByRole("dialog");
    const cls = dialog.className;
    expect(cls).not.toMatch(/(^|\s)max-w-lg(\s|$)/);
    expect(cls).toContain("sm:max-w-none");
    expect(cls).toContain("sm:w-[min(1180px,94vw)]");
  });
});
