/**
 * 角色包管理页 —— 角色的导入 / 导出统一管理（都是批量口）。
 *
 * 角色导入：选文件夹 → 列出其中所有 .char 包（角色名 / 版本数 / 大小 / 读不出的原因）
 *      → 勾选 → 批量导入 → 逐文件回执（正常 / 同名并存 / 被拒原因）。
 * 角色导出：勾选角色 → 选输出目录 → 批量导出 → 逐角色回执（写到了哪 / 失败原因）。
 *
 * 作为角色管理页面的子页面渲染，复用全站的 shadcn token。
 */
import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { FolderOpen } from "lucide-react";
import { downloadDir } from "@tauri-apps/api/path";
import {
  openCharFolderDialog,
  openFileDialog,
  listCharPackages,
  importCharacterChars,
  stageExternalCharacterImport,
  exportCharacterChars,
  exportCharacterPng,
  type CharPackageEntry,
  type CharImportRow,
  type CharExportRow,
  type CharacterSummaryDto,
} from "../api";
import { isAndroidPlatform } from "./windowApi";
import { canSaveFileOnAndroid, pickFileOnAndroid, saveFileOnAndroid } from "./androidHost";
import { toast } from "sonner";
import { charFailureText, charImportNoteText } from "./charExchangeText";
import { SkeletonList } from "../components/skeleton/Skeleton";

export interface CharExchangeProps {
  /** 整库角色卡（角色导出 tab 的来源列表）。 */
  characters: CharacterSummaryDto[];
  /** 导入成功后让父级刷新角色列表。 */
  onCastChanged: () => void;
  /** 页面打开时默认的 tab：import（角色导入）/ export（角色导出）。 */
  initialTab?: "import" | "export";
  /** 从角色卡「导出角色」进来时，默认勾选的角色 ID（让导出页醒血该导出谁，而不是空降一页）。 */
  preSelectedIds?: string[];
}

export function CharExchange({ characters, onCastChanged, initialTab, preSelectedIds }: CharExchangeProps) {
  const [tab, setTab] = useState<"import" | "export">(initialTab ?? "import");
  /**
   * 有没有「选文件夹」这条通道。
   *
   * 桌面有，安卓没有：安卓的系统文件选择器是 SAF，只回单个文件，不回目录。
   * 所以移动端把导入改成**一次选一个 .char 包**；导出直接用系统 Downloads 目录
   * （`downloadDir()`），不需要用户选目录。
   */
  const folderMode = !isAndroidPlatform();
  // 父级切 tab 进来的时候（从角色卡右上角「导出角色」进来），把 tab 切过去。
  useEffect(() => {
    if (initialTab) setTab(initialTab);
  }, [initialTab]);

  /** 角色导出 tab 里已勾选 ID 的集合。 */
  const selectedExportRef = useRef<Set<string>>(new Set());
  /**
   * 从角色卡「导出角色」进来：tab 切换到 export 时，把该角色预勾选，
   * 而不是把用户送到一个要你重新从名单里找角色的空页。
   */
  useEffect(() => {
    if (tab === "export" && preSelectedIds && preSelectedIds.length > 0) {
      const next = new Set(preSelectedIds);
      selectedExportRef.current = next;
      setSelectedExport(next);
      setAllExportSelected(false);
    }
  }, [tab, preSelectedIds]);

  // ── 批量导入 ──
  const [folder, setFolder] = useState<string | null>(null);
  const [packages, setPackages] = useState<CharPackageEntry[] | null>(null);
  const [listing, setListing] = useState(false);
  const [importing, setImporting] = useState(false);
  const [importRows, setImportRows] = useState<CharImportRow[] | null>(null);

  // 可选的包 = 没有读错误的。选中集合按 path 记。
  const importablePaths = useMemo(
    () => (packages ?? []).filter((p) => !p.error).map((p) => p.path),
    [packages],
  );
  const [selectedImport, setSelectedImport] = useState<Set<string>>(new Set());
  const [allImportSelected, setAllImportSelected] = useState(false);

  // 操作（导入/导出）的失败回执：任何来自后端的 reject 都展示出来，
  // 绝不允许 "点了没反应"。
  const [importError, setImportError] = useState<string | null>(null);
  const [exportError, setExportError] = useState<string | null>(null);

  const pickFolder = useCallback(async () => {
    const dir = await openCharFolderDialog();
    if (!dir) return;
    setFolder(dir);
    setListing(true);
    setImportRows(null);
    setAllImportSelected(false);
    try {
      const rows = await listCharPackages(dir);
      setPackages(rows);
      // 默认全选可读的包。
      setSelectedImport(new Set(rows.filter((p) => !p.error).map((p) => p.path)));
      setAllImportSelected(true);
    } finally {
      setListing(false);
    }
  }, []);

  /**
   * 移动端的导入：选一个 `.char` 文件，直接导入。
   *
   * 没有「先列清单再勾选」这一步 —— 那个清单是给「一个目录里几十个包」
   * 准备的，选单个文件时它只剩一行，中间那一步纯属多按一次。
   *
   * 选文件走原生那条路（`pickFileOnAndroid`），不用 `openFileDialog`：
   * 对话框插件在安卓上把系统返回的 `content://…` 原样当路径交出来，
   * 后端 `std::fs` 打不开 URI，表现是「选中了但读不出来」。原生那条会把
   * 文件复制进应用缓存再交回真实路径，因此也不需要任何存储权限。
   */
  const importSinglePackage = useCallback(async () => {
    if (importing) return;
    setImportError(null);
    let path: string | null;
    try {
      path = folderMode ? await openFileDialog() : await pickFileOnAndroid("*/*");
    } catch (e: any) {
      setImportError(`选择文件失败：${e?.message ?? String(e)}`);
      return;
    }
    if (!path) return;
    setFolder(path);
    setImporting(true);
    setImportRows(null);
    const lower = path.toLowerCase();
    if (lower.endsWith(".charx") || lower.endsWith(".json") || lower.endsWith(".png") || lower.endsWith(".apng")) {
      try {
        const staged = await stageExternalCharacterImport(path);
        setImportError(null);
        //  #82 配角分离：主卡与配角各自一份待确认提案，回执逐份可读；
        //  暂存失败的配角如实报数，不冒充成功。
        const rows: CharImportRow[] = staged.proposals.map((proposal, index) => ({
          path,
          ok: true,
          character_id: null,
          name: proposal.name_hint ?? null,
          versions: null,
          note: index === 0 ? "external_proposal" : "external_proposal_companion",
          error: null,
        }));
        if (staged.companions_skipped > 0) {
          rows.push({
            path,
            ok: false,
            character_id: null,
            name: null,
            versions: null,
            note: null,
            error: { code: "companion_stage_failed", detail: `${staged.companions_skipped} 个配角` },
          });
        }
        setImportRows(rows);
        toast.success(`外部角色卡已解析：${staged.proposals.length} 份待确认提案。`);
        onCastChanged();
      } catch (e: any) {
        setImportError(`导入失败：${e?.reason ?? e?.message ?? String(e)}`);
      } finally {
        setImporting(false);
      }
      return;
    }
    try {
      const rows = await importCharacterChars([path]);
      setImportRows(rows);
      if (rows.some((r) => r.ok)) onCastChanged();
    } catch (e: any) {
      setImportError(`导入失败：${e?.reason ?? e?.message ?? String(e)}`);
    } finally {
      setImporting(false);
    }
  }, [folderMode, importing, onCastChanged]);

  const toggleImport = useCallback((path: string) => {
    setSelectedImport((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }, []);

  const toggleAllImport = useCallback(
    (checked: boolean) => {
      setAllImportSelected(checked);
      setSelectedImport(checked ? new Set(importablePaths) : new Set());
    },
    [importablePaths],
  );

  const doBatchImport = useCallback(async () => {
    if (selectedImport.size === 0) return;
    setImporting(true);
    setImportError(null);
    try {
      const rows = await importCharacterChars(Array.from(selectedImport));
      setImportRows(rows);
      if (rows.some((r) => r.ok)) onCastChanged();
    } catch (e: any) {
      setImportError(`批量导入失败：${e?.reason ?? e?.message ?? String(e)}`);
    } finally {
      setImporting(false);
    }
  }, [selectedImport, onCastChanged]);

  // ── 批量导出 ──
  const [selectedExport, setSelectedExport] = useState<Set<string>>(new Set());
  const [allExportSelected, setAllExportSelected] = useState(false);
  const [outDir, setOutDir] = useState<string | null>(null);
  const [exporting, setExporting] = useState(false);
  const [exportRows, setExportRows] = useState<ExportRowView[] | null>(null);

  const toggleExport = useCallback((id: string) => {
    setSelectedExport((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);

  const toggleAllExport = useCallback(
    (checked: boolean) => {
      setAllExportSelected(checked);
      setSelectedExport(checked ? new Set(characters.map((c) => c.character_id)) : new Set());
    },
    [characters],
  );

  const pickOutDir = useCallback(async () => {
    const dir = await openCharFolderDialog();
    if (!dir) return;
    setOutDir(dir);
    setExportRows(null);
  }, []);

  const doBatchExport = useCallback(async () => {
    if (selectedExport.size === 0) {
      setExportError("没有选中任何角色：点一行角色或左上角「全选」后再点「导出选中」");
      return;
    }
    // 安卓端不需要用户选目录——直接用系统 Downloads 目录
    let exportDir = outDir;
    if (isAndroidPlatform()) {
      try {
        exportDir = await downloadDir();
      } catch (e: any) {
        setExportError(`获取下载目录失败：${e?.message ?? String(e)}`);
        return;
      }
    } else if (!outDir) {
      setExportError("未选择导出目录：先点「选择导出目录」，再点「导出选中」");
      return;
    }
    setExporting(true);
    setExportError(null);
    try {
      const rows = await exportCharacterChars(Array.from(selectedExport), exportDir!);
      setExportRows(rows);
      // 安卓：逐个弹出系统「另存为」，用户选位置；取消则文件留在应用下载目录。
      if (isAndroidPlatform() && canSaveFileOnAndroid()) {
        const next: ExportRowView[] = [...rows];
        for (let i = 0; i < next.length; i += 1) {
          const row = next[i];
          if (!row.ok || !row.path) continue;
          const name = row.path.split("/").pop() || `${row.name}.char`;
          try {
            const saved = await saveFileOnAndroid(row.path, name);
            if (saved) next[i] = { ...row, savedAs: saved };
          } catch (e: any) {
            next[i] = { ...row, saveError: e?.message ?? String(e) };
          }
          setExportRows([...next]);
        }
      }
    } catch (e: any) {
      setExportError(`导出失败：${e?.reason ?? e?.message ?? String(e)}`);
    } finally {
      setExporting(false);
    }
  }, [selectedExport, outDir]);

  /** 导出为 PNG：单角色，立绘源图内嵌 ccv3 与自家块。多选不适用。 */
  const doExportPng = useCallback(async () => {
    if (selectedExport.size !== 1) {
      setExportError("PNG 导出一次只支持一个角色：勾选一行后再点「导出 PNG」");
      return;
    }
    let exportDir = outDir;
    if (isAndroidPlatform()) {
      try {
        exportDir = await downloadDir();
      } catch (e: any) {
        setExportError(`获取下载目录失败：${e?.message ?? String(e)}`);
        return;
      }
    } else if (!exportDir) {
      setExportError("未选择导出目录：先点「选择导出目录」，再点「导出 PNG」");
      return;
    }
    setExporting(true);
    setExportError(null);
    try {
      const characterId = Array.from(selectedExport)[0];
      const path = await exportCharacterPng(characterId, "portrait", exportDir);
      const name = path.split("/").pop() || path.split("\\").pop() || "export.png";
      const rowView = {
        character_id: characterId,
        name,
        ok: true,
        path,
        savedAs: undefined,
        saveError: undefined,
      } as ExportRowView;
      if (isAndroidPlatform() && canSaveFileOnAndroid()) {
        try {
          const saved = await saveFileOnAndroid(path, name);
          if (saved) rowView.savedAs = saved;
        } catch (e: any) {
          rowView.saveError = e?.message ?? String(e);
        }
      }
      setExportRows([rowView]);
    } catch (e: any) {
      setExportError(`PNG 导出失败：${e?.reason ?? e?.message ?? String(e)}`);
    } finally {
      setExporting(false);
    }
  }, [selectedExport, outDir]);

  const importCount = selectedImport.size;

  return (
    <div className="flex flex-1 min-h-0 flex-col overflow-hidden bg-background" >
      {/* tab 行 */}
      <div
        className="flex items-center gap-4 border-b px-4"
        style={{ height: 40, borderColor: "var(--border-hairline)" }}
      >
        {(["import", "export"] as const).map((t) => (
          <button
            key={t}
            onClick={() => setTab(t)}
            className="transition-colors"
            style={{
              fontSize: "var(--text-body)",
              padding: "8px 2px",
              border: "none",
              background: "transparent",
              color: tab === t ? "var(--foreground)" : "var(--subtle-foreground)",
              fontWeight: tab === t ? 600 : 400,
              borderBottom: `2px solid ${tab === t ? "var(--primary)" : "transparent"}`,
              cursor: "pointer",
            }}
          >
            {t === "import" ? "角色导入" : "角色导出"}
          </button>
        ))}
      </div>

      <div className="flex-1 overflow-y-auto px-4 py-3">
        {tab === "import" ? (
          /* ── 批量导入面板 ── */
          <div>
            {/* 包 = 角色卡 + 版本链，不含运行时状态，所以没有状态可导出。 */}
            <p style={{ margin: "0 0 12px", fontSize: "var(--text-caption)", color: "var(--subtle-foreground)", lineHeight: 1.5 }}>
              角色包包含角色卡及其历史版本，不含运行时状态。
            </p>
            {/* 选择行：桌面选文件夹（批量），移动端选单个 .char 文件 */}
            <button
              onClick={() => void (folderMode ? pickFolder() : importSinglePackage())}
              className="flex items-center gap-2 rounded-lg transition-colors"
              style={{
                padding: "8px 12px",
                border: "1px dashed var(--border)",
                background: "transparent",
                color: "var(--muted-foreground)",
                fontSize: "var(--text-xs)",
                cursor: "pointer",
                marginBottom: 10,
              }}
              onMouseEnter={(e) => {
                e.currentTarget.style.borderColor = "var(--border-strong)";
                e.currentTarget.style.color = "var(--foreground)";
              }}
              onMouseLeave={(e) => {
                e.currentTarget.style.borderColor = "var(--border)";
                e.currentTarget.style.color = "var(--muted-foreground)";
              }}
              title={folderMode ? "选一个放 .char 包的文件夹" : "选一个 .char 角色包"}
            >
              <FolderOpen className="text-subtle-foreground" size={14}  />
              {folder ? (
                <span className="truncate" style={{ fontFamily: "monospace", fontSize: "var(--text-caption)" }}>
                  {folder}
                </span>
              ) : folderMode ? (
                "选择文件夹（.char 包所在目录）"
              ) : (
                "选择 .char 包"
              )}
            </button>

            {listing && folder ? <SkeletonList rows={3} testId="char-packages-skeleton" className="mb-2.5 flex flex-col gap-2 rounded-lg border border-border-hairline p-3" /> : null}

            {/* 包清单（只在「选文件夹」这条通道上有：选单个文件时没有清单可勾） */}
            {folderMode && packages && packages.length > 0 && (
              <div
                style={{
                  border: "1px solid var(--border-hairline)",
                  borderRadius: "var(--radius-lg)",
                  marginBottom: 10,
                  overflow: "hidden",
                }}
              >
                <label
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    padding: "8px 12px",
                    fontSize: "var(--text-caption)",
                    color: "var(--muted-foreground)",
                    cursor: "pointer",
                    borderBottom: "1px solid var(--border-hairline)",
                    background: "var(--muted)",
                  }}
                >
                  <input
                    type="checkbox"
                    checked={allImportSelected}
                    onChange={(e) => toggleAllImport(e.target.checked)}
                    style={{ margin: 0, accentColor: "var(--primary)" }}
                  />
                  全选（{importablePaths.length} 个可读，{packages.length - importablePaths.length} 个读不出）
                </label>
                {packages.map((p) => {
                  const checked = selectedImport.has(p.path);
                  const disabled = !!p.error;
                  return (
                    <label
                      key={p.path}
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 8,
                        padding: "7px 12px",
                        fontSize: "var(--text-xs)",
                        cursor: disabled ? "not-allowed" : "pointer",
                        borderBottom: "1px solid var(--border-hairline)",
                        opacity: disabled ? 0.55 : 1,
                        color: "var(--foreground)",
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        disabled={disabled}
                        onChange={() => toggleImport(p.path)}
                        style={{ margin: 0, accentColor: "var(--primary)" }}
                      />
                      <span className="flex-1 truncate">
                        {p.character_name ?? p.file_name}
                        {p.versions != null && (
                          <span style={hintStyle}>
                            {" "}
                            · {p.versions} 个版本 · {fmtSize(p.size_bytes)}
                          </span>
                        )}
                      </span>
                      {p.error ? (
                        <span className="text-micro text-destructive max-w-55 truncate">
                          {charFailureText(p.error)}
                        </span>
                      ) : (
                        <span className="text-micro text-subtle-foreground max-w-40 truncate">
                          {p.file_name}
                        </span>
                      )}
                    </label>
                  );
                })}
              </div>
            )}

            {folderMode && packages && packages.length === 0 && !listing && (
              <p style={hintStyle}>所选文件夹中没有 .char 角色包。</p>
            )}

            {/* 导入按钮 + 回执（移动端选完文件就直接导入，没有「选中几个」这一步） */}
            {folderMode && (
              <div className="flex items-center gap-[10px]" >
                <button
                  onClick={() => void doBatchImport()}
                  disabled={importCount === 0 || importing}
                  style={{
                    padding: "8px 18px",
                    borderRadius: "var(--radius-lg)",
                    border: "1px solid var(--border)",
                    background: importCount > 0 && !importing ? "var(--accent)" : "var(--muted)",
                    color: importCount > 0 && !importing ? "var(--foreground)" : "var(--subtle-foreground)",
                    fontSize: "var(--text-xs)",
                    fontWeight: 600,
                    cursor: importCount > 0 && !importing ? "pointer" : "not-allowed",
                  }}
                >
                  {importing ? "导入中…" : `导入选中（${importCount}）`}
                </button>
              </div>
            )}

            {/* 导入的错误回执 / 未选文件夹提示：点击不会被静默吞掉 */}
            <div className="mt-2 flex flex-col gap-1" >
              {folderMode && !folder && (
                <div className="text-caption text-subtle-foreground" >
                  未选择文件夹：点「选择文件夹」后，「导入选中」才可用。
                </div>
              )}
              {importError && (
                <div className="text-caption text-destructive leading-[1.4]" >
                  {importError}
                </div>
              )}
            </div>

            {importRows && (
              <div className="mt-3 flex flex-col gap-1" >
                <div className="text-caption text-muted-foreground mb-1" >
                  导入结果：成功 {importRows.filter((r) => r.ok).length} 个，共 {importRows.length} 个
                </div>
                {importRows.map((r) => (
                  <div
                    key={r.path}
                    style={{
                      fontSize: "var(--text-caption)",
                      padding: "5px 10px",
                      borderRadius: "var(--radius-md)",
                      background: r.ok ? "var(--primary-soft)" : "var(--destructive-soft)",
                      color: r.ok ? "var(--foreground)" : "var(--destructive)",
                    }}
                  >
                    {r.ok ? "✓" : "✗"}{" "}
                    {r.name ?? r.path.split(/[\\/]/).pop()}
                    {r.ok && (
                      <span className="text-muted-foreground" >
                        {" "}
                        → {r.character_id}
                        {r.versions != null && `（${r.versions} 个版本）`}
                      </span>
                    )}
                    {r.ok && r.note && charImportNoteText(r.note) ? (
                      <span className="text-muted-foreground" > · {charImportNoteText(r.note)}</span>
                    ) : null}
                    {r.error && <span> · {charFailureText(r.error)}</span>}
                  </div>
                ))}
              </div>
            )}
          </div>
        ) : (
          /* ── 批量导出面板 ── */
          <div>
            {/* 包 = 角色卡 + 版本链，不含运行时状态，所以没有状态可导出。 */}
            <p style={{ margin: "0 0 12px", fontSize: "var(--text-caption)", color: "var(--subtle-foreground)", lineHeight: 1.5 }}>
              角色包包含角色卡及其历史版本，不含运行时状态。
            </p>
            {/* 角色清单 */}
            {characters.length === 0 ? (
              <p style={hintStyle}>角色库里还没有角色。</p>
            ) : (
              <div
                style={{
                  border: "1px solid var(--border-hairline)",
                  borderRadius: "var(--radius-lg)",
                  marginBottom: 10,
                  overflow: "hidden",
                }}
              >
                <label
                  style={{
                    display: "flex",
                    alignItems: "center",
                    gap: 8,
                    padding: "8px 12px",
                    fontSize: "var(--text-caption)",
                    color: "var(--muted-foreground)",
                    cursor: "pointer",
                    borderBottom: "1px solid var(--border-hairline)",
                    background: "var(--muted)",
                  }}
                >
                  <input
                    type="checkbox"
                    checked={allExportSelected}
                    onChange={(e) => toggleAllExport(e.target.checked)}
                    style={{ margin: 0, accentColor: "var(--primary)" }}
                  />
                  全选（{characters.length} 个角色）
                </label>
                {characters.map((c) => {
                  const checked = selectedExport.has(c.character_id);
                  return (
                    <label
                      key={c.character_id}
                      style={{
                        display: "flex",
                        alignItems: "center",
                        gap: 8,
                        padding: "7px 12px",
                        fontSize: "var(--text-xs)",
                        cursor: "pointer",
                        borderBottom: "1px solid var(--border-hairline)",
                        color: "var(--foreground)",
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={checked}
                        onChange={() => toggleExport(c.character_id)}
                        style={{ margin: 0, accentColor: "var(--primary)" }}
                      />
                      <span className="flex-1 truncate">{c.name || c.character_id}</span>
                      <span className="text-micro text-subtle-foreground" >{c.character_id}</span>
                    </label>
                  );
                })}
              </div>
            )}

            {/* 输出目录 + 导出按钮 */}
            <div className="flex items-center gap-[10px] flex-wrap" >
              {folderMode && (
                <button
                  onClick={() => void pickOutDir()}
                  className="flex items-center gap-2 rounded-lg transition-colors"
                  style={{
                    padding: "8px 12px",
                    border: "1px dashed var(--border)",
                    background: "transparent",
                    color: "var(--muted-foreground)",
                    fontSize: "var(--text-xs)",
                    cursor: "pointer",
                  }}
                  onMouseEnter={(e) => {
                    e.currentTarget.style.borderColor = "var(--border-strong)";
                    e.currentTarget.style.color = "var(--foreground)";
                  }}
                  onMouseLeave={(e) => {
                    e.currentTarget.style.borderColor = "var(--border)";
                    e.currentTarget.style.color = "var(--muted-foreground)";
                  }}
                  title="选导出目录"
                >
                  <FolderOpen className="text-subtle-foreground" size={14}  />
                  {outDir ? (
                    <span className="truncate" style={{ fontFamily: "monospace", fontSize: "var(--text-caption)", maxWidth: 320 }}>
                      {outDir}
                    </span>
                  ) : (
                    "选择导出目录"
                  )}
                </button>
              )}
              <button
                onClick={() => void doBatchExport()}
                disabled={selectedExport.size === 0 || (!isAndroidPlatform() && !outDir) || exporting}
                style={{
                  padding: "8px 18px",
                  borderRadius: "var(--radius-lg)",
                  border: "1px solid var(--border)",
                  background: selectedExport.size > 0 && (isAndroidPlatform() || outDir) && !exporting ? "var(--accent)" : "var(--muted)",
                  color: selectedExport.size > 0 && (isAndroidPlatform() || outDir) && !exporting ? "var(--foreground)" : "var(--subtle-foreground)",
                  fontSize: "var(--text-xs)",
                  fontWeight: 600,
                  cursor: selectedExport.size > 0 && (isAndroidPlatform() || outDir) && !exporting ? "pointer" : "not-allowed",
                }}
              >
                {exporting ? "导出中…" : `导出选中（${selectedExport.size}）`}
              </button>
              <button
                onClick={() => void doExportPng()}
                disabled={selectedExport.size !== 1 || (!isAndroidPlatform() && !outDir) || exporting}
                className={
                  selectedExport.size === 1 && (isAndroidPlatform() || outDir) && !exporting
                    ? "pointer rounded-lg border border-border px-[18px] py-2 text-xs font-semibold bg-accent text-foreground"
                    : "not-allowed rounded-lg border border-border px-[18px] py-2 text-xs font-semibold bg-muted text-subtle-foreground"
                }
              >
                导出 PNG
              </button>
            </div>

            {/* 导出的错误回执 / 未选目录提示：点击不会被静默吞掉 */}
            <div className="mt-2 flex flex-col gap-1" >
              {folderMode && !outDir && (
                <div className="text-caption text-subtle-foreground" >
                  未选择导出目录
                </div>
              )}
              {!folderMode && (
                <div className="text-caption text-subtle-foreground" >
                  {canSaveFileOnAndroid() ? "导出后选择保存位置；取消则留在应用下载目录" : "导出到应用下载目录"}
                </div>
              )}
              {exportError && (
                <div className="text-caption text-destructive leading-[1.4]" >
                  {exportError}
                </div>
              )}
            </div>

            {/* 导出回执 */}
            {exportRows && (
              <div className="mt-3 flex flex-col gap-1" >
                <div className="text-caption text-muted-foreground mb-1" >
                  导出结果：成功 {exportRows.filter((r) => r.ok).length} 个，共 {exportRows.length} 个
                </div>
                {exportRows.map((r) => (
                  <div
                    key={r.character_id}
                    style={{
                      fontSize: "var(--text-caption)",
                      padding: "5px 10px",
                      borderRadius: "var(--radius-md)",
                      background: r.ok
                        ? "var(--primary-soft)"
                        : "var(--destructive-soft)",
                      color: r.ok ? "var(--foreground)" : "var(--destructive)",
                    }}
                  >
                    {r.ok ? "✓" : "✗"} {r.name}
                    {r.ok && r.versions != null && `（${r.versions} 个版本）`}
                    {r.ok && (r.savedAs || r.path) && (
                      <div style={{ color: "var(--muted-foreground)", overflowWrap: "anywhere", wordBreak: "break-all" }}>
                        {r.savedAs ? `已保存为 ${r.savedAs}` : r.path}
                      </div>
                    )}
                    {r.saveError && (
                      <div className="text-destructive" >保存到所选位置失败：{r.saveError}，文件仍在上面的路径</div>
                    )}
                    {r.error && <span> · {charFailureText(r.error)}</span>}
                  </div>
                ))}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

/** 导出回执的一行：后端结果，加上安卓「另存为」的去向。 */
type ExportRowView = CharExportRow & { savedAs?: string; saveError?: string };

const hintStyle: CSSProperties = {
  fontSize: "var(--text-caption)",
  color: "var(--subtle-foreground)",
  padding: "4px 2px",
};

function fmtSize(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}
