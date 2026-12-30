import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { SemanticModelStatus } from "../api";
import { SemanticModelSection } from "./SemanticModelSection";
import { SettingsDialog } from "./SettingsDialog";

type ProgressHandler = (event: { payload: { downloaded: number; total: number } }) => void;

const { getSemanticModelStatus, getSemanticDownloadState, downloadSemanticModel, deleteSemanticModel, progressHandlers, isAndroid } =
  vi.hoisted(() => ({
    getSemanticModelStatus: vi.fn(),
    getSemanticDownloadState: vi.fn(),
    downloadSemanticModel: vi.fn(),
    deleteSemanticModel: vi.fn(),
    progressHandlers: [] as ProgressHandler[],
    isAndroid: { value: false },
  }));

// 设置页按平台能力决定是否**生成**实验性功能节点；这里让测试能控制平台。
vi.mock("../layout/windowApi", () => ({
  isAndroidPlatform: () => isAndroid.value,
}));

// SettingsDialog 整页渲染还要这几路；缺一路它会在读取设置时抛错，新页根本出不来。
vi.mock("../api", () => ({
  getSemanticModelStatus: () => getSemanticModelStatus(),
  getSemanticDownloadState: () => getSemanticDownloadState(),
  downloadSemanticModel: (variant: "cpu" | "gpu", source?: string) => downloadSemanticModel(variant, source),
  deleteSemanticModel: () => deleteSemanticModel(),
  getSettings: () =>
    Promise.resolve({
      chat_api_key: "",
      write_api_key: "",
      director_api_key: "",
      state_api_key: "",
      card_api_key: "",
      history_window: 20,
      history_records_per_turn: 10,
      delete_memories_with_session: false,
    }),
  listPromptTemplates: () => Promise.resolve([]),
  getStartupInfo: () =>
    Promise.resolve({
      cards_dir: "/cards",
      store: "/memory.db",
      config_dir: "/config",
      user_cards: [],
      characters: [],
    }),
  saveSettings: () => Promise.resolve(),
  clearApiKey: () => Promise.resolve(),
  // 「连接与模型」页读端点清单；这里给一条，让卡片上的标签也进文案自检。
  listEndpoints: () =>
    Promise.resolve([
      {
        id: "ep1",
        name: "A 网关",
        base_url: "https://a.example/v1",
        api_key: "••••••••",
        models: ["gpt-4.1", "gpt-4.1-mini"],
      },
    ]),
  saveLlmRouting: () => Promise.resolve(),
  probeEndpointModels: () => Promise.resolve([]),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: (event: string, handler: ProgressHandler) => {
    if (event !== "semantic-model-progress") return Promise.resolve(() => {});
    progressHandlers.push(handler);
    return Promise.resolve(() => {
      const index = progressHandlers.indexOf(handler);
      if (index >= 0) progressHandlers.splice(index, 1);
    });
  },
}));

function makeStatus(overrides: Partial<SemanticModelStatus> = {}): SemanticModelStatus {
  return {
    platform: "desktop",
    supported: true,
    active: false,
    model: { installed: false, path: null, files: ["model.onnx"], bytes: 0 },
    runtime: { installed: false, variant: null, path: null, bytes: 0 },
    ...overrides,
  };
}

const INSTALLED = makeStatus({
  active: true,
  model: { installed: true, path: "/cache/models/bge-small-zh-v1.5", files: [], bytes: 1024 },
  runtime: { installed: true, variant: "cpu", path: "/cache/models/onnxruntime", bytes: 512 },
});

beforeEach(() => {
  isAndroid.value = false;
  getSemanticModelStatus.mockReset();
  // 没有下载在跑（null）：有下载在跑的恢复，单独的用例里再改。
  getSemanticDownloadState.mockReset();
  getSemanticDownloadState.mockResolvedValue(null);
  downloadSemanticModel.mockReset();
  deleteSemanticModel.mockReset();
  progressHandlers.length = 0;
  getSemanticModelStatus.mockResolvedValue(makeStatus());
  downloadSemanticModel.mockResolvedValue(undefined);
  deleteSemanticModel.mockResolvedValue(undefined);
});

describe(
  "语义召回模型区块",
  { timeout: 15_000 },
  () => {
  it("安卓端选装：没有 CPU/GPU 变体选择，可选国内镜像", async () => {
    getSemanticModelStatus.mockResolvedValue(makeStatus({ platform: "android" }));
    render(<SemanticModelSection />);
    expect(await screen.findByTestId("semantic-download")).toBeTruthy();
    expect(screen.queryByTestId("semantic-variant-cpu")).toBeNull();
    expect(screen.getByText(/阿里云 Maven/)).toBeTruthy();
    fireEvent.click(screen.getByTestId("semantic-source-mirror"));
    fireEvent.click(screen.getByTestId("semantic-download"));
    await waitFor(() => expect(downloadSemanticModel).toHaveBeenCalledWith("cpu", "hf-mirror"));
  });

  it("平台不支持时只显示说明", async () => {
    getSemanticModelStatus.mockResolvedValue(makeStatus({ supported: false }));
    render(<SemanticModelSection />);
    expect(await screen.findByTestId("semantic-unsupported")).toBeTruthy();
    expect(screen.queryByTestId("semantic-download")).toBeNull();
  });

  it("未安装时显示下载按钮、来源与 CPU/GPU 变体选择", async () => {
    render(<SemanticModelSection />);
    expect(await screen.findByTestId("semantic-download")).toBeTruthy();
    expect((screen.getByTestId("semantic-variant-cpu") as HTMLInputElement).checked).toBe(true);
    expect((screen.getByTestId("semantic-variant-gpu") as HTMLInputElement).checked).toBe(false);
    expect(screen.getByText(/来源：bge-small-zh-v1.5/)).toBeTruthy();
    expect((screen.getByTestId("semantic-source-hf") as HTMLInputElement).checked).toBe(true);
    expect(screen.getByText(/体积：/)).toBeTruthy();
  });

  it("下载中显示进度百分比", async () => {
    // 让下载 promise 保持挂起：否则它立刻完成，界面在断言前已回到未安装态。
    let finishDownload!: () => void;
    downloadSemanticModel.mockImplementation(() => {
      for (const handler of [...progressHandlers]) {
        handler({ payload: { downloaded: 50, total: 100 } });
      }
      return new Promise<void>((resolve) => {
        finishDownload = resolve;
      });
    });
    render(<SemanticModelSection />);
    fireEvent.click(await screen.findByTestId("semantic-download"));
    const bar = await screen.findByTestId("semantic-progress");
    expect(bar.getAttribute("aria-valuenow")).toBe("50");
    expect(screen.getByTestId("semantic-progress-text").textContent).toContain("50%");
    expect(screen.queryByTestId("semantic-download")).toBeNull();
    finishDownload();
    await waitFor(() => expect(downloadSemanticModel).toHaveBeenCalledWith("cpu", "hf"));
  });

  it("切出去再回来：进行中的下载从后端恢复，不等下一次事件", async () => {
    // 挂载时后端报告还有一场下载在跑：进度条直接按上报的数字恢复。
    getSemanticDownloadState.mockResolvedValue({ variant: "cpu", downloaded: 50, total: 100 });
    render(<SemanticModelSection />);
    expect(await screen.findByTestId("semantic-progress")).toBeTruthy();
    expect(screen.getByTestId("semantic-progress-text").textContent).toContain("50%");
    expect(screen.queryByTestId("semantic-download")).toBeNull();
  });

  it("已有下载在跑时再点下载，给出后端的具体原因", async () => {
    downloadSemanticModel.mockRejectedValue("已有下载在进行中，等它结束再试。");
    render(<SemanticModelSection />);
    fireEvent.click(await screen.findByTestId("semantic-download"));
    expect(await screen.findByText(/已有下载在进行中/)).toBeTruthy();
  });

  it("已安装但当前未启用时照实显示未启用", async () => {
    getSemanticModelStatus.mockResolvedValue({ ...INSTALLED, active: false });
    render(<SemanticModelSection />);
    const label = await screen.findByTestId("semantic-active");
    expect(label.textContent).toContain("重启应用后启用");
    expect(label.textContent).toContain("已安装");
    expect(label.textContent).not.toContain("当前已启用");
  });

  it("已安装且当前启用时显示已启用与运行时版本", async () => {
    getSemanticModelStatus.mockResolvedValue(INSTALLED);
    render(<SemanticModelSection />);
    const label = await screen.findByTestId("semantic-active");
    expect(label.textContent).toContain("当前已启用");
    expect(screen.getByText(/运行时：CPU 版/)).toBeTruthy();
    expect(screen.getByText(/版本：bge-small-zh-v1.5/)).toBeTruthy();
  });

  it("删除按钮先给出后果说明，确认后调用删除命令", async () => {
    getSemanticModelStatus.mockResolvedValue(INSTALLED);
    render(<SemanticModelSection />);
    fireEvent.click(await screen.findByTestId("semantic-delete"));
    expect(screen.getByTestId("semantic-delete-warning").textContent).toContain("从本机清除");
    fireEvent.click(screen.getByTestId("semantic-confirm-delete"));
    await waitFor(() => expect(deleteSemanticModel).toHaveBeenCalledTimes(1));
  });

  it("设置页导航能进入语义召回模型（进阶组顶级项）", async () => {
    render(<SettingsDialog open onOpenChange={() => {}} />);
    await screen.findByRole("button", { name: "连接与模型" });
    fireEvent.click(screen.getByRole("button", { name: "语义召回模型" }));
    const page = screen.getByTestId("settings-page-semantic-model");
    expect(page.hasAttribute("hidden")).toBe(false);
    expect(await within(page).findByTestId("semantic-model-section")).toBeTruthy();
  });
});

describe("语义召回导航在各平台都生成", () => {
  it("桌面端生成「语义召回模型」项", async () => {
    render(<SettingsDialog open onOpenChange={() => {}} />);
    expect(await screen.findByRole("button", { name: "语义召回模型" })).toBeTruthy();
    expect(screen.getByTestId("settings-page-semantic-model")).toBeTruthy();
  });

  it("安卓端同样生成该项，其余设置页照常可用", async () => {
    isAndroid.value = true;
    render(<SettingsDialog open onOpenChange={() => {}} />);
    expect(await screen.findByRole("button", { name: "语义召回模型" })).toBeTruthy();
    expect(screen.getByTestId("settings-page-semantic-model")).toBeTruthy();
    expect(screen.getByRole("button", { name: "连接与模型" })).toBeTruthy();
    expect(screen.getByTestId("settings-page-overview")).toBeTruthy();
  });
});
