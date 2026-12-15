/**
 * 角色包导入 / 导出的回执文案。
 *
 * 后端只给稳定码与具体对象（文件名、条目名、版本号），句子在这里拼。
 * 后端一旦自己拼句子，界面就会冒出英文 —— 曾经的回执是
 * `cannot read /…/x.char as a .char package: permission denied`。
 */
import type { CharFailure } from "../api";

/** 失败码 → 句子。`detail` 是可展示的具体对象，可能没有。 */
const FAILURE_TEXT: Record<string, (detail: string | null) => string> = {
  unreadable: () => "不是可读取的 .char 包",
  unsafe_entry: (d) => (d ? `包内含指向包外的路径：${d}` : "包内含指向包外的路径"),
  missing_entry: (d) => (d ? `包内缺少必需文件：${d}` : "包内缺少必需文件"),
  entry_unreadable: (d) => (d ? `包内文件读取失败：${d}` : "包内文件读取失败"),
  malformed: (d) => (d ? `包内文件格式不正确：${d}` : "包内文件格式不正确"),
  nameless: () => "角色卡没有填写角色名",
  unknown_baseline: (d) => (d ? `指定的基线版本 ${d} 不在包内` : "指定的基线版本不在包内"),
  mint: () => "角色创建失败",
  card_load: () => "读取角色卡失败",
  history: () => "版本记录读取或写入失败",
  unwritable: (d) => (d ? `写入文件失败：${d}` : "写入文件失败"),
};

/**
 * 失败回执 → 界面句子。
 *
 * 未知码说结果、不摊码：码是给日志看的，用户拿它做不了任何事。
 */
export function charFailureText(failure: CharFailure): string {
  const render = FAILURE_TEXT[failure.code];
  return render ? render(failure.detail) : "角色包处理失败";
}

/** 导入结果说明码 → 短语；未知码不显示（不把码当文案）。 */
const NOTE_TEXT: Record<string, string> = {
  clean: "正常导入",
  same_name: "同名角色已并存导入（未覆盖原有）",
  package_id_ignored: "包内携带的角色编号已忽略，已在本机重新编号",
  same_name_and_package_id: "同名并存，且包内编号已忽略",
  external_proposal: "已生成待确认提案",
  external_proposal_companion: "已生成待确认提案（配角）",
};

export function charImportNoteText(code: string): string | null {
  return NOTE_TEXT[code] ?? null;
}
