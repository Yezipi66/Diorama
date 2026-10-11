import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, act, fireEvent, waitFor } from "@testing-library/react";
import { CharacterCardPage } from "./CharacterCardPage";
import { invoke } from "@tauri-apps/api/core";

// Mock Tauri invoke
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

// Mock child components to isolate the page under test
vi.mock("./PortraitPanel", () => ({
  PortraitPanel: () => <div data-testid="portrait-panel" />,
}));
vi.mock("./CardFieldRow", () => ({
  CardFieldRow: () => <div data-testid="card-field-row" />,
}));
vi.mock("./VersionChain", () => ({
  VersionChain: () => <div data-testid="version-chain" />,
}));
vi.mock("./SkinPanel", () => ({
  SkinPanel: () => <div data-testid="skin-panel" />,
}));
vi.mock("./DivergenceBadge", () => ({
  DivergenceBadge: () => <div data-testid="divergence-badge" />,
}));

// Mock portrait module
vi.mock("./portrait", () => ({
  loadPortrait: vi.fn(() => null),
  loadPortraitFromCards: vi.fn(() => Promise.resolve(null)),
  clearPortrait: vi.fn(),
  savePortrait: vi.fn(() => null),
}));

// Mock skin module
vi.mock("./skin", () => ({
  loadSkin: vi.fn(() => ({
    backdropSource: "none",
    frameRadius: 8,
    accent: "#8b5cf6",
  })),
  saveSkin: vi.fn(),
  skinVars: vi.fn(() => ({})),
}));

// Mock useDivergence hook
vi.mock("./useDivergence", () => ({
  useDivergenceCounts: vi.fn(() => ({
    emotional_state: { count: 0, threshold: 5 },
    relationship_state: { count: 0, threshold: 5 },
  })),
}));

const mockedInvoke = vi.mocked(invoke);

const defaultCard = {
  schema_version: "1.0",
  character_id: "char-001",
  core: {
    name: "Test Character",
    species: "Human",
    age: "25",
    gender: "Female",
    occupation: "Engineer",
    personality: "Curious",
    background: "A test character",
    appearance: "Tall",
    skills: "Coding",
  },
  fields: {},
};

describe("CharacterCardPage", () => {
  beforeEach(() => {
    vi.clearAllMocks();

    // Default invoke mock: return card data for get_character_card
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_character_card") return Promise.resolve(defaultCard);
      if (cmd === "get_role_world") return Promise.resolve(null);
      if (cmd === "get_divergence_counts") return Promise.resolve({});
      if (cmd === "get_card_history") return Promise.resolve([]);
      return Promise.resolve(null);
    });
  });

  it("renders the character card page", async () => {
    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await waitFor(() => {
      expect(screen.getAllByText("Test Character").length).toBeGreaterThan(0);
    });
  });

  it("shows export button", async () => {
    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(screen.getByText("导出 .char")).toBeDefined();
  });

  it("shows import button", async () => {
    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(screen.getByText("导入 .char")).toBeDefined();
  });

  it("calls save_file_dialog and export_character_char when export button is clicked", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_character_card") return Promise.resolve(defaultCard);
      if (cmd === "get_role_world") return Promise.resolve(null);
      if (cmd === "get_divergence_counts") return Promise.resolve({});
      if (cmd === "get_card_history") return Promise.resolve([]);
      if (cmd === "save_file_dialog") return Promise.resolve("/tmp/export.char");
      if (cmd === "export_character_char")
        return Promise.resolve({
          character_id: "char-001",
          message: "导出成功",
          path: "/tmp/export.char",
          versions: 1,
          baseline_version: 1,
          name: "Test Character",
        });
      return Promise.resolve(null);
    });

    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    const exportBtn = screen.getByText("导出 .char");
    await act(async () => {
      fireEvent.click(exportBtn);
    });

    expect(mockedInvoke).toHaveBeenCalledWith("save_file_dialog");
    expect(mockedInvoke).toHaveBeenCalledWith("export_character_char", {
      characterId: "char-001",
      outPath: "/tmp/export.char",
    });
  });

  it("shows export result message after successful export", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_character_card") return Promise.resolve(defaultCard);
      if (cmd === "get_role_world") return Promise.resolve(null);
      if (cmd === "get_divergence_counts") return Promise.resolve({});
      if (cmd === "get_card_history") return Promise.resolve([]);
      if (cmd === "save_file_dialog") return Promise.resolve("/tmp/export.char");
      if (cmd === "export_character_char")
        return Promise.resolve({
          character_id: "char-001",
          message: "导出成功",
          path: "/tmp/export.char",
          versions: 1,
          baseline_version: 1,
          name: "Test Character",
        });
      return Promise.resolve(null);
    });

    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    const exportBtn = screen.getByText("导出 .char");
    await act(async () => {
      fireEvent.click(exportBtn);
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(screen.getByText("导出成功")).toBeDefined();
  });

  it("calls open_file_dialog and import_character_char when import button is clicked", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_character_card") return Promise.resolve(defaultCard);
      if (cmd === "get_role_world") return Promise.resolve(null);
      if (cmd === "get_divergence_counts") return Promise.resolve({});
      if (cmd === "get_card_history") return Promise.resolve([]);
      if (cmd === "open_file_dialog") return Promise.resolve("/tmp/import.char");
      if (cmd === "import_character_char")
        return Promise.resolve({
          character_id: "char-002",
          message: "导入成功",
          path: "/tmp/import.char",
          versions: 1,
          baseline_version: 1,
          name: "Imported Character",
        });
      return Promise.resolve(null);
    });

    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    const importBtn = screen.getByText("导入 .char");
    await act(async () => {
      fireEvent.click(importBtn);
    });

    expect(mockedInvoke).toHaveBeenCalledWith("open_file_dialog");
    expect(mockedInvoke).toHaveBeenCalledWith("import_character_char", {
      path: "/tmp/import.char",
    });
  });

  it("shows import result message after successful import", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_character_card") return Promise.resolve(defaultCard);
      if (cmd === "get_role_world") return Promise.resolve(null);
      if (cmd === "get_divergence_counts") return Promise.resolve({});
      if (cmd === "get_card_history") return Promise.resolve([]);
      if (cmd === "open_file_dialog") return Promise.resolve("/tmp/import.char");
      if (cmd === "import_character_char")
        return Promise.resolve({
          character_id: "char-002",
          message: "导入成功",
          path: "/tmp/import.char",
          versions: 1,
          baseline_version: 1,
          name: "Imported Character",
        });
      return Promise.resolve(null);
    });

    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    const importBtn = screen.getByText("导入 .char");
    await act(async () => {
      fireEvent.click(importBtn);
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(screen.getByText("导入成功")).toBeDefined();
  });

  it("calls onImportSuccess callback after successful import", async () => {
    const onImportSuccess = vi.fn();
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_character_card") return Promise.resolve(defaultCard);
      if (cmd === "get_role_world") return Promise.resolve(null);
      if (cmd === "get_divergence_counts") return Promise.resolve({});
      if (cmd === "get_card_history") return Promise.resolve([]);
      if (cmd === "open_file_dialog") return Promise.resolve("/tmp/import.char");
      if (cmd === "import_character_char")
        return Promise.resolve({
          character_id: "char-002",
          message: "导入成功",
          path: "/tmp/import.char",
          versions: 1,
          baseline_version: 1,
          name: "Imported Character",
        });
      return Promise.resolve(null);
    });

    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
        onImportSuccess={onImportSuccess}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    const importBtn = screen.getByText("导入 .char");
    await act(async () => {
      fireEvent.click(importBtn);
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(onImportSuccess).toHaveBeenCalledWith("Imported Character");
  });

  it("does not call export_character_char when save_file_dialog returns null", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_character_card") return Promise.resolve(defaultCard);
      if (cmd === "get_role_world") return Promise.resolve(null);
      if (cmd === "get_divergence_counts") return Promise.resolve({});
      if (cmd === "get_card_history") return Promise.resolve([]);
      if (cmd === "save_file_dialog") return Promise.resolve(null);
      return Promise.resolve(null);
    });

    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    const exportBtn = screen.getByText("导出 .char");
    await act(async () => {
      fireEvent.click(exportBtn);
    });

    expect(mockedInvoke).toHaveBeenCalledWith("save_file_dialog");
    expect(mockedInvoke).not.toHaveBeenCalledWith(
      "export_character_char",
      expect.anything()
    );
  });

  it("does not call import_character_char when open_file_dialog returns null", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_character_card") return Promise.resolve(defaultCard);
      if (cmd === "get_role_world") return Promise.resolve(null);
      if (cmd === "get_divergence_counts") return Promise.resolve({});
      if (cmd === "get_card_history") return Promise.resolve([]);
      if (cmd === "open_file_dialog") return Promise.resolve(null);
      return Promise.resolve(null);
    });

    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    const importBtn = screen.getByText("导入 .char");
    await act(async () => {
      fireEvent.click(importBtn);
    });

    expect(mockedInvoke).toHaveBeenCalledWith("open_file_dialog");
    expect(mockedInvoke).not.toHaveBeenCalledWith(
      "import_character_char",
      expect.anything()
    );
  });

  it("shows error message when export fails", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_character_card") return Promise.resolve(defaultCard);
      if (cmd === "get_role_world") return Promise.resolve(null);
      if (cmd === "get_divergence_counts") return Promise.resolve({});
      if (cmd === "get_card_history") return Promise.resolve([]);
      if (cmd === "save_file_dialog") return Promise.resolve("/tmp/export.char");
      if (cmd === "export_character_char")
        return Promise.reject(new Error("Export failed"));
      return Promise.resolve(null);
    });

    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    const exportBtn = screen.getByText("导出 .char");
    await act(async () => {
      fireEvent.click(exportBtn);
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(screen.getByText(/Export failed/)).toBeDefined();
  });

  it("shows error message when import fails", async () => {
    mockedInvoke.mockImplementation((cmd: string) => {
      if (cmd === "get_character_card") return Promise.resolve(defaultCard);
      if (cmd === "get_role_world") return Promise.resolve(null);
      if (cmd === "get_divergence_counts") return Promise.resolve({});
      if (cmd === "get_card_history") return Promise.resolve([]);
      if (cmd === "open_file_dialog") return Promise.resolve("/tmp/import.char");
      if (cmd === "import_character_char")
        return Promise.reject(new Error("Import failed"));
      return Promise.resolve(null);
    });

    render(
      <CharacterCardPage
        characterId="char-001"
        cardsDir="/tmp/cards"
        runtime={null}
        onClose={() => {}}
      />
    );
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    const importBtn = screen.getByText("导入 .char");
    await act(async () => {
      fireEvent.click(importBtn);
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });

    expect(screen.getByText(/Import failed/)).toBeDefined();
  });
});
