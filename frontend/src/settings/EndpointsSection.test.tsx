import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, fireEvent, within } from "@testing-library/react";
import { EndpointsSection } from "./EndpointsSection";

const listEndpoints = vi.fn();
const probeEndpointModels = vi.fn();
const saveLlmRouting = vi.fn();
const tryLane = vi.fn();
const saveSettings = vi.fn();
const { toastSuccess } = vi.hoisted(() => ({ toastSuccess: vi.fn() }));

vi.mock("sonner", () => ({
  toast: { success: toastSuccess, error: vi.fn() },
}));

vi.mock("../api", () => ({
  listEndpoints: () => listEndpoints(),
  probeEndpointModels: (
    baseUrl: string,
    endpointId: string | null,
    apiKey: string,
    kind: string,
    callId?: string,
    modality?: string,
  ) => probeEndpointModels(baseUrl, endpointId, apiKey, kind, callId, modality),
  saveLlmRouting: (payload: unknown) => saveLlmRouting(payload),
  tryLane: (lane: string, voice?: string) => tryLane(lane, voice),
  saveSettings: (payload: unknown) => saveSettings(payload),
  newCallId: () => "call-test",
  cancelLlmCall: () => Promise.resolve(),
  isCancelled: (e: unknown) => String(e).includes("已取消"),
}));

const MASK = "••••••••";

/** 五路里只有对话配过；其余四项是空串，与全新安装后第一次打开这一页一样。 */
const BASE = {
  chat_endpoint: "https://a.example/v1",
  chat_model: "gpt-4.1",
  chat_timeout_secs: 30,
  chat_thinking: false,
  write_endpoint: "",
  write_model: "",
  write_timeout_secs: null,
  director_endpoint: "",
  director_model: "",
  director_timeout_secs: null,
  state_endpoint: "",
  state_model: "",
  state_timeout_secs: null,
  card_endpoint: "",
  card_model: "",
  card_timeout_secs: null,
  portrait_endpoint: "",
  portrait_model: "",
  portrait_timeout_secs: null,
  // 没展示的字段：保存时不该被这个区块碰。
  history_window: 20,
};

const CARDS = [
  {
    id: "ep1",
    name: "A 网关",
    base_url: "https://a.example/v1",
    api_key: MASK,
    models: ["gpt-4.1", "gpt-4.1-mini"],
  },
];

// Radix 弹层定位要量尺寸；jsdom 没有 ResizeObserver。
if (!("ResizeObserver" in globalThis)) {
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}

beforeEach(() => {
  listEndpoints.mockReset();
  probeEndpointModels.mockReset();
  saveLlmRouting.mockReset();
  toastSuccess.mockReset();
  listEndpoints.mockResolvedValue(CARDS);
  probeEndpointModels.mockResolvedValue([]);
  saveLlmRouting.mockResolvedValue(undefined);
  tryLane.mockReset();
  saveSettings.mockReset();
  saveSettings.mockResolvedValue(undefined);
});

const mount = (settings: unknown = BASE) =>
  render(<EndpointsSection settings={settings as never} onSaved={() => {}} />);

/** 三条端点：两条 OpenAI 兼容（一条没报清单）+ 一条本地。 */
const TWO = [
  ...CARDS,
  {
    id: "ep2",
    name: "B 网关",
    base_url: "https://b.example/v1",
    api_key: "",
    models: ["qwen3", "qwen3-coder"],
  },
  {
    id: "ep3",
    name: "C 本地",
    base_url: "http://127.0.0.1:8080/v1",
    api_key: "",
    models: [],
  },
];

/**
 * 每行只有这一个控件承载「这条绑了哪条端点、哪个模型」：按钮文本是
 * `端点名/模型名`（没绑时是「不使用」）。
 */
const comboText = (lane: string) =>
  (screen.getByLabelText(`${lane}端点与模型`) as HTMLButtonElement).textContent ?? "";

/** 打开某一路的已存模型列表。手填框在列表里，不在行上。 */
const openLaneList = async (lane: string) => {
  fireEvent.click(screen.getByLabelText(`${lane}端点与模型`));
  return screen.findByRole("listbox", { name: `${lane}可选模型` });
};

const laneModelInput = (lane: string) =>
  screen.getByLabelText(`${lane}模型名`) as HTMLInputElement;

/** 端点卡默认收起：要碰卡内字段的测试先全部展开。 */
const expandAll = async () => {
  await waitFor(() => expect(screen.queryByTestId("endpoint-card-0")).not.toBeNull());
  for (const btn of screen.getAllByRole("button", { name: /展开端点 \d+/ })) {
    fireEvent.click(btn);
  }
};

const saveButton = () => screen.getByRole("button", { name: "保存连接配置" });

describe("连接与模型：端点清单", () => {
  it("盘上一路地址对回端点，五路各一行", async () => {
    mount();
    // 端点清单先到、五路随后按地址对上去，所以等的是复合按钮本身。
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));
    expect(screen.queryByTestId("endpoint-card-0")).not.toBeNull();

    // 对话的地址与 ep1 一致，选中它；模型名沿用盘上的值。
    expect(comboText("对话")).toContain("A 网关/gpt-4.1");

    // 没配过的路是「不使用」。
    expect(comboText("写入")).toContain("不使用");

    // 已保存的密钥不回填：空输入框 + 提示，输入类型默认遮住。
    await expandAll();
    const keyInput = screen.getByLabelText("端点 1 密钥") as HTMLInputElement;
    expect(keyInput.value).toBe("");
    expect(keyInput.type).toBe("password");
    expect(keyInput.placeholder).toBe("已保存密钥，留空表示不改");
  });

  it("五路卡片：路名与「测试连接」同在头部行，字段网格不再给路名留列", async () => {
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));
    const chatRow = (screen.getByLabelText("对话端点与模型") as HTMLElement).closest(
      ".grid",
    ) as HTMLElement;
    const chatClasses = chatRow.className.split(/\s+/);
    expect(chatClasses).toContain("grid-cols-2");
    expect(chatClasses).toContain("sm:grid-cols-[minmax(0,1fr)_72px_84px]");
    // 路名与按钮同在头部行：按钮不独占一行（真机 2026-12-30）。
    const header = chatRow.previousElementSibling as HTMLElement;
    expect(header.textContent).toContain("对话");
    expect(header.querySelector('[data-testid="routing-chat-try"]')).toBeTruthy();
    const writeRow = (screen.getByLabelText("写入端点与模型") as HTMLElement).closest(
      ".grid",
    ) as HTMLElement;
    expect(writeRow.className.split(/\s+/)).toContain("sm:grid-cols-[minmax(0,1fr)_72px]");
  });

  it("新敲的密钥默认遮住，可以显式显示", async () => {
    mount();
    await expandAll();

    const keyInput = screen.getByLabelText("端点 1 密钥") as HTMLInputElement;
    fireEvent.change(keyInput, { target: { value: "sk-local-test" } });
    expect(keyInput.type).toBe("password");

    fireEvent.click(screen.getByRole("button", { name: "显示端点 1 密钥" }));
    expect((screen.getByLabelText("端点 1 密钥") as HTMLInputElement).type).toBe("text");

    fireEvent.click(screen.getByRole("button", { name: "隐藏端点 1 密钥" }));
    expect((screen.getByLabelText("端点 1 密钥") as HTMLInputElement).type).toBe("password");
  });

  it("清单为空时说明先新建端点", async () => {
    listEndpoints.mockResolvedValue([]);
    mount({ ...BASE, chat_endpoint: "", chat_model: "" });
    await waitFor(() => expect(screen.queryByTestId("endpoints-empty")).not.toBeNull());
    expect(
      screen.getByText("还没有端点。新建端点并填入接口地址后，模型分配出现可选项。"),
    ).toBeTruthy();
  });

  it("获取模型列表把模型写回这一条端点", async () => {
    probeEndpointModels.mockResolvedValue(["gpt-4.1", "gpt-4.1-mini", "o4-mini"]);
    mount();
    await expandAll();

    fireEvent.click(screen.getByRole("button", { name: "获取模型列表" }));
    await waitFor(() => expect(screen.getByText("3 个模型。")).toBeTruthy());

    // 密钥留空，后端按 id 取盘上的真值。
    expect(probeEndpointModels).toHaveBeenCalledWith(
      "https://a.example/v1", "ep1", "", "openai", "call-test", undefined,
    );
    expect(screen.getByText("gpt-4.1、gpt-4.1-mini、o4-mini")).toBeTruthy();
  });

  it("服务没有模型清单时提示可以直接填", async () => {
    probeEndpointModels.mockResolvedValue([]);
    mount();
    await expandAll();
    fireEvent.click(screen.getByRole("button", { name: "获取模型列表" }));
    await waitFor(() =>
      expect(screen.getByText("该服务没有提供模型列表，模型名可直接填写。")).toBeTruthy(),
    );
  });

  it("探测失败原样显示后端那句话", async () => {
    probeEndpointModels.mockRejectedValue("连接被拒绝");
    mount();
    await expandAll();
    fireEvent.click(screen.getByRole("button", { name: "获取模型列表" }));
    await waitFor(() => expect(screen.getByText("连接被拒绝")).toBeTruthy());
  });
});

describe("连接与模型：保存", () => {
  it("整包交出去：端点、五路绑定、思考开关", async () => {
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));

    // 手填换模型：打开列表，填名字，点「使用」。
    await openLaneList("对话");
    fireEvent.change(screen.getByLabelText("对话模型名"), { target: { value: "gpt-4.1-mini" } });
    fireEvent.click(screen.getByRole("button", { name: "使用" }));
    await waitFor(() => expect(comboText("对话")).toContain("A 网关/gpt-4.1-mini"));

    fireEvent.click(screen.getByLabelText("对话思考"));
    await waitFor(() => expect(saveButton().hasAttribute("disabled")).toBe(false));
    fireEvent.click(saveButton());

    await waitFor(() => expect(saveLlmRouting).toHaveBeenCalledTimes(1));
    const payload = saveLlmRouting.mock.calls[0][0];

    expect(payload.endpoints).toEqual([
      {
        id: "ep1",
        name: "A 网关",
        base_url: "https://a.example/v1",
        // 留空表示不改，后端保留盘上密钥。
        api_key: "",
        models: ["gpt-4.1", "gpt-4.1-mini"],
        kind: "openai",
      },
    ]);
    expect(payload.lanes).toHaveLength(7);
    expect(payload.lanes[5]).toEqual({
      lane: "portrait",
      endpoint_id: "",
      model: "",
      timeout_secs: null,
      sampling: undefined,
    });
    expect(payload.lanes[6]).toEqual({
      lane: "tts",
      endpoint_id: "",
      model: "",
      timeout_secs: null,
      sampling: undefined,
    });
    expect(payload.lanes[0]).toEqual({
      lane: "chat",
      endpoint_id: "ep1",
      model: "gpt-4.1-mini",
      timeout_secs: 30,
    });
    // 没绑端点的路交空端点，后端据此把这一路删掉。
    expect(payload.lanes[1]).toEqual({
      lane: "write",
      endpoint_id: "",
      model: "",
      timeout_secs: null,
      sampling: {
        temperature: null,
        top_p: null,
        max_tokens: null,
      },
    });
    expect(payload.chat_thinking).toBe(true);
    expect(payload.clear_keys).toEqual([]);
  });

  it("保存成功后收起端点并给出提示", async () => {
    mount();
    await expandAll();

    fireEvent.change(screen.getByLabelText("端点 1 名称"), { target: { value: "A 网关（新）" } });
    await waitFor(() => expect(saveButton().hasAttribute("disabled")).toBe(false));
    fireEvent.click(saveButton());

    await waitFor(() => expect(toastSuccess).toHaveBeenCalledWith("连接配置已保存。"));
    // 保存完回到摘要：字段不在，展开按钮在。
    expect(screen.queryByLabelText("端点 1 密钥")).toBeNull();
    expect(screen.getByText(/已绑定：对话/)).toBeTruthy();
    const expand = screen.getByRole("button", { name: "展开端点 1" });
    fireEvent.click(expand);
    expect(screen.getByLabelText("端点 1 密钥")).toBeTruthy();
  });

  it("删除端点让绑在它上面的路回到「不使用」", async () => {
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));
    await expandAll();

    fireEvent.click(screen.getByRole("button", { name: "删除端点" }));
    // 先问一句：确认框说明哪几路会回到「不使用」；取消则什么都不动。
    const dialog = await screen.findByRole("alertdialog");
    expect(dialog.textContent).toContain("对话");
    expect(dialog.textContent).toContain("不使用");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(screen.queryByTestId("endpoint-card-0")).not.toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "删除端点" }));
    await screen.findByRole("alertdialog");
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    await waitFor(() => expect(screen.queryByTestId("endpoint-card-0")).toBeNull());
    expect(comboText("对话")).toContain("不使用");

    await waitFor(() => expect(saveButton().hasAttribute("disabled")).toBe(false));
    fireEvent.click(saveButton());
    await waitFor(() => expect(saveLlmRouting).toHaveBeenCalledTimes(1));
    expect(saveLlmRouting.mock.calls[0][0].endpoints).toEqual([]);
    expect(saveLlmRouting.mock.calls[0][0].lanes[0].endpoint_id).toBe("");
  });

  it("清除密钥交空值与 id，而不是让空输入框兼任", async () => {
    mount();
    await expandAll();

    fireEvent.click(screen.getByLabelText("端点 1 清除密钥"));
    // 勾上之后密钥框不可编辑：这一条要删掉，不能同时又填一个新值。
    await waitFor(() =>
      expect((screen.getByLabelText("端点 1 密钥") as HTMLInputElement).disabled).toBe(true),
    );

    await waitFor(() => expect(saveButton().hasAttribute("disabled")).toBe(false));
    fireEvent.click(saveButton());
    await waitFor(() => expect(saveLlmRouting).toHaveBeenCalledTimes(1));
    const payload = saveLlmRouting.mock.calls[0][0];
    expect(payload.endpoints[0].api_key).toBe("");
    expect(payload.clear_keys).toEqual(["ep1"]);
  });

  it("同一帧里新建端点并绑给一路，保存后按地址对回新 id", async () => {
    // 第一次读是空清单；保存后重读，后端给这条端点发了 ep1。
    listEndpoints.mockReset();
    listEndpoints
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([
        {
          id: "ep1",
          name: "B 网关",
          base_url: "https://b.example/v1",
          api_key: "",
          models: [],
        },
      ]);
    mount({ ...BASE, chat_endpoint: "", chat_model: "" });
    await waitFor(() => expect(screen.queryByTestId("endpoints-empty")).not.toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "新建端点" }));
    await waitFor(() => expect(screen.queryByTestId("endpoint-card-0")).not.toBeNull());
    fireEvent.change(screen.getByLabelText("端点 1 接口地址"), {
      target: { value: "https://b.example/v1" },
    });
    fireEvent.change(screen.getByLabelText("端点 1 名称"), { target: { value: "B 网关" } });

    // 新端点通过列表绑给对话：它还没存模型清单，选「只定端点」那一项。
    await openLaneList("对话");
    fireEvent.click(screen.getByRole("option", { name: /选此端点后手填模型名/ }));
    await waitFor(() => expect(comboText("对话")).toContain("B 网关"));

    // 模型名在手填框里补上。
    await openLaneList("对话");
    fireEvent.change(screen.getByLabelText("对话模型名"), { target: { value: "qwen3" } });
    fireEvent.click(screen.getByRole("button", { name: "使用" }));
    await waitFor(() => expect(comboText("对话")).toContain("B 网关/qwen3"));

    await waitFor(() => expect(saveButton().hasAttribute("disabled")).toBe(false));
    fireEvent.click(saveButton());
    await waitFor(() => expect(saveLlmRouting).toHaveBeenCalledTimes(1));
    const payload = saveLlmRouting.mock.calls[0][0];
    // 交出去是空 id：后端按地址认回/发号，界面不能自己编一个。
    expect(payload.endpoints[0].id).toBe("");
    expect(payload.lanes[0].endpoint_id).toBe("new-1");

    // 保存后重读，复合按钮指着后端发的 id，而不是继续显示「不使用」。
    await waitFor(() => expect(comboText("对话")).toContain("B 网关"));
  });

  it("端点没填地址时不能保存", async () => {
    mount();
    await waitFor(() => expect(screen.queryByTestId("endpoint-card-0")).not.toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "新建端点" }));
    await waitFor(() => expect(screen.queryByTestId("endpoint-card-1")).not.toBeNull());
    expect(screen.getByText("有端点未填接口地址。")).toBeTruthy();
    expect(saveButton().hasAttribute("disabled")).toBe(true);
  });

  it("绑了端点但模型名空着时不能保存", async () => {
    listEndpoints.mockResolvedValue(TWO);
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));

    // 状态路绑到没有模型清单的端点：只定端点、模型空着，保存被拦下。
    await openLaneList("状态");
    fireEvent.click(screen.getByRole("option", { name: /选此端点后手填模型名/ }));
    await waitFor(() =>
      expect(screen.getByText("有一路已绑定端点但未填模型名。")).toBeTruthy(),
    );
    expect(saveButton().hasAttribute("disabled")).toBe(true);
  });

  it("超时填成非法值时不能保存", async () => {
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));

    fireEvent.change(screen.getByLabelText("对话超时"), { target: { value: "abc" } });
    await waitFor(() => expect(screen.getByText("超时须为正整数（秒）。")).toBeTruthy());
    expect(saveButton().hasAttribute("disabled")).toBe(true);
  });
});

describe("连接与模型：点开列表选已存模型", () => {

  it("手填框不再挂 datalist（安卓 WebView 点三角没反应）", async () => {
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));
    await openLaneList("对话");
    expect(laneModelInput("对话").getAttribute("list")).toBeNull();
    expect(document.querySelector("datalist")).toBeNull();
  });

  it("点开列表按端点分组展示已存模型，选一项同时定下端点与模型", async () => {
    listEndpoints.mockResolvedValue(TWO);
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));
    expect(screen.queryByRole("listbox")).toBeNull();

    // 没绑端点的一路也能点开：选模型的同时把端点一起定下。
    await openLaneList("写入");
    expect(screen.getByRole("group", { name: "A 网关" })).toBeTruthy();
    expect(screen.getByRole("group", { name: "B 网关" })).toBeTruthy();
    expect(screen.getByRole("listbox", { name: "写入可选模型" }).textContent).toContain(
      "gpt-4.1-mini",
    );

    fireEvent.click(screen.getByRole("option", { name: "qwen3-coder" }));
    await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
    expect(comboText("写入")).toContain("B 网关/qwen3-coder");

    // 再点开，当前选中的一项带选中标记。
    await openLaneList("写入");
    expect(
      screen.getByRole("option", { name: "qwen3-coder" }).getAttribute("aria-selected"),
    ).toBe("true");
  });

  it("选中的模型随保存交出去", async () => {
    listEndpoints.mockResolvedValue(TWO);
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));

    await openLaneList("导演");
    fireEvent.click(screen.getByRole("option", { name: "gpt-4.1-mini" }));

    await waitFor(() => expect(saveButton().hasAttribute("disabled")).toBe(false));
    fireEvent.click(saveButton());
    await waitFor(() => expect(saveLlmRouting).toHaveBeenCalledTimes(1));
    expect(saveLlmRouting.mock.calls[0][0].lanes[2]).toEqual({
      lane: "director",
      endpoint_id: "ep1",
      model: "gpt-4.1-mini",
      timeout_secs: null,
      sampling: {
        temperature: null,
        top_p: null,
        max_tokens: null,
      },
    });
  });

  it("没有模型清单的端点可整条选中，模型名留给手填", async () => {
    listEndpoints.mockResolvedValue(TWO);
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));

    await openLaneList("状态");
    fireEvent.click(screen.getByRole("option", { name: /选此端点后手填模型名/ }));
    await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
    expect(comboText("状态")).toContain("C 本地");

    // 仍可手敲模型名。
    await openLaneList("状态");
    fireEvent.change(laneModelInput("状态"), { target: { value: "llama3" } });
    fireEvent.click(screen.getByRole("button", { name: "使用" }));
    await waitFor(() => expect(comboText("状态")).toContain("C 本地/llama3"));
  });

  it("还没有端点时按钮不可点", async () => {
    listEndpoints.mockResolvedValue([]);
    mount({ ...BASE, chat_endpoint: "", chat_model: "" });
    await waitFor(() => expect(screen.queryByTestId("endpoints-empty")).not.toBeNull());
    await waitFor(() =>
      expect(
        screen.getByLabelText("对话端点与模型").hasAttribute("disabled"),
      ).toBe(true),
    );
  });
});

describe("连接与模型：端点类型与立绘一路", () => {
  const MIXED = [
    ...CARDS,
    {
      id: "ep2",
      name: "本地 ComfyUI",
      base_url: "http://127.0.0.1:8188",
      api_key: "",
      models: ["sdxl.safetensors"],
      kind: "comfyui",
    },
    {
      id: "ep3",
      name: "Forge",
      base_url: "http://127.0.0.1:7860",
      api_key: "",
      models: [],
      kind: "sdwebui",
    },
  ];

  it("文字各路只列 OpenAI 兼容端点，立绘一路三种都列", async () => {
    listEndpoints.mockResolvedValue(MIXED);
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));
    // 文字路的弹层里没有 ComfyUI/SD 端点。
    await openLaneList("对话");
    expect(screen.queryByRole("group", { name: "本地 ComfyUI" })).toBeNull();
    fireEvent.click(screen.getByRole("option", { name: "gpt-4.1" }));
    await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
    // 立绘路三种端点都列。
    await openLaneList("立绘");
    expect(screen.getByRole("group", { name: "A 网关" })).toBeTruthy();
    expect(screen.getByRole("group", { name: "本地 ComfyUI" })).toBeTruthy();
    expect(screen.getByRole("group", { name: "Forge" })).toBeTruthy();
    fireEvent.click(screen.getByRole("option", { name: "sdxl.safetensors" }));
    await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
    // 收起的卡片也写明类型。
    await expandAll();
    expect((screen.getByLabelText("端点 2 类型") as HTMLSelectElement).value).toBe("comfyui");
  });

  it("端点卡片窄屏名称与类型一行、地址独占一行，lg 起三项一行", async () => {
    mount();
    await expandAll();
    const row = screen.getByLabelText("端点 1 类型").closest(".grid") as HTMLElement;
    const classes = row.className.split(/\s+/);
    expect(classes).toContain("grid-cols-2");
    expect(classes).toContain("lg:grid-cols-[10rem_8.5rem_minmax(0,1fr)]");
    const url = screen.getByLabelText("端点 1 接口地址").parentElement as HTMLElement;
    expect(url.className).toContain("col-span-2");
    expect(url.className).toContain("lg:col-span-1");
  });

  it("盘上的立绘地址对回 ComfyUI 端点，模型可留空也能保存", async () => {
    listEndpoints.mockResolvedValue(MIXED);
    mount({ ...BASE, portrait_endpoint: "http://127.0.0.1:8188/", portrait_model: "" });
    await waitFor(() => expect(comboText("立绘")).toContain("本地 ComfyUI"));

    fireEvent.change(screen.getByLabelText("立绘超时"), { target: { value: "300" } });
    await waitFor(() => expect(saveButton().hasAttribute("disabled")).toBe(false));
    expect(screen.queryByText("有一路已绑定端点但未填模型名。")).toBeNull();
    fireEvent.click(saveButton());
    await waitFor(() => expect(saveLlmRouting).toHaveBeenCalledTimes(1));
    const payload = saveLlmRouting.mock.calls[0][0];
    expect(payload.lanes[5]).toEqual({
      lane: "portrait",
      endpoint_id: "ep2",
      model: "",
      timeout_secs: 300,
      sampling: undefined,
    });
    expect(payload.endpoints.map((e: { kind: string }) => e.kind)).toEqual([
      "openai",
      "comfyui",
      "sdwebui",
    ]);
  });

  it("立绘绑到 OpenAI 兼容端点时模型名必填", async () => {
    listEndpoints.mockResolvedValue(MIXED);
    mount();
    await waitFor(() => expect(comboText("立绘")).toContain("不使用"));
    // A 网关有模型清单，但立绘可以先只绑端点：模型空着，保存被拦下。
    await openLaneList("立绘");
    fireEvent.click(
      within(screen.getByRole("group", { name: "A 网关" })).getByRole("option", {
        name: "绑此端点，模型以后再选",
      }),
    );
    await waitFor(() =>
      expect(screen.getByText("有一路已绑定端点但未填模型名。")).toBeTruthy(),
    );
    expect(saveButton().hasAttribute("disabled")).toBe(true);
  });

  it("把端点改成 ComfyUI：绑着它的文字各路回到「不使用」，模型清单清空", async () => {
    mount();
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));
    await expandAll();
    fireEvent.change(screen.getByLabelText("端点 1 类型"), { target: { value: "comfyui" } });
    await waitFor(() => expect(comboText("对话")).toContain("不使用"));
    expect(screen.queryByText("gpt-4.1、gpt-4.1-mini")).toBeNull();
    expect((screen.getByLabelText("端点 1 接口地址") as HTMLInputElement).placeholder).toBe(
      "http://127.0.0.1:8188",
    );
    // 立绘一路仍可选它（清单已清空，只剩「选此端点后手填」一项）。
    await openLaneList("立绘");
    expect(screen.getByRole("group", { name: "A 网关" })).toBeTruthy();
    expect(screen.queryByRole("option", { name: "gpt-4.1" })).toBeNull();
    // A 网关组排第一（cards 顺序），它的手填项在 Forge 之前。
    fireEvent.click(
      screen.getAllByRole("option", { name: /选此端点后手填模型名/ })[0],
    );
  });

  it("获取模型列表按端点类型探测", async () => {
    listEndpoints.mockResolvedValue(MIXED);
    probeEndpointModels.mockResolvedValue(["anything-v5.safetensors [7f96a1a9ca]"]);
    mount();
    await expandAll();
    fireEvent.click(within(screen.getByTestId("endpoint-card-2")).getByRole("button", { name: "获取模型列表" }));
    await waitFor(() =>
      expect(probeEndpointModels).toHaveBeenCalledWith(
        "http://127.0.0.1:7860", "ep3", "", "sdwebui", "call-test", undefined,
      ),
    );
  });

  it("设置重读且没有未保存的编辑时，各路按新设置重新对端点", async () => {
    listEndpoints.mockResolvedValue(MIXED);
    const view = mount();
    await waitFor(() => expect(comboText("立绘")).toContain("不使用"));
    // 「角色与立绘」页单独存了立绘一路，设置随之重读。
    view.rerender(
      <EndpointsSection
        settings={{ ...BASE, portrait_endpoint: "http://127.0.0.1:7860" } as never}
        onSaved={() => {}}
      />,
    );
    await waitFor(() => expect(comboText("立绘")).toContain("Forge"));
  });
});

describe("连接与模型：导演的决策模型", () => {
  const openDetails = (name: string) => {
    const details = screen.getByRole("group", { name }) as HTMLDetailsElement;
    details.open = true;
    fireEvent(details, new Event("toggle"));
  };

  it("导演路接口类型=决策模型时，列表走决策清单，手填是主入口", async () => {
    listEndpoints.mockResolvedValue(TWO);
    probeEndpointModels.mockResolvedValue(["typesafe/jev-1.13"]);
    mount({ ...BASE, director_api_kind: "decision" });
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));

    await openLaneList("导演");
    // 手填区在最上面：决策模型不走对话清单，扫不到就直接填。
    expect(
      screen.getByText("决策模型不走对话模型清单；扫不到就直接填模型名。"),
    ).toBeTruthy();

    // 展开端点分组触发决策清单探测（modality=decision），列出的是决策模型。
    openDetails("A 网关");
    const decisionOption = await within(
      screen.getByRole("group", { name: "A 网关" }),
    ).findByRole("option", { name: "typesafe/jev-1.13" });
    expect(decisionOption).toBeTruthy();
    expect(within(screen.getByRole("group", { name: "A 网关" })).queryByRole("option", { name: "gpt-4.1" })).toBeNull();
    expect(probeEndpointModels).toHaveBeenCalledWith(
      "https://a.example/v1",
      "ep1",
      "",
      "openai",
      undefined,
      "decision",
    );

    // 从决策清单选一条：端点与模型同时定下。
    fireEvent.click(decisionOption);
    await waitFor(() => expect(comboText("导演")).toContain("A 网关/typesafe/jev-1.13"));

    // 手填换一条：当前端点已在，「使用」按当前端点交出去。
    await openLaneList("导演");
    fireEvent.change(screen.getByLabelText("导演模型名"), {
      target: { value: "liquid/d1.2" },
    });
    fireEvent.click(screen.getByRole("button", { name: "使用" }));
    await waitFor(() => expect(comboText("导演")).toContain("A 网关/liquid/d1.2"));
  });

  it("对话路不受影响：接口类型只改变导演一路", async () => {
    listEndpoints.mockResolvedValue(TWO);
    mount({ ...BASE, director_api_kind: "decision" });
    await waitFor(() => expect(comboText("对话")).toContain("A 网关"));

    await openLaneList("对话");
    // 对话路仍是普通模型清单，没有决策模式的提示词。
    expect(
      screen.queryByText("决策模型不走对话模型清单；扫不到就直接填模型名。"),
    ).toBeNull();
    expect(screen.getByRole("option", { name: "gpt-4.1" })).toBeTruthy();
  });
});

describe("连接与模型：测试连接与导演用", () => {
  it("绑了端点的一路可以测试连接，结论显示在路名一行；没绑的一路按钮不可用", async () => {
    tryLane.mockResolvedValue({ summary: "连接正常，模型可正常调用。", millis: 820 });
    mount();
    const chatTry = await screen.findByTestId("routing-chat-try");
    expect((screen.getByTestId("routing-write-try") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(chatTry);
    await waitFor(() => expect(tryLane).toHaveBeenCalledWith("chat", undefined));
    expect((await screen.findByTestId("routing-chat-try-result")).textContent).toBe("连接正常，模型可正常调用。（0.8 秒）");
  });

  it("失败的原因原样显示", async () => {
    tryLane.mockRejectedValue("请求失败：限流（HTTP 429）");
    mount();
    fireEvent.click(await screen.findByTestId("routing-chat-try"));
    await waitFor(() => expect(screen.getByTestId("routing-chat-try-result").textContent).toContain("限流（HTTP 429）"));
  });

  it("导演一行切到决策模型就保存这一项", async () => {
    mount();
    const select = await screen.findByTestId("routing-director-kind");
    fireEvent.change(select, { target: { value: "decision" } });
    await waitFor(() => expect(saveSettings).toHaveBeenCalledTimes(1));
    expect((saveSettings.mock.calls[0][0] as { director_api_kind: string }).director_api_kind).toBe("decision");
  });
});
