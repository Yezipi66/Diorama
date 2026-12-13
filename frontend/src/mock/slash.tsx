/**
 * Mock 入口：slash 命令浮层，供截图验收（2026-12-13）。
 * `?view=root | filter | char | loc`。命令表抄自 `dio_app::slash::all()`。
 */
import React, { useEffect } from "react";
import ReactDOM from "react-dom/client";
import "../index.css";
import { Composer } from "../narrative/Composer";

const SLASH = [{"command": "/retry", "summary": "原样重发最近一轮", "usage": "/retry", "group": "对话", "args": []}, {"command": "/continue", "summary": "不新增发言，让角色接着往下说", "usage": "/continue", "group": "对话", "args": []}, {"command": "/edit", "summary": "改写最近一轮（你那句 + 角色回答）", "usage": "/edit <改写后的内容>", "group": "对话", "args": [{"name": "改写后的内容", "kind": "text", "optional": false, "choices": [], "rest": true}]}, {"command": "/as", "summary": "替某角色写一句台词（不经模型）", "usage": "/as <角色> <台词>", "group": "对话", "args": [{"name": "角色", "kind": "character", "optional": false, "choices": [], "rest": false}, {"name": "台词", "kind": "text", "optional": false, "choices": [], "rest": true}]}, {"command": "/status", "summary": "查看当前会话所有角色的位置与健康", "usage": "/status", "group": "角色", "args": []}, {"command": "/move", "summary": "把角色手动移到指定位置", "usage": "/move <角色> <界:域:场[:处]>", "group": "角色", "args": [{"name": "角色", "kind": "character", "optional": false, "choices": [], "rest": false}, {"name": "位置", "kind": "location", "optional": false, "choices": [], "rest": false}]}, {"command": "/heal", "summary": "修改角色的健康状态", "usage": "/heal <角色> <正常/受伤/昏迷/死亡/沉睡>", "group": "角色", "args": [{"name": "角色", "kind": "character", "optional": false, "choices": [], "rest": false}, {"name": "健康", "kind": "health", "optional": false, "choices": ["正常", "受伤", "昏迷", "沉睡", "死亡"], "rest": false}]}, {"command": "/set", "summary": "手动改状态，可附带注入对话", "usage": "/set <角色> <状态>（可选括号对话）", "group": "角色", "args": [{"name": "角色", "kind": "character", "optional": false, "choices": [], "rest": false}, {"name": "健康", "kind": "health", "optional": false, "choices": ["正常", "受伤", "昏迷", "沉睡", "死亡"], "rest": false}, {"name": "（括号对话）", "kind": "text", "optional": true, "choices": [], "rest": true}]}, {"command": "/allow", "summary": "设置角色可否自行离开、可否自行现身", "usage": "/allow <角色> <离开|现身> <开|关>", "group": "角色", "args": [{"name": "角色", "kind": "character", "optional": false, "choices": [], "rest": false}, {"name": "离开|现身", "kind": "choice", "optional": false, "choices": ["离开", "现身"], "rest": false}, {"name": "开|关", "kind": "choice", "optional": false, "choices": ["开", "关"], "rest": false}]}, {"command": "/follow", "summary": "让角色追随玩家，玩家走到哪跟到哪；不写角色则当前场景里的角色都追随", "usage": "/follow <玩家> [角色]", "group": "羁绊", "args": [{"name": "玩家", "kind": "player", "optional": false, "choices": [], "rest": false}, {"name": "角色", "kind": "character", "optional": true, "choices": [], "rest": false}]}, {"command": "/unfollow", "summary": "取消追随；不写角色则所有追随者都停下", "usage": "/unfollow <玩家> [角色]", "group": "羁绊", "args": [{"name": "玩家", "kind": "player", "optional": false, "choices": [], "rest": false}, {"name": "角色", "kind": "character", "optional": true, "choices": [], "rest": false}]}, {"command": "/reside", "summary": "让角色寄宿在玩家身上（内在世界），未现身时旁人看不见也听不见", "usage": "/reside <玩家> <角色>", "group": "羁绊", "args": [{"name": "玩家", "kind": "player", "optional": false, "choices": [], "rest": false}, {"name": "角色", "kind": "character", "optional": false, "choices": [], "rest": false}]}, {"command": "/unreside", "summary": "结束寄宿（同时结束现身）；不写角色则全部寄宿者离开", "usage": "/unreside <玩家> [角色]", "group": "羁绊", "args": [{"name": "玩家", "kind": "player", "optional": false, "choices": [], "rest": false}, {"name": "角色", "kind": "character", "optional": true, "choices": [], "rest": false}]}, {"command": "/manifest", "summary": "让寄宿者现身，在场的人看得见、听得见", "usage": "/manifest <角色>", "group": "羁绊", "args": [{"name": "角色", "kind": "character", "optional": false, "choices": [], "rest": false}]}, {"command": "/hide", "summary": "让寄宿者隐去，只有宿主看得见、听得见", "usage": "/hide <角色>", "group": "羁绊", "args": [{"name": "角色", "kind": "character", "optional": false, "choices": [], "rest": false}]}, {"command": "/map", "summary": "地图变更的查看/编辑/批准/驳回", "usage": "/map | /map pending | /map edit <id> <界/域/场> | /map approve <id> | /map reject <id>", "group": "地图", "args": [{"name": "pending|edit|approve|reject", "kind": "choice", "optional": true, "choices": ["pending", "edit", "approve", "reject"], "rest": false}, {"name": "变更", "kind": "map_change", "optional": true, "choices": [], "rest": false}, {"name": "界/域/场", "kind": "text", "optional": true, "choices": [], "rest": true}]}, {"command": "/pending", "summary": "列出待审批的地图变更", "usage": "/pending", "group": "地图", "args": []}, {"command": "/approve", "summary": "批准一个待审批的地图变更", "usage": "/approve <变更>", "group": "地图", "args": [{"name": "变更", "kind": "map_change", "optional": false, "choices": [], "rest": false}]}, {"command": "/reject", "summary": "驳回一个待审批的地图变更", "usage": "/reject <变更>", "group": "地图", "args": [{"name": "变更", "kind": "map_change", "optional": false, "choices": [], "rest": false}]}, {"command": "/lore", "summary": "让某角色下一轮重新读设定/注入内容", "usage": "/lore <角色> [@文件 | 文本]", "group": "设定集", "args": [{"name": "角色", "kind": "character", "optional": false, "choices": [], "rest": false}, {"name": "@文件 | 文本", "kind": "text", "optional": true, "choices": [], "rest": true}]}];
const ROSTER = [
  { character_id: "user_00000001", name: "阿周", health: "Normal", realm: "人间", zone: "青石镇", scene: "酒馆", detail: "" },
  { character_id: "char_00000001", name: "林雪", health: "Normal", realm: "人间", zone: "青石镇", scene: "酒馆", detail: "" },
  { character_id: "char_00000002", name: "林老板", health: "Normal", realm: "人间", zone: "青石镇", scene: "酒馆", detail: "" },
  { character_id: "char_00000003", name: "林间乐师", health: "Normal", realm: "人间", zone: "青石镇", scene: "集市", detail: "" },
];
const node = (node_id: string, level: number) => {
  const parts = node_id.split("/");
  return { node_id, level, name: parts[parts.length - 1], parent_id: parts.length > 1 ? parts.slice(0, -1).join("/") : null, character_ids: [], pending_long_term: [] };
};
const COMMANDS: Record<string, () => unknown> = {
  get_settings: () => ({}),
  list_slash_commands: () => SLASH,
  get_session_roster: () => ROSTER,
  get_scene_tree: () => ({
    current_path: ["人间", "青石镇", "酒馆"],
    nodes: [node("人间", 1), node("人间/青石镇", 2), node("人间/青石镇/酒馆", 3), node("人间/青石镇/铁匠铺", 3), node("人间/青石镇/码头", 3), node("人间/青石镇/集市", 3)],
  }),
  list_pending_changes: () => [],
};
(window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
  transformCallback: () => 0,
  unregisterCallback: () => {},
  convertFileSrc: (p: string) => p,
  async invoke(cmd: string) {
    const fn = COMMANDS[cmd];
    return fn ? fn() : null;
  },
};

const VIEWS: Record<string, string> = {
  root: "/",
  filter: "/mo",
  char: "/move 林",
  loc: "/move char_00000001 人间:青石镇:",
};

function typeInto(value: string) {
  const box = document.querySelector("textarea");
  if (!box) return;
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
  setter.call(box, value);
  box.dispatchEvent(new Event("input", { bubbles: true }));
  box.focus();
}

function App() {
  const view = new URLSearchParams(location.search).get("view") ?? "root";
  useEffect(() => {
    const t = setTimeout(() => typeInto(VIEWS[view] ?? "/"), 150);
    return () => clearTimeout(t);
  }, [view]);
  return (
    <div style={{ height: "100dvh", display: "flex", flexDirection: "column", justifyContent: "flex-end" }}>
      <Composer onSend={async () => {}} sessionId="s1" roster={{ user_00000001: "阿周" }} />
    </div>
  );
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
