import { useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import type { SessionRosterEntryDto } from "../api";
import { CONTENT_TEXT } from "./textTokens";

/**
 * 左栏场景树：`character_states` 位置列的**投影**，只读。
 *
 * 投影规则与后端 `build_scene_tree`（`get_scene_tree`）逐条对齐 ——
 * 同一列的同一份真相，不允许两处各想各的：
 *
 * - 四段位置是 界 › 域 › 场 › 处（`realm`/`zone`/`scene`/`detail`），
 *   节点 id 是路径本身（`人间/城镇/西市`），层级 = 段数；
 * - **最后一个非空段之后截断** —— 位置记到哪层，树就长到哪层；
 * - 四段全空 = 这个角色没有位置，不进树（没有地方的人不站在一个无名之地）；
 * - 每层都列出该路径上的角色数（不止叶子）；同一角色每节点至多计一次。
 *
 * 为什么在前端投影而不是再调一次 `get_scene_tree`：左栏渲染用的
 * `placements` 是**正在看的那个会话**的名册行（`get_session_roster`），
 * 预览与运行中两条路径都拿到了它；树跟着同一份行投影出来，就永远和
 * 下面的名册说同一件事。`get_scene_tree` 绑的是运行配置的会话，预览
 * 别的世界时会答错世界 —— 那是场景管理页（要看当前场与长期评估角标）
 * 的读法，不是这一栏的。
 *
 * 这里只放**名字 + 在场数**：名字下面是名册，谁在哪一行写得清清楚楚，
 * 树不再抄一份名单。长期评估角标（`pending_long_term`）同理，属审计
 * 面（场景管理页），不进这一栏。
 */

export interface SceneTreeNode {
  /** 路径本身（`人间/城镇/西市`），全树唯一。 */
  id: string;
  /** 1 = 界，2 = 域，3 = 场，4 = 处。 */
  level: number;
  /** 这一层自己的名字（`id` 的最后一段）。 */
  name: string;
  parentId: string | null;
  /** 位置在这个路径上的角色数（每层都算，不止叶子）。 */
  count: number;
  children: SceneTreeNode[];
}

const LEVELS = ["realm", "zone", "scene", "detail"] as const;

/**
 * 把名册的位置行投影成场景树。纯函数：同一行永远长出同一棵树。
 *
 * 树只表达**结构**：谁站在哪、路径有几层。在场与否不在树上标 ——
 * 那是「在场」与名册行的职责，树不重复也不因此变暗。
 */
export function projectSceneTree(
  placements: readonly SessionRosterEntryDto[],
): SceneTreeNode[] {
  // id → 节点（含未挂枝的），按插入序；收尾时按名字排兄弟。
  const byId = new Map<string, SceneTreeNode>();
  // 每节点已计过的角色，防重复行把一个人数成两个。
  const counted = new Map<string, Set<string>>();

  for (const row of placements) {
    const segments = LEVELS.map((key) => (row[key] ?? "").trim());
    // 最后一个非空段之后截断 —— 位置记到哪层，树就长到哪层。
    const depth = segments.reduce((last, s, i) => (s ? i : last), -1);
    if (depth < 0) continue;

    const paths: string[] = [];
    for (let level = 0; level <= depth; level += 1) {
      const id = segments.slice(0, level + 1).join("/");
      paths.push(id);
      let node = byId.get(id);
      if (!node) {
        node = {
          id,
          level: level + 1,
          name: segments[level],
          parentId: level === 0 ? null : segments.slice(0, level).join("/"),
          count: 0,
          children: [],
        };
        byId.set(id, node);
      }
      let seen = counted.get(id);
      if (!seen) {
        seen = new Set();
        counted.set(id, seen);
      }
      if (!seen.has(row.character_id)) {
        seen.add(row.character_id);
        node.count += 1;
      }
    }
    // 挂枝：每个节点只挂到父一次（重复行 `byId` 命中，不会重复挂）。
    for (let level = 1; level < paths.length; level += 1) {
      const parent = byId.get(paths[level - 1]);
      const child = byId.get(paths[level]);
      if (parent && child && !parent.children.includes(child)) {
        parent.children.push(child);
      }
    }
  }

  // 兄弟按名字排（与后端 BTreeMap 按 node_id 排在同父下等价）。
  const sort = (nodes: SceneTreeNode[]) => {
    nodes.sort((a, b) => a.name.localeCompare(b.name, "zh-Hans-CN"));
    for (const node of nodes) sort(node.children);
  };
  const roots = [...byId.values()].filter((n) => n.parentId === null);
  sort(roots);
  return roots;
}

/**
 * 只读的紧凑树：竖向的树干连线 + 每枝可折叠，名字后跟在场数。
 *
 * - **连线**：子节点容器的左边框是竖向主干，每行左边 12px 短线接上主干 ——
 *   和场景管理页的横向树同一套「线+短接头」画法，方向换成从上往下；
 * - **折叠**：有子节点的行前面有箭头（▾ 展开 / ▸ 收起），默认全展开；
 *   只看一枝时把别的枝收起来；
 * - **四档**：界 / 域 / 场 / 处同一个字号（正文 token），重要级靠字重与明暗。
 *
 * 树只是结构：不标玩家在哪、也不因为「不在那」把任何一枝变暗 ——
 * 在场是「在场」那一节与名册行的职责，树不重复。
 */
const LEVEL_STYLE: Record<number, string> = {
  // 四档同一个字号（正文 token）：重要级靠字重与明暗，不靠字号。
  1: `${CONTENT_TEXT} font-semibold text-foreground`,
  2: `${CONTENT_TEXT} font-semibold text-foreground/75`,
  3: `${CONTENT_TEXT} text-foreground/65`,
  4: `${CONTENT_TEXT} text-muted-foreground`,
};

export function SceneTreeList({ nodes }: { nodes: readonly SceneTreeNode[] }) {
  // 收起的节点 id（默认全展开）。状态放在树根 —— 递归的每一层共用一份。
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const toggle = (id: string) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  return (
    <ul className="flex flex-col" data-testid="scene-tree-list">
      {nodes.map((node) => (
        <TreeRow
          key={node.id}
          node={node}
          depth={0}
          collapsed={collapsed}
          onToggle={toggle}
        />
      ))}
    </ul>
  );
}

/** 一枝：一行（连线 + 箭头 + 名字 + 在场数）+ 可折叠的子枝。 */
function TreeRow({
  node,
  depth,
  collapsed,
  onToggle,
}: {
  node: SceneTreeNode;
  /** 0 = 根行：没有主干可接，留空白而不是画短线。 */
  depth: number;
  collapsed: ReadonlySet<string>;
  onToggle: (id: string) => void;
}) {
  const hasChildren = node.children.length > 0;
  const isCollapsed = collapsed.has(node.id);

  return (
    <li data-testid="scene-tree-item" data-id={node.id}>
      <div className="flex items-center gap-1 py-0.5">
        {/*
          连线：12px 短线接上主干（子枝容器的左边框）。
          根行没有主干可接 —— 留同宽的空白，让箭头对齐。
        */}
        <span
          aria-hidden
          className={`w-3 shrink-0 ${depth > 0 ? "h-px bg-foreground/65" : ""}`}
        />
        {hasChildren ? (
          <button
            type="button"
            aria-expanded={!isCollapsed}
            aria-label={`${isCollapsed ? "展开" : "折叠"}${node.name}`}
            data-testid="scene-tree-toggle"
            onClick={() => onToggle(node.id)}
            className="flex size-3 shrink-0 items-center justify-center rounded text-muted-foreground/60 transition-colors hover:bg-muted/40 hover:text-foreground"
          >
            {isCollapsed ? (
              <ChevronRight className="size-3" />
            ) : (
              <ChevronDown className="size-3" />
            )}
          </button>
        ) : (
          <span aria-hidden className="size-3 shrink-0" />
        )}
        <span
          data-testid="scene-tree-name"
          className={`${LEVEL_STYLE[node.level] ?? CONTENT_TEXT} leading-relaxed`}
        >
          {node.name}
        </span>
        {node.count > 0 ? (
          <span className="text-[10px] leading-relaxed text-muted-foreground/60">
            {node.count}人
          </span>
        ) : null}
      </div>
      {hasChildren && !isCollapsed ? (
        <ul className="ml-6 flex flex-col border-l border-foreground/65 pl-0">
          {node.children.map((child) => (
            <TreeRow
              key={child.id}
              node={child}
              depth={depth + 1}
              collapsed={collapsed}
              onToggle={onToggle}
            />
          ))}
        </ul>
      ) : null}
    </li>
  );
}
