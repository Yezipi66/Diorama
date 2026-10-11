import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act, fireEvent, waitFor } from "@testing-library/react";
import { CharacterStatusEditor } from "./CharacterStatusEditor";
import { invoke } from "@tauri-apps/api/core";

// Mock Tauri invoke
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);

describe("CharacterStatusEditor", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("renders position and health fields", () => {
    render(<CharacterStatusEditor characterId="char-001" />);
    expect(screen.getByPlaceholderText("realm")).toBeDefined();
    expect(screen.getByPlaceholderText("zone")).toBeDefined();
    expect(screen.getByPlaceholderText("scene")).toBeDefined();
    expect(screen.getByText("保存位置")).toBeDefined();
    expect(screen.getByText("保存状态")).toBeDefined();
  });

  it("pre-fills position fields from initialLocation", () => {
    render(
      <CharacterStatusEditor
        characterId="char-001"
        initialLocation="长安/酒馆/大厅"
      />
    );
    const realmInput = screen.getByPlaceholderText("realm") as HTMLInputElement;
    const zoneInput = screen.getByPlaceholderText("zone") as HTMLInputElement;
    const sceneInput = screen.getByPlaceholderText("scene") as HTMLInputElement;
    expect(realmInput.value).toBe("长安");
    expect(zoneInput.value).toBe("酒馆");
    expect(sceneInput.value).toBe("大厅");
  });

  it("shows error when position fields are incomplete", async () => {
    render(<CharacterStatusEditor characterId="char-001" />);
    await act(async () => {
      fireEvent.click(screen.getByText("保存位置"));
    });
    expect(screen.getByText(/位置不完整/)).toBeDefined();
  });

  it("calls update_character_position with correct args", async () => {
    render(
      <CharacterStatusEditor
        characterId="char-001"
        initialLocation="长安/酒馆/大厅"
      />
    );
    // Modify one field
    const realmInput = screen.getByPlaceholderText("realm") as HTMLInputElement;
    await act(async () => {
      fireEvent.change(realmInput, { target: { value: "洛阳" } });
    });
    await act(async () => {
      fireEvent.click(screen.getByText("保存位置"));
    });
    expect(mockedInvoke).toHaveBeenCalledWith("update_character_position", {
      characterId: "char-001",
      realm: "洛阳",
      zone: "酒馆",
      scene: "大厅",
    });
  });

  it("shows success message after position save", async () => {
    mockedInvoke.mockResolvedValue(undefined);
    render(
      <CharacterStatusEditor
        characterId="char-001"
        initialLocation="长安/酒馆/大厅"
      />
    );
    await act(async () => {
      fireEvent.click(screen.getByText("保存位置"));
    });
    await waitFor(() => {
      expect(screen.getByText("已保存。")).toBeDefined();
    });
  });

  it("shows error when update_character_position fails (StateLlm race)", async () => {
    mockedInvoke.mockRejectedValue(
      "有 StateLlm 后台任务正在运行，请等待完成后再修改位置"
    );
    render(
      <CharacterStatusEditor
        characterId="char-001"
        initialLocation="长安/酒馆/大厅"
      />
    );
    await act(async () => {
      fireEvent.click(screen.getByText("保存位置"));
    });
    await waitFor(() => {
      expect(screen.getByText(/StateLlm/)).toBeDefined();
    });
  });

  it("calls update_character_health with correct args", async () => {
    mockedInvoke.mockResolvedValue(undefined);
    render(
      <CharacterStatusEditor characterId="char-001" initialHealth="受伤" />
    );
    const healthSelect = screen.getByDisplayValue("受伤") as HTMLSelectElement;
    await act(async () => {
      fireEvent.change(healthSelect, { target: { value: "正常" } });
    });
    await act(async () => {
      fireEvent.click(screen.getByText("保存状态"));
    });
    expect(mockedInvoke).toHaveBeenCalledWith("update_character_health", {
      characterId: "char-001",
      health: "正常",
    });
  });

  it("shows error when update_character_health fails (StateLlm race)", async () => {
    mockedInvoke.mockRejectedValue(
      "有 StateLlm 后台任务正在运行，请等待完成后再修改健康状态"
    );
    render(<CharacterStatusEditor characterId="char-001" />);
    await act(async () => {
      fireEvent.click(screen.getByText("保存状态"));
    });
    await waitFor(() => {
      expect(screen.getByText(/StateLlm/)).toBeDefined();
    });
  });

  it("pre-fills health from initialHealth", () => {
    render(
      <CharacterStatusEditor characterId="char-001" initialHealth="沉睡" />
    );
    const select = screen.getByDisplayValue("沉睡") as HTMLSelectElement;
    expect(select.value).toBe("沉睡");
  });

  it("calls onUpdated callback after successful position save", async () => {
    mockedInvoke.mockResolvedValue(undefined);
    const onUpdated = vi.fn();
    render(
      <CharacterStatusEditor
        characterId="char-001"
        initialLocation="长安/酒馆/大厅"
        onUpdated={onUpdated}
      />
    );
    await act(async () => {
      fireEvent.click(screen.getByText("保存位置"));
    });
    await waitFor(() => {
      expect(onUpdated).toHaveBeenCalledTimes(1);
    });
  });

  it("calls onUpdated callback after successful health save", async () => {
    mockedInvoke.mockResolvedValue(undefined);
    const onUpdated = vi.fn();
    render(
      <CharacterStatusEditor characterId="char-001" onUpdated={onUpdated} />
    );
    await act(async () => {
      fireEvent.click(screen.getByText("保存状态"));
    });
    await waitFor(() => {
      expect(onUpdated).toHaveBeenCalledTimes(1);
    });
  });

  it("disables buttons while saving", async () => {
    let resolvePromise: (value: unknown) => void;
    mockedInvoke.mockImplementation(
      () =>
        new Promise((resolve) => {
          resolvePromise = resolve;
        })
    );
    render(
      <CharacterStatusEditor
        characterId="char-001"
        initialLocation="长安/酒馆/大厅"
      />
    );
    await act(async () => {
      fireEvent.click(screen.getByText("保存位置"));
    });
    // Buttons should be disabled during save
    expect((screen.getByText("保存位置") as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByText("保存状态") as HTMLButtonElement).disabled).toBe(true);
    // Resolve to clean up
    resolvePromise!(undefined);
  });

  it("renders with default health when no initialHealth provided", () => {
    render(<CharacterStatusEditor characterId="char-001" />);
    const select = screen.getByDisplayValue("正常") as HTMLSelectElement;
    expect(select.value).toBe("正常");
  });

  it("handles initialLocation with detail segment", () => {
    render(
      <CharacterStatusEditor
        characterId="char-001"
        initialLocation="长安/酒馆/大厅/窗边"
      />
    );
    const realmInput = screen.getByPlaceholderText("realm") as HTMLInputElement;
    const zoneInput = screen.getByPlaceholderText("zone") as HTMLInputElement;
    const sceneInput = screen.getByPlaceholderText("scene") as HTMLInputElement;
    expect(realmInput.value).toBe("长安");
    expect(zoneInput.value).toBe("酒馆");
    expect(sceneInput.value).toBe("大厅");
  });
});
