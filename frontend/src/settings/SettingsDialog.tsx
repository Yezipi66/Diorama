import { useCallback, useEffect, useState } from "react";
import { toast } from "sonner";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "../components/ui/alert-dialog";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "../components/ui/dialog";
import {
  clearApiKey,
  getSettings,
  listPromptTemplates,
  saveSettings,
  type ApiKeyRole,
  type AppSettingsDto,
  type PromptTemplate,
} from "../api";
import { KeySection, KEY_ROLES } from "./KeySection";
import { PromptSection } from "./PromptSection";
import { SessionSection } from "./SessionSection";

/**
 * 设置页（清单第 11 项）：密钥「留空 ≠ 清空」+ Prompt 模板可编辑。
 *
 * 顶栏 ⚙️ 打开的就是它。**只做这两件事** —— 端点、模型、超时那些设置还没做，
 * 这里不假装有（一个显示出来却存不下去的输入框比没有更糟）。
 *
 * # 打开时才读盘
 *
 * 两份数据（`get_settings` / `list_prompt_templates`）都是**每次打开重新读**，
 * 不是应用启动时读一次收着：设置页要回答的是「盘上现在是什么」，而密钥可以在
 * 外面被改（直接编辑 `keys.toml`），提示词也可以在别处被改。缓存一份只会在
 * 用户刚改完文件回来时显示一个已经不真的状态。
 *
 * # 保存的粒度
 *
 * 「保存密钥」只交密钥那四个字段 —— 但**整个 `AppSettings` 原样交回**
 * （`getSettings` 拿到什么就交回什么，只覆盖那四个字段）。原因在
 * `AppSettingsDto` 的注释里：后端反序列化缺一个字段就整体失败。
 * 「Prompt 模板」不走这个保存按钮：每条模板自己有「保存改写」，
 * 因为改写是**立刻落盘**的（`~/.config/diorama/prompts/<id>.txt`），
 * 跟密钥那个「攒着一起存」的表单是两种生命周期。
 */
export interface SettingsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

const EMPTY_DRAFTS: Record<ApiKeyRole, string> = {
  chat: "",
  write: "",
  director: "",
  state: "",
};

/** 掩码之外的输入一律当作新密钥；掩码本身和空串都表示「没改」。 */
function draftsFrom(settings: AppSettingsDto): Record<ApiKeyRole, string> {
  const out: Record<ApiKeyRole, string> = { ...EMPTY_DRAFTS };
  for (const { role, valueField } of KEY_ROLES) {
    out[role] = settings[valueField];
  }
  return out;
}

export function SettingsDialog({ open, onOpenChange }: SettingsDialogProps) {
  const [settings, setSettings] = useState<AppSettingsDto | null>(null);
  const [drafts, setDrafts] = useState<Record<ApiKeyRole, string>>(EMPTY_DRAFTS);
  const [templates, setTemplates] = useState<PromptTemplate[]>([]);
  const [loading, setLoading] = useState(false);
  const [savingKeys, setSavingKeys] = useState(false);
  const [savingSession, setSavingSession] = useState(false);
  const [sessionError, setSessionError] = useState<string | null>(null);
  const [keyError, setKeyError] = useState<string | null>(null);
  /** 待确认的清除（点「清除」之后、真正调后端之前）。 */
  const [pendingClear, setPendingClear] = useState<ApiKeyRole | null>(null);

  const reload = useCallback(async () => {
    setLoading(true);
    try {
      const [nextSettings, nextTemplates] = await Promise.all([
        getSettings(),
        listPromptTemplates(),
      ]);
      setSettings(nextSettings);
      setDrafts(draftsFrom(nextSettings));
      setTemplates(nextTemplates);
    } catch (error) {
      // 读不到就把话说出来：一个空的设置页看起来像「什么都没配」，
      // 而真相可能是命令失败了。
      toast.error(`读取设置失败：${String(error)}`);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!open) return;
    void reload();
  }, [open, reload]);

  const handleSaveKeys = useCallback(async () => {
    if (!settings) return;
    setSavingKeys(true);
    setKeyError(null);
    try {
      await saveSettings({
        ...settings,
        chat_api_key: drafts.chat,
        write_api_key: drafts.write,
        director_api_key: drafts.director,
        state_api_key: drafts.state,
      });
      toast.success("密钥已保存，从下一次开始新故事或切换会话起生效。");
      await reload();
    } catch (error) {
      // 原样显示后端的话 —— 「missing field `chat_model`」比「保存失败」有用得多。
      setKeyError(String(error));
    } finally {
      setSavingKeys(false);
    }
  }, [drafts, reload, settings]);

  const handleClear = useCallback(async () => {
    const role = pendingClear;
    setPendingClear(null);
    if (!role) return;
    setKeyError(null);
    try {
      await clearApiKey(role);
      toast.success(`「${KEY_ROLES.find((entry) => entry.role === role)?.label ?? role}」密钥已清除，从下一次开始新故事或切换会话起生效。`);
      await reload();
    } catch (error) {
      setKeyError(String(error));
    }
  }, [pendingClear, reload]);

  const clearingLabel = KEY_ROLES.find((entry) => entry.role === pendingClear)?.label ?? "";

  /**
   * 保存「删对话时是否连记忆一起删」这个开关。
   *
   * 走的是 `saveSettings` 的整包回传 —— 后端反序列化缺一个字段就整体失败，
   * 所以必须把读到的 `settings` 原样交回，只覆盖这一个字段。
   */
  const saveDeleteMemories = useCallback(
    (next: boolean) => {
      if (!settings) return;
      setSavingSession(true);
      setSessionError(null);
      void saveSettings({ ...settings, delete_memories_with_session: next })
        .then(() => {
          setSettings({ ...settings, delete_memories_with_session: next });
          toast.success(next ? "已打开：删对话时一并删除记忆" : "已关闭：删对话时只删名字");
        })
        .catch((e) => setSessionError(String(e)))
        .finally(() => setSavingSession(false));
    },
    [settings],
  );

  return (
    <>
      <Dialog open={open} onOpenChange={onOpenChange}>
        <DialogContent className="grid max-h-[85vh] gap-6 overflow-y-auto sm:max-w-2xl">
          <DialogHeader>
            <DialogTitle>设置</DialogTitle>
            <DialogDescription>
              API 密钥与提示词模板，均保存在本机 <code>~/.config/diorama/</code>。
            </DialogDescription>
          </DialogHeader>

          <KeySection
            settings={settings}
            drafts={drafts}
            onDraft={(role, value) => setDrafts((prev) => ({ ...prev, [role]: value }))}
            onClearRequest={setPendingClear}
            onSave={() => void handleSaveKeys()}
            saving={savingKeys}
            error={keyError}
          />

          <SessionSection
            value={settings ? settings.delete_memories_with_session : null}
            onSave={saveDeleteMemories}
            saving={savingSession}
            error={sessionError}
          />

          <PromptSection templates={templates} loading={loading} onReload={reload} />
        </DialogContent>
      </Dialog>

      {/*
        清除的二次确认。住在 Dialog **外面**（兄弟节点而不是子节点）：
        Radix 的 Dialog 会锁住背后的滚动与交互，把确认框塞在它里面，
        就得指望两层 portal 的焦点管理刚刚好 —— 而它坏掉的方式是静默的
        （按钮点了没反应）。
      */}
      <AlertDialog
        open={pendingClear !== null}
        onOpenChange={(next) => {
          if (!next) setPendingClear(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>清除「{clearingLabel}」密钥？</AlertDialogTitle>
            <AlertDialogDescription>
              此密钥将从本机删除，无法恢复。从下一次开始新故事或切换会话起，
              「{clearingLabel}」相关的模型调用会失败，直到重新填写。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleClear()}>清除</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
