import type { SlashArgMeta, SlashCommandMeta } from "../../api";

/**
 * 输入行此刻停在 slash 命令的哪一步。
 *
 * - `commands`：还在敲命令词（`/mo`）。
 * - `arg`：命令词已完整，光标落在某个参数位上（`/move 林`）。
 * - `none`：不是命令、命令不认识、或参数都填完了。
 *
 * 只看行尾：参数在末尾一个个填，候选只服务正在敲的那一个。
 */
export type SlashState =
  | { mode: "none" }
  | { mode: "commands"; query: string }
  | {
      mode: "arg";
      command: SlashCommandMeta;
      /** 正在填的参数位。 */
      spec: SlashArgMeta;
      /** 它在 `command.args` 里的下标。 */
      index: number;
      /** 正在敲的那一段（可能为空）。 */
      query: string;
      /** 已填好的参数段，按参数位配对。 */
      filled: { spec: SlashArgMeta; token: string }[];
    }
  | {
      mode: "done";
      command: SlashCommandMeta;
      filled: { spec: SlashArgMeta; token: string }[];
    };

export function slashState(text: string, commands: SlashCommandMeta[]): SlashState {
  if (!text.startsWith("/")) return { mode: "none" };
  const firstSpace = text.search(/\s/);
  if (firstSpace < 0) return { mode: "commands", query: text };
  const word = text.slice(0, firstSpace);
  const command = commands.find((c) => c.command === word);
  if (!command) return { mode: "none" };

  const rest = text.slice(firstSpace).replace(/^\s+/, "");
  const tokens = rest.length === 0 ? [""] : rest.split(/\s+/);
  const args = command.args ?? [];
  const filled: { spec: SlashArgMeta; token: string }[] = [];
  let specAt = 0;

  for (let i = 0; i < tokens.length; i++) {
    const token = tokens[i];
    const last = i === tokens.length - 1;
    // 可省的固定选项没被选中：跳过这个参数位，同一段交给下一位。
    while (
      specAt < args.length &&
      args[specAt].kind === "choice" &&
      args[specAt].optional &&
      token !== "" &&
      !last &&
      !args[specAt].choices.includes(token)
    ) {
      specAt++;
    }
    const spec = args[specAt];
    if (!spec) return { mode: "done", command, filled };
    if (spec.rest) {
      return last && token === ""
        ? { mode: "arg", command, spec, index: specAt, query: "", filled }
        : { mode: "done", command, filled };
    }
    if (last) return { mode: "arg", command, spec, index: specAt, query: token, filled };
    filled.push({ spec, token });
    specAt++;
  }
  return { mode: "done", command, filled };
}

/** 把行尾正在敲的那一段换成 `value`；`close` 为真时再补一个空格进到下一位。 */
export function replaceLastToken(text: string, value: string, close: boolean): string {
  const m = text.match(/^(.*\s)(\S*)$/s);
  const head = m ? m[1] : text;
  return head + value + (close ? " " : "");
}

/** 命令按段分组，保持后端表序。 */
export function groupCommands(commands: SlashCommandMeta[]): { group: string; items: SlashCommandMeta[] }[] {
  const out: { group: string; items: SlashCommandMeta[] }[] = [];
  for (const c of commands) {
    const g = c.group || "其他";
    let bucket = out.find((b) => b.group === g);
    if (!bucket) {
      bucket = { group: g, items: [] };
      out.push(bucket);
    }
    bucket.items.push(c);
  }
  return out;
}
